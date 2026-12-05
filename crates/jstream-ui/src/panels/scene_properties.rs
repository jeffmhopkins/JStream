//! The scene Properties dialog: a scene's name, its
//! Transition in and out, the hotkey that switches to it, whether a multiview shows it,
//! its background colour, whether its audio reaches the Mixer when it is nested, and its
//! 3D camera, with the camera's Follow pointer note and Camera motion
//! ([`super::camera_moves`]). Everything is a draft until OK, which
//! sends what changed as one batch (`scene.rename`, `scene.set_transitions`,
//! `scene.set_meta`, `scene.set_options`, `scene.set_camera`,
//! `scene.set_camera_motion`, `hotkey.clear` and `hotkey.set`); Cancel, Escape and the backdrop
//! drop it, and Defaults clears the overrides, the hotkey and the background and checks
//! both switches again, keeping the name and the camera. A keyframe scene's camera is
//! its override of its parent's, starting from the framing camera when the parent is
//! 2D. A keyframe scene shows its parent's background, which its dialog
//! shows and doesn't edit. The scene's video chain (a keyframe's is its parent's)
//! is on the Filters segment beside Settings, as in the source Properties
//! dialog ([`PropertiesAndFilters`]): a picked filter's settings show beside the list,
//! each change sent at once, and Cancel puts back every filter edit the dialog sent.
//! The camera's numbers take mappings ([`super::camera_map`]): a right-click opens the
//! Map control dialog and a mapping-mode drag maps the armed source, each sent at once as
//! camera motion, which the draft then follows.

use crate::app::SessionContext;
use crate::dialog::{Info, Modal};
use crate::hotkeys;
use crate::icons::Icon;
use crate::panels::camera_moves::CameraMoves;
use crate::panels::filters::{FilterUndo, PropertiesAndFilters, scene_owner};
use crate::panels::inspector::transition_options;
use crate::panels::number::{NumberField, into_draft};
use crate::store::{Collection, Studio, apply};
use jstream_control::protocol::{
    Action, CameraMotionModifier, Chord, Edit, FilterId, FilterOwner, Finite32, ItemId,
    MAX_BLUR_PX, PixelSize, SCENE_RESOLUTION_SIDES, SceneCamera, SceneId, SceneRole, SourceKind,
    TransitionPresetId, check_camera_motion, lens_blur, parse_rgba,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

/// The dialog's state as context: the scene it shows while open, and whether it opens
/// on its Filters segment.
#[derive(Clone, Copy)]
pub struct SceneDialog(RwSignal<Option<SceneId>>, RwSignal<bool>);

impl SceneDialog {
    /// A closed dialog.
    pub fn new() -> SceneDialog {
        SceneDialog(RwSignal::new(None), RwSignal::new(false))
    }

    /// Opens the dialog on `scene_id`.
    pub fn open(&self, scene_id: SceneId) {
        self.1.set(false);
        self.0.set(Some(scene_id));
    }

    /// Opens the dialog on `scene_id`, on its Filters segment (a menu's Edit filters…).
    pub fn open_filters(&self, scene_id: SceneId) {
        self.1.set(true);
        self.0.set(Some(scene_id));
    }
}

impl Default for SceneDialog {
    fn default() -> SceneDialog {
        SceneDialog::new()
    }
}

/// What the dialog edits.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SceneDraft {
    /// The display name, as typed.
    pub name: String,
    /// The preset for switching into the scene, or none.
    pub transition_in: Option<TransitionPresetId>,
    /// The preset for switching out of it, or none.
    pub transition_out: Option<TransitionPresetId>,
    /// The chord that switches to it, or none.
    pub hotkey: Option<Chord>,
    /// Whether a multiview shows it.
    pub show_in_multiview: bool,
    /// Whether its audio reaches the Mixer when it is nested.
    pub include_audio: bool,
    /// Its background colour as typed (`#rrggbb` or `#rrggbbaa`), or none.
    pub background: Option<String>,
    /// Whether the studio keeps it warm while it is off program.
    pub keep_warm: bool,
    /// Its camera, which makes it a 3D scene; on a keyframe scene its
    /// override of its parent's.
    pub camera: Option<SceneCamera>,
    /// Its camera's motion modifiers; a keyframe scene draws its parent's.
    pub camera_motion: Vec<CameraMotionModifier>,
    /// For a group, whether it shares a 3D scene's space.
    pub share_space: bool,
    /// Whether its surfaces reflect each other through its reflection probes;
    /// a keyframe scene's is its parent's.
    pub reflections: bool,
    /// The width and height it is drawn with where it is nested, as typed:
    /// both blank for none, which draws it with the pixels it is shown at. A keyframe
    /// scene's is its parent's.
    pub resolution: [String; 2],
    /// Its own width and height in canvas pixels, as typed: both blank for
    /// none, the whole canvas. A keyframe scene's is its parent's.
    pub size: [String; 2],
    /// The group item its camera rides with; a keyframe scene's is its
    /// parent's.
    pub camera_anchor: Option<ItemId>,
}

impl SceneDraft {
    /// The scene as the collection has it, or `None` when it has no such scene.
    pub fn of(collection: &Collection, scene_id: &SceneId) -> Option<SceneDraft> {
        let scene = collection.scene(scene_id)?;
        Some(SceneDraft {
            name: scene.name.clone(),
            transition_in: scene.transition_in.clone(),
            transition_out: scene.transition_out.clone(),
            hotkey: collection.scene_hotkey(scene_id).map(|b| b.chord.clone()),
            show_in_multiview: scene.meta.show_in_multiview,
            include_audio: scene.options.include_audio,
            background: scene.options.background.clone(),
            keep_warm: scene.options.keep_warm,
            camera: scene.camera,
            camera_motion: scene.camera_motion.clone(),
            share_space: scene.options.share_space,
            reflections: scene.options.reflections,
            resolution: typed_sides(scene.options.resolution),
            size: typed_sides(scene.options.size),
            camera_anchor: scene.camera_anchor.clone(),
        })
    }
}

/// The camera the dialog's switch starts `scene_id` from when it is turned on: a
/// keyframe scene's parent's, which its own then overrides; otherwise, and for a
/// keyframe of a 2D scene, one that shows it as it is now.
pub fn camera_start(collection: &Collection, scene_id: &SceneId) -> Option<SceneCamera> {
    let framing = SceneCamera::framing(collection.canvas);
    match collection.scene(scene_id)?.variant_of {
        Some(_) => Some(collection.parent_of(scene_id)?.camera.unwrap_or(framing)),
        None => Some(framing),
    }
}

/// The items of `scene_id` a camera can ride with: each that places a
/// group, with the group's name, in stacking order. The anchor works once the group
/// shares the space; one that doesn't yet is listed so it can be picked first.
pub fn anchor_choices(collection: &Collection, scene_id: &SceneId) -> Vec<(ItemId, String)> {
    let Some(scene) = collection.scene(scene_id) else {
        return Vec::new();
    };
    scene
        .items
        .iter()
        .filter_map(|item| {
            let SourceKind::Scene { scene_id: group } = &collection.source(&item.source_id)?.kind
            else {
                return None;
            };
            let group = collection.scene(group)?;
            (group.role == SceneRole::Group).then(|| {
                let name = if group.options.share_space {
                    group.name.clone()
                } else {
                    format!("{} (flat)", group.name)
                };
                (item.item_id.clone(), name)
            })
        })
        .collect()
}

/// The edits that turn `before` into `draft` for `scene_id`, in one batch: a rename
/// (a blank name is ignored), the overrides, the multiview flag (the scene's other
/// metadata kept), the options, the camera, then the hotkey (the old chord cleared
/// before the new one is bound, keeping the preset the old binding named). Refused when
/// the background isn't a colour, the camera is one the engine can't see through, or
/// the new chord is bound already, which `scene.set_options`, `scene.set_camera` and
/// `hotkey.set` would refuse too.
pub fn scene_edits(
    collection: &Collection,
    scene_id: &SceneId,
    before: &SceneDraft,
    draft: &SceneDraft,
) -> Result<Vec<Edit>, String> {
    let mut edits = Vec::new();
    let name = draft.name.trim();
    if !name.is_empty() && name != before.name {
        edits.push(Edit::SceneRename {
            scene_id: scene_id.clone(),
            name: name.to_owned(),
        });
    }
    if (&draft.transition_in, &draft.transition_out)
        != (&before.transition_in, &before.transition_out)
    {
        edits.push(Edit::SceneSetTransitions {
            scene_id: scene_id.clone(),
            transition_in: draft.transition_in.clone(),
            transition_out: draft.transition_out.clone(),
        });
    }
    if draft.show_in_multiview != before.show_in_multiview {
        let mut meta = collection
            .scene(scene_id)
            .map(|s| s.meta.clone())
            .unwrap_or_default();
        meta.show_in_multiview = draft.show_in_multiview;
        edits.push(Edit::SceneSetMeta {
            scene_id: scene_id.clone(),
            meta,
        });
    }
    let background = draft
        .background
        .as_deref()
        .map(str::trim)
        .filter(|b| !b.is_empty());
    if background.is_some_and(|b| parse_rgba(b).is_none()) {
        return Err("The background color must be #rrggbb or #rrggbbaa.".into());
    }
    let resolution = typed_resolution(&draft.resolution, "resolution")?;
    let size = typed_resolution(&draft.size, "size")?;
    if (
        draft.include_audio,
        background,
        draft.keep_warm,
        draft.share_space,
        draft.reflections,
        resolution,
        size,
    ) != (
        before.include_audio,
        before.background.as_deref(),
        before.keep_warm,
        before.share_space,
        before.reflections,
        typed_resolution(&before.resolution, "resolution").unwrap_or(None),
        typed_resolution(&before.size, "size").unwrap_or(None),
    ) {
        let mut options = collection
            .scene(scene_id)
            .map(|s| s.options.clone())
            .unwrap_or_default();
        options.include_audio = draft.include_audio;
        options.background = background.map(str::to_owned);
        options.keep_warm = draft.keep_warm;
        options.share_space = draft.share_space;
        options.reflections = draft.reflections;
        options.resolution = resolution;
        options.size = size;
        edits.push(Edit::SceneSetOptions {
            scene_id: scene_id.clone(),
            options,
        });
    }
    if draft.camera != before.camera {
        if let Some(camera) = draft.camera
            && let Err(error) = camera.validate()
        {
            return Err(format!("The camera can't be used: {error}."));
        }
        edits.push(Edit::SceneSetCamera {
            scene_id: scene_id.clone(),
            camera: draft.camera,
        });
    }
    if draft.camera_motion != before.camera_motion {
        if let Err(problem) = check_camera_motion(&draft.camera_motion) {
            return Err(format!(
                "Camera motion: {} {}.",
                problem.field, problem.reason
            ));
        }
        edits.push(Edit::SceneSetCameraMotion {
            scene_id: scene_id.clone(),
            motion: draft.camera_motion.clone(),
        });
    }
    // After the camera, which an anchor needs.
    if draft.camera_anchor != before.camera_anchor {
        edits.push(Edit::SceneSetCameraAnchor {
            scene_id: scene_id.clone(),
            anchor: draft.camera_anchor.clone(),
        });
    }
    if draft.hotkey != before.hotkey {
        if let Some(chord) = &draft.hotkey
            && let Some(taken) = collection.hotkeys.iter().find(|b| &b.chord == chord)
        {
            let runs = match taken.action() {
                Some(Action::SceneSwitch { scene_id: id, .. }) if &id == scene_id => {
                    "already switches to this scene".to_owned()
                }
                Some(Action::SceneSwitch { scene_id: id, .. }) => format!(
                    "already switches to “{}”",
                    collection
                        .scene(&id)
                        .map_or_else(|| id.to_string(), |s| s.name.clone())
                ),
                _ => "already runs something else".to_owned(),
            };
            return Err(format!(
                "{} {runs}. Clear that hotkey first.",
                hotkeys::label(chord)
            ));
        }
        // A rebind keeps the preset the old binding switched with, the keyframes it
        // passes through and its labels.
        let old = collection.scene_hotkey(scene_id);
        let (preset_id, via) = match old.and_then(|b| b.action()) {
            Some(Action::SceneSwitch { preset_id, via, .. }) => (preset_id, via),
            _ => (None, Vec::new()),
        };
        let labels = old.map(|b| b.labels.clone()).unwrap_or_default();
        if let Some(chord) = before.hotkey.clone() {
            // Only the switch to this scene: the chord's other actions stay.
            let switch = Action::SceneSwitch {
                scene_id: scene_id.clone(),
                preset_id: None,
                via: Vec::new(),
            };
            edits.extend(collection.unbind_edits(&chord, &switch));
        }
        if let Some(chord) = draft.hotkey.clone() {
            edits.push(Edit::HotkeySet {
                chord: chord.clone(),
                action: Action::SceneSwitch {
                    scene_id: scene_id.clone(),
                    preset_id,
                    via,
                },
            });
            if !labels.is_empty() {
                edits.push(Edit::HotkeySetLabels { chord, labels });
            }
        }
    }
    Ok(edits)
}

/// The dialog, drawn while it is open. A scene that goes away closes it.
#[component]
pub fn SceneProperties() -> impl IntoView {
    let dialog = expect_context::<SceneDialog>();
    let studio = expect_context::<Studio>();
    let close = move || dialog.0.set(None);
    move || {
        dialog.0.get().map(|scene_id| {
            let present = {
                let scene_id = scene_id.clone();
                Memo::new(move |_| {
                    studio
                        .collection
                        .with(|c| c.as_ref().is_some_and(|c| c.scene(&scene_id).is_some()))
                })
            };
            move || {
                if present.get() {
                    let filters = dialog.1.get_untracked();
                    Some(view! { <SceneBody scene_id=scene_id.clone() filters=filters close=close /> })
                } else {
                    request_animation_frame(close);
                    None
                }
            }
        })
    }
}

#[component]
fn SceneBody(
    scene_id: SceneId,
    /// Whether it opens on the Filters segment rather than Settings.
    filters: bool,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let Some(opened) = studio
        .collection
        .with_untracked(|c| c.as_ref().and_then(|c| SceneDraft::of(c, &scene_id)))
    else {
        request_animation_frame(close);
        return ().into_any();
    };
    let subtitle = opened.name.clone();
    let (owner, parent) = studio.collection.with_untracked(|c| {
        c.as_ref().map_or_else(
            || {
                (
                    FilterOwner::Scene {
                        scene_id: scene_id.clone(),
                    },
                    None,
                )
            },
            |c| {
                (
                    scene_owner(c, &scene_id),
                    c.parent_of(&scene_id).map(|p| p.name.clone()),
                )
            },
        )
    });
    // Filter edits apply at once; Cancel puts back each one the dialog sent.
    let undo = FilterUndo::begin(std::slice::from_ref(&owner));
    let selected = RwSignal::new(None::<FilterId>);
    let on_filters = RwSignal::new(filters);
    let note = match parent {
        Some(parent) => format!("those of “{parent}”, which this keyframe follows"),
        None => "the whole scene".to_owned(),
    };
    let before = StoredValue::new(opened.clone());
    let draft = RwSignal::new(opened);
    // A keyframe scene shows its parent's background.
    let keyframe_of = studio.collection.with_untracked(|c| {
        c.as_ref()
            .and_then(|c| c.parent_of(&scene_id))
            .map(|p| (p.name.clone(), p.options.background.clone()))
    });
    let background_note = match &keyframe_of {
        Some((parent, _)) => format!("A keyframe scene shows the background of “{parent}”."),
        None => "Drawn under its items, nested or not. None is transparent.".to_owned(),
    };
    let keyframe = keyframe_of.is_some();
    let shown_background = {
        let parents = keyframe_of.as_ref().map(|(_, b)| b.clone());
        move || match &parents {
            Some(parents) => parents.clone().unwrap_or_default(),
            None => draft.with(|d| d.background.clone().unwrap_or_default()),
        }
    };
    let swatch = {
        let shown = shown_background.clone();
        move || background_swatch(&shown())
    };
    // The camera. A keyframe scene's is an override of its parent's, which
    // it follows while it has none of its own; with no parent camera there is none to
    // override.
    let (canvas, parent_camera, items_3d) = studio.collection.with_untracked(|c| {
        c.as_ref().map_or((Default::default(), None, false), |c| {
            (
                c.canvas,
                c.parent_of(&scene_id).and_then(|p| p.camera),
                has_3d_items(c, &scene_id),
            )
        })
    });
    let camera_label = if keyframe { "Own camera" } else { "3D camera" };
    // 3D groups: a group's switch, and the groups a camera can ride with.
    let opened_anchor = before.with_value(|b| b.camera_anchor.clone());
    let (is_group, anchors, follows) = studio.collection.with_untracked(|c| {
        c.as_ref().map_or((false, Vec::new(), false), |c| {
            let scene = c.scene(&scene_id);
            (
                scene.is_some_and(|s| s.role == SceneRole::Group),
                anchor_choices(c, &scene_id),
                scene.is_some_and(|s| s.camera_follow.is_some()),
            )
        })
    });
    // A stored anchor that names no group item here is kept, and listed so it shows.
    let kept = opened_anchor.filter(|anchor| anchors.iter().all(|(item, _)| item != anchor));
    let flat: Vec<ItemId> = anchors
        .iter()
        .filter(|(_, name)| name.ends_with(" (flat)"))
        .map(|(item, _)| item.clone())
        .collect();
    let anchors = StoredValue::new(anchors);
    let kept = StoredValue::new(kept);
    let flat = StoredValue::new(flat);
    let anchor_note = move || {
        let anchor = draft.with(|d| d.camera_anchor.clone());
        match anchor {
            _ if follows => "Ignored while the camera follows the pointer.",
            Some(a) if kept.with_value(|k| k.as_ref() == Some(&a)) => {
                "Kept but ignored: it names no group placed in this scene."
            }
            Some(a) if flat.with_value(|f| f.contains(&a)) => {
                "Ignored until that group shares the 3D space."
            }
            Some(_) => "Its position and target are in the group's space and move with it.",
            None => "Fixed in the scene. Pick a group that shares the 3D space to ride with it.",
        }
    };
    let start = studio
        .collection
        .with_untracked(|c| c.as_ref().map(|c| camera_start(c, &scene_id)));
    let camera_locked = start.is_some_and(|s| s.is_none());
    let parent_name = keyframe_of.as_ref().map(|(parent, _)| parent.clone());
    let camera_note = move || {
        let on = draft.with(|d| d.camera.is_some());
        match (&parent_name, parent_camera, on) {
            (Some(parent), None, false) => {
                format!("Off, it is 2D like “{parent}”. On, a Move into it glides into 3D.")
            }
            (Some(parent), Some(_), false) => {
                format!("Off, it follows the camera of “{parent}”. On, it moves the camera when you switch to it.")
            }
            (_, _, true) if items_3d => "Items with depth or angles already look different through the camera.".to_owned(),
            (_, _, true) => "Items sit in one 3D space. Alt-drag on the canvas to orbit, Alt+Shift-drag to dolly.".to_owned(),
            (None, _, false) => "Starts from a camera that shows the scene as it is now.".to_owned(),
        }
    };
    // The distance that puts the selected item in focus, through the draft's camera.
    let selection = studio.selection;
    let focus_scene = StoredValue::new(scene_id.clone());
    let focus_target = move || {
        let camera = draft.with(|d| d.camera)?;
        studio.collection.with(|c| {
            selection
                .with(|s| focus_scene.with_value(|scene| focus_on(c.as_ref()?, scene, s, camera)))
        })
    };
    let toggle_camera = move |on: bool| {
        draft.update(|d| {
            d.camera = on.then(|| {
                start
                    .flatten()
                    .unwrap_or_else(|| SceneCamera::framing(canvas))
            });
        });
    };
    // `caption` is the short axis mark beside a triplet field; empty when the row
    // names the control. `label` is the input's accessible name.
    // Each is the shared click-drag field (#1734), and a drag follows into the draft as
    // it goes; OK sends it.
    // The camera's numbers take mappings: camera motion, sent at once. A keyframe
    // scene draws its parent's motion, so its own camera takes none.
    let mapper = (!keyframe).then(|| {
        crate::panels::camera_map::CameraMapper::new(scene_id.clone(), move |property| {
            if property == jstream_control::protocol::CameraProperty::Autofocus {
                return draft
                    .with_untracked(|d| d.camera.map(|c| f64::from(u8::from(c.autofocus))));
            }
            let field = CameraField::of(property)?;
            draft.with_untracked(|d| d.camera.map(|c| f64::from(field.get(&c))))
        })
    });
    // A mapping sent from here changes the scene's camera motion: the draft follows it,
    // unless the motion list was edited here since the dialog opened.
    {
        let scene = scene_id.clone();
        Effect::new(move |_| {
            let now = studio.collection.with(|c| {
                c.as_ref()
                    .and_then(|c| c.scene(&scene))
                    .map(|s| s.camera_motion.clone())
            });
            let Some(now) = now else {
                return;
            };
            let untouched =
                before.with_value(|b| draft.with_untracked(|d| d.camera_motion == b.camera_motion));
            if untouched && before.with_value(|b| b.camera_motion != now) {
                before.update_value(|b| b.camera_motion = now.clone());
                draft.update(|d| d.camera_motion = now);
            }
        });
    }
    let number = move |caption: &'static str,
                       label: &'static str,
                       field: CameraField,
                       step: f64| {
        let map = mapper.map(|m| m.mark(field.property()));
        let value =
            Signal::derive(move || draft.with(|d| d.camera.map(|c| f64::from(field.get(&c)))));
        let put = move |v: f64| {
            draft.update(|d| {
                if let Some(camera) = d.camera.as_mut() {
                    field.set(camera, v as f32);
                }
            });
            true
        };
        let live = into_draft(move |v| _ = put(v));
        let field = match (caption.is_empty(), map) {
            (true, Some(map)) => view! {
                <NumberField named=Signal::stored(label.to_owned()) value step decimals=2
                    send=put live=live map=map />
            }
            .into_any(),
            (true, None) => view! {
                <NumberField named=Signal::stored(label.to_owned()) value step decimals=2
                    send=put live=live />
            }
            .into_any(),
            (false, Some(map)) => view! {
                <NumberField label caption inline=true value step decimals=2 send=put live=live map=map />
            }
            .into_any(),
            (false, None) => view! {
                <NumberField label caption inline=true value step decimals=2 send=put live=live />
            }
            .into_any(),
        };
        view! { <span class="camera-number">{field}</span> }
    };
    // Whether the scene has a camera and depth of field: memos, so a field's drag into
    // the draft doesn't draw its fields again under the pointer.
    let has_camera = Memo::new(move |_| draft.with(|d| d.camera.is_some()));
    // The autofocus switch takes mappings too: on at one half or more.
    let autofocus_map = StoredValue::new(
        mapper.map(|m| m.mark(jstream_control::protocol::CameraProperty::Autofocus)),
    );
    let has_focus =
        Memo::new(move |_| draft.with(|d| d.camera.is_some_and(|c| c.focus_px.is_some())));
    let camera_fields = move || {
        has_camera.get().then(|| {
            view! {
                <div class="camera-fields">
                    <h3 class="camera-head">"View"</h3>
                    <div class="axis-row camera-row">
                        <span class="label">"Position"</span>
                        <div class="camera-axes">
                            {number("X", "Position X", CameraField::Position(0), 1.0)}
                            {number("Y", "Position Y", CameraField::Position(1), 1.0)}
                            {number("Z", "Position Z", CameraField::Position(2), 1.0)}
                        </div>
                    </div>
                    <div class="axis-row camera-row">
                        <span class="label">"Looks at"</span>
                        <div class="camera-axes">
                            {number("X", "Target X", CameraField::Target(0), 1.0)}
                            {number("Y", "Target Y", CameraField::Target(1), 1.0)}
                            {number("Z", "Target Z", CameraField::Target(2), 1.0)}
                        </div>
                    </div>
                    <div class="axis-row camera-row">
                        <span class="label">"Field of view"</span>
                        <div class="camera-control">
                            {number("", "Field of view", CameraField::Fov, 0.5)}
                            <span class="unit">"°"</span>
                        </div>
                    </div>
                    <div class="axis-row camera-row">
                        <span class="label">"Roll"</span>
                        <div class="camera-control">
                            {number("", "Roll", CameraField::Roll, 0.5)}
                            <span class="unit">"°"</span>
                        </div>
                    </div>
                    {(!keyframe && !(anchors.with_value(Vec::is_empty) && kept.with_value(Option::is_none))).then(|| view! {
                        <div class="axis-row camera-row">
                            <span class="label">"Moves with"</span>
                            <select
                                aria-label="Moves with"
                                on:change=move |event| {
                                    let value = event_target_value(&event);
                                    draft.update(|d| {
                                        d.camera_anchor = (!value.is_empty()).then(|| ItemId::new(value));
                                    });
                                }
                            >
                                <option value="" selected=move || draft.with(|d| d.camera_anchor.is_none())>"Nothing"</option>
                                {anchors.get_value().into_iter().map(|(item, name)| {
                                    let value = item.to_string();
                                    view! {
                                        <option
                                            value=value
                                            selected=move || draft.with(|d| d.camera_anchor.as_ref() == Some(&item))
                                        >
                                            {name}
                                        </option>
                                    }
                                }).collect_view()}
                                {kept.get_value().map(|item| {
                                    let name = format!("{item} (ignored)");
                                    view! { <option value=item.to_string() selected=true>{name}</option> }
                                })}
                            </select>
                        </div>
                        <span class="field-note">{anchor_note}</span>
                    })}
                    <h3 class="camera-head">"Rendering"</h3>
                    <div class="camera-line">
                        <label class="camera-check">
                            <input
                                type="checkbox"
                                aria-label="Nearest on top"
                                prop:checked=move || draft.with(|d| d.camera.is_some_and(|c| c.depth_sort))
                                on:change=move |event| {
                                    let sorted = event_target_checked(&event);
                                    draft.update(|d| {
                                        if let Some(camera) = d.camera.as_mut() {
                                            camera.depth_sort = sorted;
                                        }
                                    });
                                }
                            />
                            <span>"Nearest on top"</span>
                        </label>
                        <span class="camera-hint">"off: stacking order decides"</span>
                    </div>
                    <label class="camera-check">
                        <input
                            type="checkbox"
                            aria-label="Depth of field"
                            prop:checked=move || draft.with(|d| d.camera.is_some_and(|c| c.focus_px.is_some()))
                            on:change=move |event| {
                                let on = event_target_checked(&event);
                                draft.update(|d| {
                                    if let Some(camera) = d.camera.as_mut() {
                                        depth_of_field(camera, on);
                                    }
                                });
                            }
                        />
                        <span>"Depth of field"</span>
                    </label>
                    {move || has_focus.get().then(|| view! {
                        <div class="camera-sub">
                            <label class="camera-check" data-map=autofocus_map.get_value().map(|m| m.id)>
                                <input
                                    type="checkbox"
                                    aria-label="Autofocus"
                                    title="Focus on whatever is at the centre of the frame"
                                    prop:checked=move || draft.with(|d| d.camera.is_some_and(|c| c.autofocus))
                                    on:change=move |event| {
                                        let on = event_target_checked(&event);
                                        draft.update(|d| {
                                            if let Some(camera) = d.camera.as_mut() {
                                                camera.autofocus = on;
                                            }
                                        });
                                    }
                                />
                                <span>"Autofocus"</span>
                                {autofocus_map.get_value().map(|m| view! {
                                    <span class="camera-hint">{move || m.amount.get().map(|a| format!("mapped: {a}"))}</span>
                                })}
                            </label>
                            <label class="camera-check">
                                <input
                                    type="checkbox"
                                    aria-label="Real lens"
                                    title="Zooming in or focusing closer softens the background, as with a real lens"
                                    prop:checked=move || draft.with(|d| d.camera.is_some_and(|c| c.fixed_aperture))
                                    on:change=move |event| {
                                        let on = event_target_checked(&event);
                                        draft.update(|d| {
                                            if let Some(camera) = d.camera.as_mut() {
                                                real_lens(camera, on, canvas.height);
                                            }
                                        });
                                    }
                                />
                                <span>"Real lens"</span>
                            </label>
                            <div class="axis-row camera-row">
                                <span class="label">"Focus distance"</span>
                                {number("", "Focus distance", CameraField::Focus, 1.0)}
                            </div>
                            <div class="axis-row camera-row">
                                <span class="label" title="How shallow the depth of field is: 0 keeps everything sharp">"Aperture (blur)"</span>
                                <div class="camera-control">
                                    {number("", "Aperture (blur)", CameraField::Blur, 0.5)}
                                    <span class="unit">"px"</span>
                                </div>
                            </div>
                            <button
                                type="button"
                                class="btn"
                                title="Focus on the selected item"
                                prop:disabled=move || focus_target().is_none()
                                on:click=move |_| {
                                    if let Some(distance) = focus_target() {
                                        draft.update(|d| {
                                            if let Some(camera) = d.camera.as_mut() {
                                                CameraField::Focus.set(camera, distance);
                                            }
                                        });
                                    }
                                }
                            >
                                "Focus on selection"
                            </button>
                        </div>
                    })}
                </div>
            }
        })
    };
    let problem = RwSignal::new(None::<String>);
    let id = StoredValue::new(scene_id);

    let options = move || {
        studio.collection.with(|c| {
            c.as_ref()
                .map(|c| transition_options(&c.transitions))
                .unwrap_or_default()
        })
    };
    let select = move |into: bool, label: &'static str, note: &'static str| {
        let current = move || {
            draft
                .with(|d| {
                    if into {
                        &d.transition_in
                    } else {
                        &d.transition_out
                    }
                    .clone()
                })
                .map_or_else(String::new, |p| p.to_string())
        };
        let set = move |value: String| {
            let chosen = (!value.is_empty()).then(|| TransitionPresetId::new(value));
            draft.update(|d| {
                if into {
                    d.transition_in = chosen;
                } else {
                    d.transition_out = chosen;
                }
            });
        };
        view! {
            <div class="prop-row">
                <span class="prop-label">{if into { "In" } else { "Out" }}</span>
                <div class="prop-control">
                <select class="grow" aria-label=label on:change=move |event| set(event_target_value(&event))>
                    {move || {
                        let now = current();
                        options()
                            .into_iter()
                            .map(|(value, name)| {
                                let selected = value == now;
                                view! { <option value=value selected=selected>{name}</option> }
                            })
                            .collect_view()
                    }}
                </select>
                {(!note.is_empty()).then(|| view! { <p class="help">{note}</p> })}
                </div>
            </div>
        }
    };
    let hotkey_field = NodeRef::<leptos::html::Input>::new();
    let hotkey_text =
        move || draft.with(|d| d.hotkey.as_ref().map(hotkeys::label).unwrap_or_default());
    let on_hotkey = move |event: leptos::ev::KeyboardEvent| {
        let code = event.code();
        let plain = !(event.ctrl_key() || event.alt_key() || event.shift_key() || event.meta_key());
        // Tab moves on, Escape cancels and Enter presses OK, as everywhere in a dialog.
        if plain && matches!(code.as_str(), "Tab" | "Escape" | "Enter" | "NumpadEnter") {
            return;
        }
        event.prevent_default();
        event.stop_propagation();
        if plain && matches!(code.as_str(), "Backspace" | "Delete") {
            draft.update(|d| d.hotkey = None);
            return;
        }
        if let Some(chord) = hotkeys::of_event(&event) {
            draft.update(|d| d.hotkey = Some(chord));
        }
    };
    let defaults = move |_| {
        draft.update(|d| {
            d.transition_in = None;
            d.transition_out = None;
            d.hotkey = None;
            d.show_in_multiview = true;
            d.include_audio = true;
            if keyframe_of.is_none() {
                d.background = None;
            }
        });
    };
    let ok = move |_| {
        let Some(s) = session.get() else { return };
        let built = studio.collection.with_untracked(|c| {
            let c = c.as_ref()?;
            Some(scene_edits(
                c,
                &id.get_value(),
                &before.get_value(),
                &draft.get_untracked(),
            ))
        });
        let edits = match built {
            None => {
                close();
                return;
            }
            Some(Err(why)) => {
                problem.set(Some(why));
                return;
            }
            Some(Ok(edits)) => edits,
        };
        if edits.is_empty() {
            close();
            return;
        }
        spawn_local(async move {
            match apply(&s, edits, None).await {
                Ok(_) => close(),
                Err(error) => _ = problem.try_set(Some(error.to_string())),
            }
        });
    };

    // Cancel: the draft goes, and every filter edit is put back.
    let cancel = move || {
        let edits = undo.restore();
        if let (false, Some(s)) = (edits.is_empty(), session.get()) {
            studio.apply(&s, edits);
        }
        close();
    };

    view! {
        <Modal label="Scene properties" class="props-dialog scene-props-dialog" cancel=cancel>
            <div class="modal-header">
                <div class="props-head">
                    <Icon name="layers" size=20 />
                    <div class="modal-titles">
                        <h2 class="modal-title">"Scene properties"</h2>
                        <span class="modal-sub">{subtitle}</span>
                    </div>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| cancel()>
                    "×"
                </button>
            </div>
            <PropertiesAndFilters owner=owner video=true audio=false selected=selected filters=on_filters note=note>
                // The property grid, in sections (UI-DESIGN › Forms): a note only where
                // the row needs one to be read right.
                <section class="prop-section">
                    <h4 class="eyebrow">"General"</h4>
                    <div class="prop-grid">
                        <div class="prop-row">
                            <label class="prop-label" for="scene-props-name">"Name"</label>
                            <div class="prop-control">
                                <input
                                    id="scene-props-name"
                                    type="text"
                                    class="grow"
                                    prop:value=move || draft.with(|d| d.name.clone())
                                    on:input=move |event| {
                                        let value = event_target_value(&event);
                                        draft.update(|d| d.name = value);
                                    }
                                />
                            </div>
                        </div>
                        <div class="prop-row">
                            <span class="prop-label">"Hotkey"</span>
                            <div class="prop-control">
                                <input
                                    type="text"
                                    class="hotkey-field"
                                    aria-label="Hotkey"
                                    readonly=true
                                    placeholder="None"
                                    node_ref=hotkey_field
                                    prop:value=hotkey_text
                                    on:keydown=on_hotkey
                                />
                                <button
                                    type="button"
                                    class="sm"
                                    on:click=move |_| {
                                        if let Some(field) = hotkey_field.get_untracked() {
                                            let _ = field.focus();
                                        }
                                    }
                                >
                                    "Record"
                                </button>
                                <Info text="Press the keys that switch to this scene while the field has the focus. Backspace clears it." />
                            </div>
                        </div>
                        <div class="prop-row">
                            <span class="prop-label">"Background"</span>
                            <div class="prop-control">
                                <input
                                    type="color"
                                    class="swatch"
                                    aria-label="Background color swatch"
                                    disabled=keyframe
                                    prop:value=swatch
                                    on:change=move |event| {
                                        let picked = event_target_value(&event);
                                        draft.update(|d| {
                                            d.background = Some(with_swatch(d.background.as_deref(), &picked));
                                        });
                                    }
                                />
                                <input
                                    type="text"
                                    class="color-text"
                                    aria-label="Background color"
                                    placeholder="Transparent"
                                    disabled=keyframe
                                    prop:value=shown_background
                                    on:change=move |event| {
                                        let typed = event_target_value(&event);
                                        let typed = typed.trim();
                                        draft.update(|d| {
                                            d.background = (!typed.is_empty()).then(|| typed.to_owned());
                                        });
                                    }
                                />
                                {keyframe.then(|| view! { <p class="help">{background_note.clone()}</p> })}
                            </div>
                        </div>
                    </div>
                </section>
                <section class="prop-section">
                    <h4 class="eyebrow">"Transitions"</h4>
                    <div class="prop-grid">
                        {select(true, "Transition in", "")}
                        {select(false, "Transition out", "If both scenes set one, the next scene's In wins.")}
                    </div>
                </section>
                <section class="prop-section">
                    <h4 class="eyebrow">"Output"</h4>
                    <div class="prop-grid">
                        <div class="prop-row">
                            <span class="prop-label check"></span>
                            <div class="prop-control">
                                <label class="inline-check">
                                    <input
                                        type="checkbox"
                                        prop:checked=move || draft.with(|d| d.show_in_multiview)
                                        on:change=move |event| {
                                            let shown = event_target_checked(&event);
                                            draft.update(|d| d.show_in_multiview = shown);
                                        }
                                    />
                                    <span>"Show in multiview"</span>
                                </label>
                            </div>
                        </div>
                        <div class="prop-row">
                            <span class="prop-label check"></span>
                            <div class="prop-control">
                                <label class="inline-check">
                                    <input
                                        type="checkbox"
                                        prop:checked=move || draft.with(|d| d.include_audio)
                                        on:change=move |event| {
                                            let included = event_target_checked(&event);
                                            draft.update(|d| d.include_audio = included);
                                        }
                                    />
                                    <span>"Include audio when nested"</span>
                                </label>
                                <Info text="Off, its sources don't reach the Mixer through this scene where it is nested." />
                            </div>
                        </div>
                        <Show when=move || !keyframe>
                            <div class="prop-row">
                                <span class="prop-label check"></span>
                                <div class="prop-control">
                                    <label class="inline-check">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || draft.with(|d| d.keep_warm)
                                            on:change=move |event| {
                                                let on = event_target_checked(&event);
                                                draft.update(|d| d.keep_warm = on);
                                            }
                                        />
                                        <span>"Keep warm"</span>
                                    </label>
                                    <Info text="Its videos, pages and cameras keep running while it's off program, so showing it starts nothing. It counts toward Settings › General › Keep ready." />
                                </div>
                            </div>
                        </Show>
                        <Show when=move || !keyframe && !is_group>
                            <div class="prop-row">
                                <span class="prop-label check"></span>
                                <div class="prop-control">
                                    <label class="inline-check">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || draft.with(|d| d.reflections)
                                            on:change=move |event| {
                                                let on = event_target_checked(&event);
                                                draft.update(|d| d.reflections = on);
                                            }
                                        />
                                        <span>"Reflections"</span>
                                    </label>
                                    <Info text="In a 3D scene, models lit by the scene and lit cards inside a reflection probe's box reflect what the probe sees, each by its own roughness and metalness. With Screen-space reflections turned on in Settings › 3D rendering, the models also reflect what is on screen." />
                                </div>
                            </div>
                        </Show>
                        <Show when=move || !keyframe>
                            <div class="prop-row">
                                <span class="prop-label">"Size"</span>
                                <div class="prop-control">
                                    <input
                                        type="number"
                                        class="num"
                                        min="16"
                                        max="4096"
                                        aria-label="Size width"
                                        placeholder="Canvas"
                                        prop:value=move || draft.with(|d| d.size[0].clone())
                                        on:change=move |event| {
                                            let typed = event_target_value(&event);
                                            draft.update(|d| d.size[0] = typed.trim().to_owned());
                                        }
                                    />
                                    <span>"×"</span>
                                    <input
                                        type="number"
                                        class="num"
                                        min="16"
                                        max="4096"
                                        aria-label="Size height"
                                        placeholder="Canvas"
                                        prop:value=move || draft.with(|d| d.size[1].clone())
                                        on:change=move |event| {
                                            let typed = event_target_value(&event);
                                            draft.update(|d| d.size[1] = typed.trim().to_owned());
                                        }
                                    />
                                    <Info text="Its own size, for example 1024 × 1024 for a square screen on a model. Where it's shown inside another scene, on a model's surface or by a filter, it's the box of this size in the middle of the canvas, outlined on the canvas while you edit it; what's outside the box isn't shown there. Blank uses the whole canvas. On program and in a projector it still shows the whole canvas. A 3D scene's camera sees the same box." />
                                </div>
                            </div>
                        </Show>
                        <Show when=move || !keyframe>
                            <div class="prop-row">
                                <span class="prop-label">"Resolution"</span>
                                <div class="prop-control">
                                    <input
                                        type="number"
                                        class="num"
                                        min="16"
                                        max="4096"
                                        aria-label="Resolution width"
                                        placeholder="Auto"
                                        prop:value=move || draft.with(|d| d.resolution[0].clone())
                                        on:change=move |event| {
                                            let typed = event_target_value(&event);
                                            draft.update(|d| d.resolution[0] = typed.trim().to_owned());
                                        }
                                    />
                                    <span>"×"</span>
                                    <input
                                        type="number"
                                        class="num"
                                        min="16"
                                        max="4096"
                                        aria-label="Resolution height"
                                        placeholder="Auto"
                                        prop:value=move || draft.with(|d| d.resolution[1].clone())
                                        on:change=move |event| {
                                            let typed = event_target_value(&event);
                                            draft.update(|d| d.resolution[1] = typed.trim().to_owned());
                                        }
                                    />
                                    <Info text="The pixels it's drawn with where it's shown inside another scene, on a model's surface or by a filter, for example 512 × 512 for a small screen on a model. It's still laid out and placed at the canvas's size, and its filters work in these pixels. Blank draws it as sharp as it's shown, up to the canvas. The scene on program always uses the canvas's pixels. A 3D scene keeps its box's shape, with as many pixels." />
                                </div>
                            </div>
                        </Show>
                        <Show when=move || is_group>
                            <div class="prop-row">
                                <span class="prop-label check"></span>
                                <div class="prop-control">
                                    <label class="inline-check">
                                        <input
                                            type="checkbox"
                                            prop:checked=move || draft.with(|d| d.share_space)
                                            on:change=move |event| {
                                                let on = event_target_checked(&event);
                                                draft.update(|d| d.share_space = on);
                                            }
                                        />
                                        <span>"Share the 3D space"</span>
                                    </label>
                                    <p class="help">{move || if draft.with(|d| d.share_space) {
                                        "In a 3D scene its items are drawn in that scene's space, each sorted, focused and lit on its own, and move with this group's item. Its own filters, effects, crop and blend don't apply, and a stretched group keeps its proportions. A scene shares it once: a second placement there is a flat card."
                                    } else {
                                        "Drawn as one flat card, in a 3D scene too."
                                    }}</p>
                                </div>
                            </div>
                        </Show>
                    </div>
                </section>
                <section class="prop-section camera-field">
                    <h4 class="eyebrow">"Camera"</h4>
                    <label class="camera-check">
                        <input
                            type="checkbox"
                            aria-label=camera_label
                            disabled=camera_locked
                            prop:checked=move || draft.with(|d| d.camera.is_some())
                            on:change=move |event| toggle_camera(event_target_checked(&event))
                        />
                        <span>{camera_label}</span>
                    </label>
                    <span class="field-note">{camera_note}</span>
                    {camera_fields}
                    {move || (!keyframe && draft.with(|d| d.camera.is_some())).then(|| view! {
                        <CameraMoves scene_id=id.get_value() draft=draft />
                    })}
                </section>
                {move || problem.get().map(|e| view! { <p class="problem" role="alert">{e}</p> })}
            </PropertiesAndFilters>
            <div class="modal-footer">
                <button
                    type="button"
                    class="secondary props-defaults"
                    hidden=move || on_filters.get()
                    on:click=defaults
                >
                    "Defaults"
                </button>
                <button type="button" class="secondary" on:click=move |_| cancel()>"Cancel"</button>
                <button type="button" class="primary" data-primary on:click=ok>"OK"</button>
            </div>
        </Modal>
    }
    .into_any()
}

/// Whether any of `scene`'s items already has 3D (depth, tilt, turn or its own
/// perspective), which looks different once the scene has a camera.
fn has_3d_items(collection: &Collection, scene_id: &SceneId) -> bool {
    let scene = collection
        .parent_of(scene_id)
        .or_else(|| collection.scene(scene_id));
    scene.is_some_and(|scene| {
        scene
            .items
            .iter()
            .filter_map(|item| item.geometry)
            .any(|g| {
                g.depth_px.get() != 0.0
                    || g.tilt_deg.get() != 0.0
                    || g.turn_deg.get() != 0.0
                    || g.perspective_px.is_some()
            })
    })
}

/// Turns `camera`'s depth of field on, focused on its target with a blur of
/// [`DEFAULT_BLUR_PX`] unless it has one and autofocus on, or off.
fn depth_of_field(camera: &mut SceneCamera, on: bool) {
    camera.autofocus = on;
    if on {
        camera.focus_px = Finite32::new(camera.target_distance());
        if camera.blur_px.get() == 0.0 {
            camera.blur_px = Finite32::new(DEFAULT_BLUR_PX).unwrap_or(Finite32::ZERO);
        }
    } else {
        camera.focus_px = None;
        camera.blur_px = Finite32::ZERO;
        camera.fixed_aperture = false;
    }
}

/// Turns `camera`'s fixed aperture on or off, keeping the blur it draws with
/// at its zoom and focus now: on, `blur_px` becomes the aperture that blurs by it here;
/// off, the blur the aperture gives here. Either at most [`MAX_BLUR_PX`], so at an
/// extreme zoom or focus, where the blur kept would need more, it draws less than before.
fn real_lens(camera: &mut SceneCamera, on: bool, height: u32) {
    if camera.fixed_aperture != on
        && let Some(focus) = camera.focus_px
    {
        let scale = lens_blur(1.0, height as f32, camera.fov_deg.get(), focus.get());
        let blur = camera.blur_px.get();
        let kept = if on { blur / scale } else { blur * scale };
        if let Some(kept) = Finite32::new(kept.clamp(0.0, MAX_BLUR_PX)) {
            camera.blur_px = kept;
        }
    }
    camera.fixed_aperture = on;
}

/// The blur Depth of field starts with, in canvas pixels.
const DEFAULT_BLUR_PX: f32 = 6.0;

/// The focus distance that puts the selected item of `scene_id` in focus through
/// `camera`: its box centre's distance along the view, or `None` when no item of the
/// scene is selected, it has no geometry, or it isn't in front of the camera.
fn focus_on(
    collection: &Collection,
    scene_id: &SceneId,
    selection: &crate::store::Selection,
    camera: SceneCamera,
) -> Option<f32> {
    if selection.scene.as_ref() != Some(scene_id) {
        return None;
    }
    let (_, item) = collection.item_in(Some(scene_id), selection.item.as_ref()?)?;
    let view = camera.view(collection.canvas).ok()?;
    let distance = view.depth_of(item.geometry?) as f32;
    (distance > 0.0 && distance.is_finite()).then_some(distance)
}

/// One number of a camera, to show and to set.
#[derive(Clone, Copy)]
enum CameraField {
    Position(usize),
    Target(usize),
    Fov,
    Roll,
    Focus,
    Blur,
}

impl CameraField {
    /// The camera motion property this number is.
    fn property(self) -> jstream_control::protocol::CameraProperty {
        use jstream_control::protocol::CameraProperty as C;
        match self {
            CameraField::Position(0) => C::PositionX,
            CameraField::Position(1) => C::PositionY,
            CameraField::Position(_) => C::PositionZ,
            CameraField::Target(0) => C::TargetX,
            CameraField::Target(1) => C::TargetY,
            CameraField::Target(_) => C::TargetZ,
            CameraField::Fov => C::Fov,
            CameraField::Roll => C::Roll,
            CameraField::Focus => C::Focus,
            CameraField::Blur => C::Blur,
        }
    }

    /// The field that shows camera motion property `property`, if the dialog shows it.
    fn of(property: jstream_control::protocol::CameraProperty) -> Option<CameraField> {
        [
            CameraField::Position(0),
            CameraField::Position(1),
            CameraField::Position(2),
            CameraField::Target(0),
            CameraField::Target(1),
            CameraField::Target(2),
            CameraField::Fov,
            CameraField::Roll,
            CameraField::Focus,
            CameraField::Blur,
        ]
        .into_iter()
        .find(|f| f.property() == property)
    }

    fn get(self, camera: &SceneCamera) -> f32 {
        let axis = |v: &jstream_control::protocol::Vec3, i: usize| match i {
            0 => v.x.get(),
            1 => v.y.get(),
            _ => v.z.get(),
        };
        match self {
            CameraField::Position(i) => axis(&camera.position, i),
            CameraField::Target(i) => axis(&camera.target, i),
            CameraField::Fov => camera.fov_deg.get(),
            CameraField::Roll => camera.roll_deg.get(),
            CameraField::Focus => camera.focus_px.map_or(0.0, Finite32::get),
            CameraField::Blur => camera.blur_px.get(),
        }
    }

    /// `camera` with this number set to `value`, or unchanged when it isn't finite.
    fn set(self, camera: &mut SceneCamera, value: f32) {
        let Some(value) = Finite32::new(value) else {
            return;
        };
        let axis = |v: &mut jstream_control::protocol::Vec3, i: usize| match i {
            0 => v.x = value,
            1 => v.y = value,
            _ => v.z = value,
        };
        match self {
            CameraField::Position(i) => axis(&mut camera.position, i),
            CameraField::Target(i) => axis(&mut camera.target, i),
            CameraField::Fov => camera.fov_deg = value,
            CameraField::Roll => camera.roll_deg = value,
            CameraField::Focus => camera.focus_px = Some(value),
            CameraField::Blur => camera.blur_px = value,
        }
    }
}

/// The two fields the dialog shows for a resolution or size: blank for none.
fn typed_sides(size: Option<PixelSize>) -> [String; 2] {
    size.map_or_else(Default::default, |size| {
        [size.width.to_string(), size.height.to_string()]
    })
}

/// The resolution or size typed into the dialog's two fields,
/// named `what` in its error: `None` when both are blank, else both whole numbers from
/// 16 to 4096.
///
/// # Errors
/// A sentence for the dialog when only one is typed or either is out of range.
fn typed_resolution(
    [width, height]: &[String; 2],
    what: &str,
) -> Result<Option<PixelSize>, String> {
    let (width, height) = (width.trim(), height.trim());
    if width.is_empty() && height.is_empty() {
        return Ok(None);
    }
    let side = |typed: &str| {
        typed
            .parse::<u32>()
            .ok()
            .filter(|side| SCENE_RESOLUTION_SIDES.contains(side))
    };
    match (side(width), side(height)) {
        (Some(width), Some(height)) => Ok(Some(PixelSize { width, height })),
        _ => Err(format!(
            "The {what} needs a width and a height, each from {} to {} pixels, or neither.",
            SCENE_RESOLUTION_SIDES.start(),
            SCENE_RESOLUTION_SIDES.end()
        )),
    }
}

/// The `#rrggbb` a colour swatch shows for `background`: its colour without alpha, or
/// black for none or for text that isn't a colour.
fn background_swatch(background: &str) -> String {
    parse_rgba(background.trim()).map_or_else(
        || "#000000".to_owned(),
        |[r, g, b, _]| format!("#{r:02x}{g:02x}{b:02x}"),
    )
}

/// `background` with its colour replaced by the swatch's `picked` `#rrggbb`, keeping an
/// alpha it had.
fn with_swatch(background: Option<&str>, picked: &str) -> String {
    match background.map(str::trim).and_then(parse_rgba) {
        Some([.., a]) if a != 0xff => format!("{picked}{a:02x}"),
        _ => picked.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{HotkeyBinding, LabelId, SceneInfo, SceneOptions};

    fn switch(id: &str) -> Action {
        Action::SceneSwitch {
            scene_id: SceneId::new(id),
            preset_id: None,
            via: Vec::new(),
        }
    }

    fn draft(name: &str, hotkey: Option<&str>) -> SceneDraft {
        SceneDraft {
            name: name.into(),
            hotkey: hotkey.map(Chord::new),
            ..SceneDraft::default()
        }
    }

    #[test]
    fn only_what_changed_is_sent() {
        let c = Collection::default();
        let a = SceneId::new("a");
        let before = draft("Main", None);
        assert_eq!(scene_edits(&c, &a, &before, &before), Ok(vec![]));
        // A blank name is ignored.
        assert_eq!(scene_edits(&c, &a, &before, &draft("  ", None)), Ok(vec![]));

        let mut next = draft(" Intro ", None);
        next.transition_in = Some(TransitionPresetId::new("fade"));
        assert_eq!(
            scene_edits(&c, &a, &before, &next),
            Ok(vec![
                Edit::SceneRename {
                    scene_id: a.clone(),
                    name: "Intro".into()
                },
                Edit::SceneSetTransitions {
                    scene_id: a,
                    transition_in: Some(TransitionPresetId::new("fade")),
                    transition_out: None,
                },
            ])
        );
    }

    #[test]
    fn a_new_hotkey_replaces_the_old_and_a_taken_one_is_refused() {
        let c = Collection {
            hotkeys: vec![
                HotkeyBinding::new(Chord::new("F1"), &switch("a"))
                    .with_labels(vec![LabelId::new("live")]),
                HotkeyBinding::new(Chord::new("F2"), &switch("b")),
            ],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = draft("A", Some("F1"));
        // A rebind keeps the old binding's labels.
        assert_eq!(
            scene_edits(&c, &a, &before, &draft("A", Some("F3"))),
            Ok(vec![
                Edit::HotkeyClear {
                    action: Some(switch("a")),
                    chord: Chord::new("F1")
                },
                Edit::HotkeySet {
                    chord: Chord::new("F3"),
                    action: switch("a"),
                },
                Edit::HotkeySetLabels {
                    chord: Chord::new("F3"),
                    labels: vec![LabelId::new("live")],
                },
            ])
        );
        assert_eq!(
            scene_edits(&c, &a, &before, &draft("A", None)),
            Ok(vec![Edit::HotkeyClear {
                action: Some(switch("a")),
                chord: Chord::new("F1")
            }])
        );
        // The chord's other actions stay bound.
        let mut shared = c.clone();
        let reset = Action::AudioResetLoudness {};
        shared
            .hotkeys
            .push(HotkeyBinding::new(Chord::new("F1"), &reset));
        assert_eq!(
            scene_edits(&shared, &a, &before, &draft("A", None)),
            Ok(vec![Edit::HotkeyClear {
                action: Some(switch("a")),
                chord: Chord::new("F1")
            }])
        );
        assert_eq!(
            scene_edits(&c, &a, &before, &draft("A", Some("F2"))),
            Err("F2 already switches to “b”. Clear that hotkey first.".into())
        );
    }

    /// The multiview switch sends the scene's metadata with only that flag changed.
    #[test]
    fn the_multiview_switch_keeps_the_other_metadata() {
        let mut scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        scene.meta.favourite = true;
        scene.meta.color = Some("#ff0000".into());
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert!(before.show_in_multiview);
        let hidden = SceneDraft {
            show_in_multiview: false,
            ..before.clone()
        };
        let Ok(edits) = scene_edits(&c, &a, &before, &hidden) else {
            panic!("edits");
        };
        let [Edit::SceneSetMeta { scene_id, meta }] = edits.as_slice() else {
            panic!("one set_meta, not {edits:?}");
        };
        assert_eq!(scene_id, &a);
        assert!(!meta.show_in_multiview && meta.favourite);
        assert_eq!(meta.color.as_deref(), Some("#ff0000"));
    }

    /// "Keep warm" sends `scene.set_options` with the other options kept.
    #[test]
    fn keep_warm_sends_the_scene_s_options() {
        let scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
            "include_audio": false,
        }))
        .expect("a scene");
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert!(!before.keep_warm);
        let warm = SceneDraft {
            keep_warm: true,
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &warm),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a,
                options: SceneOptions {
                    include_audio: false,
                    background: None,
                    keep_warm: true,
                    share_space: false,
                    reflections: false,
                    resolution: None,
                    size: None,
                },
            }])
        );
    }

    /// "Reflections" sends `scene.set_options` with the other options kept.
    #[test]
    fn reflections_send_the_scene_s_options() {
        let scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
            "keep_warm": true,
        }))
        .expect("a scene");
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert!(!before.reflections);
        let on = SceneDraft {
            reflections: true,
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &on),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a,
                options: SceneOptions {
                    keep_warm: true,
                    reflections: true,
                    ..SceneOptions::default()
                },
            }])
        );
    }

    /// A typed resolution sends the scene's options, blank fields clear it, and
    /// one field alone or a side out of range is refused.
    #[test]
    fn a_resolution_sends_the_scene_s_options() {
        let scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
            "resolution": {"width": 1280, "height": 720},
        }))
        .expect("a scene");
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert_eq!(before.resolution, ["1280".to_owned(), "720".to_owned()]);
        let typed = |width: &str, height: &str| SceneDraft {
            resolution: [width.to_owned(), height.to_owned()],
            ..before.clone()
        };
        let sent = |resolution| {
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a.clone(),
                options: SceneOptions {
                    resolution,
                    ..SceneOptions::default()
                },
            }])
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &typed(" 512", "256 ")),
            sent(Some(PixelSize {
                width: 512,
                height: 256
            }))
        );
        assert_eq!(scene_edits(&c, &a, &before, &typed("", "")), sent(None));
        assert_eq!(
            scene_edits(&c, &a, &before, &typed("1280", "720")),
            Ok(vec![])
        );
        for (width, height) in [("512", ""), ("8", "512"), ("512", "5000"), ("wide", "512")] {
            assert!(
                scene_edits(&c, &a, &before, &typed(width, height)).is_err(),
                "{width} x {height}"
            );
        }
    }

    /// A typed size sends the scene's options beside its resolution, blank
    /// fields clear it, and one field alone is refused.
    #[test]
    fn a_size_sends_the_scene_s_options() {
        let scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert_eq!(before.size, [String::new(), String::new()]);
        let square = SceneDraft {
            size: ["1024".to_owned(), "1024".to_owned()],
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &square),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a.clone(),
                options: SceneOptions {
                    size: Some(PixelSize {
                        width: 1024,
                        height: 1024
                    }),
                    ..SceneOptions::default()
                },
            }])
        );
        let half = SceneDraft {
            size: ["1024".to_owned(), String::new()],
            ..before.clone()
        };
        assert!(scene_edits(&c, &a, &before, &half).is_err());
    }

    /// A group's "Share the 3D space" switch sends `scene.set_options`, and
    /// "Moves with" sends `scene.set_camera_anchor` after the camera it needs; only
    /// items placing a group are offered.
    #[test]
    fn sharing_the_space_and_riding_a_group_send_their_edits() {
        use jstream_control::protocol::{Crop, ItemInfo, ItemTransform, PlacementForm};
        let item = |item: &str, source: &str| ItemInfo {
            motion: Default::default(),
            item_id: item.into(),
            source_id: source.into(),
            placement: PlacementForm::Legacy,
            transform: ItemTransform::IDENTITY,
            geometry: None,
            crop: Crop::NONE,
            visible: true,
            effects: Vec::new(),
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: jstream_control::protocol::ItemTransition::default(),
            locked: false,
            effects_space: jstream_protocol::EffectsSpace::Box,
        };
        let mut scenes: Vec<SceneInfo> = serde_json::from_value(serde_json::json!([
            {"scene_id": "main", "name": "Main", "items": []},
            {"scene_id": "rig", "name": "Rig", "role": "group", "items": []},
        ]))
        .expect("scenes");
        scenes[0].items = vec![item("card", "pic"), item("rig_item", "rig_src")];
        let sources = serde_json::from_value(serde_json::json!([
            {"source_id": "pic", "name": "Pic", "kind": {"type": "builtin", "kind": "color"}},
            {"source_id": "rig_src", "name": "Rig", "kind": {"type": "scene", "scene_id": "rig"}},
        ]))
        .expect("sources");
        let c = Collection {
            scenes,
            sources,
            ..Collection::default()
        };
        let (main, rig) = (SceneId::new("main"), SceneId::new("rig"));
        assert_eq!(
            anchor_choices(&c, &main),
            vec![(ItemId::new("rig_item"), "Rig (flat)".to_owned())]
        );

        let before = SceneDraft::of(&c, &rig).expect("the group");
        let shared = SceneDraft {
            share_space: true,
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &rig, &before, &shared),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: rig,
                options: SceneOptions {
                    share_space: true,
                    reflections: false,
                    ..SceneOptions::default()
                },
            }])
        );

        let before = SceneDraft::of(&c, &main).expect("the scene");
        let camera = SceneCamera::framing(c.canvas);
        let riding = SceneDraft {
            camera: Some(camera),
            camera_anchor: Some(ItemId::new("rig_item")),
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &main, &before, &riding),
            Ok(vec![
                Edit::SceneSetCamera {
                    scene_id: main.clone(),
                    camera: Some(camera),
                },
                Edit::SceneSetCameraAnchor {
                    scene_id: main,
                    anchor: Some(ItemId::new("rig_item")),
                },
            ])
        );
    }

    /// The nested audio switch sends `scene.set_options`.
    #[test]
    fn the_audio_switch_sends_the_scene_s_options() {
        let mut scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        scene.meta.favourite = true;
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert!(before.include_audio);
        let left_out = SceneDraft {
            include_audio: false,
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &left_out),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a,
                options: SceneOptions {
                    include_audio: false,
                    background: None,
                    keep_warm: false,
                    share_space: false,
                    reflections: false,
                    resolution: None,
                    size: None,
                },
            }])
        );
    }

    /// The background colour is one of the options; it keeps the switch, a blank one is
    /// none, and one that isn't a colour is refused before anything is sent.
    #[test]
    fn the_background_colour_sends_the_scene_s_options() {
        let mut scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "include_audio": false,
            "items": [],
        }))
        .expect("a scene");
        scene.options.background = Some("#112233".into());
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        let with = |background: &str| SceneDraft {
            background: Some(background.into()),
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &with(" #0F111580 ")),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a.clone(),
                options: SceneOptions {
                    include_audio: false,
                    background: Some("#0F111580".into()),
                    keep_warm: false,
                    share_space: false,
                    reflections: false,
                    resolution: None,
                    size: None,
                },
            }])
        );
        assert_eq!(
            scene_edits(&c, &a, &before, &with("  ")),
            Ok(vec![Edit::SceneSetOptions {
                scene_id: a.clone(),
                options: SceneOptions {
                    include_audio: false,
                    background: None,
                    keep_warm: false,
                    share_space: false,
                    reflections: false,
                    resolution: None,
                    size: None,
                },
            }])
        );
        assert_eq!(scene_edits(&c, &a, &before, &with("#112233")), Ok(vec![]));
        assert!(scene_edits(&c, &a, &before, &with("blue")).is_err());
    }

    /// Turning the camera on, changing it and turning it off each send one
    /// `scene.set_camera`; a camera the engine would refuse is refused before sending.
    #[test]
    fn the_camera_sends_scene_set_camera() {
        let scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        assert_eq!(before.camera, None);
        let framing = SceneCamera::framing(jstream_control::protocol::Canvas {
            width: 1920,
            height: 1080,
        });
        let on = SceneDraft {
            camera: Some(framing),
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &on),
            Ok(vec![Edit::SceneSetCamera {
                scene_id: a.clone(),
                camera: Some(framing),
            }])
        );
        assert_eq!(
            scene_edits(&c, &a, &on, &before),
            Ok(vec![Edit::SceneSetCamera {
                scene_id: a.clone(),
                camera: None,
            }])
        );
        let mut wide = framing;
        CameraField::Fov.set(&mut wide, 200.0);
        assert_eq!(CameraField::Fov.get(&wide), 200.0);
        let refused = SceneDraft {
            camera: Some(wide),
            ..before.clone()
        };
        assert!(scene_edits(&c, &a, &before, &refused).is_err());
        let mut moved = framing;
        CameraField::Position(2).set(&mut moved, 900.0);
        CameraField::Target(0).set(&mut moved, f32::NAN);
        assert_eq!(CameraField::Position(2).get(&moved), 900.0);
        assert_eq!(
            CameraField::Target(0).get(&moved),
            960.0,
            "a non-finite number is ignored"
        );
    }

    /// Camera motion sends `scene.set_camera_motion` when it changes. Follow
    /// pointer is a filter, so the dialog sends no follow.
    #[test]
    fn camera_motion_sends_its_edit() {
        let scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let before = SceneDraft::of(&c, &a).expect("the scene");
        let motion = crate::panels::camera_moves::with_added(&[]).expect("room");
        let after = SceneDraft {
            camera_motion: motion.clone(),
            ..before.clone()
        };
        assert_eq!(
            scene_edits(&c, &a, &before, &after),
            Ok(vec![Edit::SceneSetCameraMotion {
                scene_id: a.clone(),
                motion,
            }])
        );
    }

    /// Depth of field starts focused on the camera's target with a
    /// blur of 6 px, turns off cleanly, and Focus on selection measures the selected
    /// item's distance along the view.
    #[test]
    fn depth_of_field_starts_on_the_target_and_focuses_on_the_selection() {
        use crate::store::Selection;
        use jstream_control::protocol::{
            Crop, ItemGeometry, ItemInfo, ItemTransform, PlacementForm, Size, Vec2,
        };
        let mut geometry = ItemGeometry::try_new(
            Vec2::new(960.0, 540.0).expect("finite"),
            Size::try_new(100.0, 100.0).expect("positive"),
        )
        .expect("geometry");
        geometry.depth_px = Finite32::new(-300.0).expect("finite");
        let mut scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        scene.items.push(ItemInfo {
            item_id: "i".into(),
            source_id: "s".into(),
            placement: PlacementForm::Geometry,
            transform: ItemTransform::IDENTITY,
            geometry: Some(geometry),
            crop: Crop::NONE,
            visible: true,
            effects: Vec::new(),
            effects_space: jstream_protocol::EffectsSpace::Box,
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: jstream_control::protocol::ItemTransition::default(),
            locked: false,
            motion: Vec::new(),
        });
        let c = Collection {
            scenes: vec![scene],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let mut camera = SceneCamera::framing(c.canvas);
        depth_of_field(&mut camera, true);
        let target = camera.target_distance();
        assert_eq!(camera.focus_px.map(Finite32::get), Some(target));
        assert_eq!(camera.blur_px.get(), DEFAULT_BLUR_PX);
        assert!(camera.autofocus, "autofocus starts on");
        assert!(camera.validate().is_ok());
        let mut softer = camera;
        CameraField::Blur.set(&mut softer, 12.0);
        depth_of_field(&mut softer, true);
        assert_eq!(
            softer.blur_px.get(),
            12.0,
            "turning it on again keeps the blur"
        );
        let picked = Selection {
            scene: Some(a.clone()),
            item: Some(jstream_control::protocol::ItemId::new("i")),
            also: Vec::new(),
        };
        let focus = focus_on(&c, &a, &picked, camera).expect("in front");
        assert!((focus - (target + 300.0)).abs() < 0.01, "{focus}");
        assert_eq!(focus_on(&c, &a, &Selection::default(), camera), None);
        let mut too_soft = camera;
        CameraField::Blur.set(&mut too_soft, 80.0);
        let before = SceneDraft::of(&c, &a).expect("the scene");
        let draft = SceneDraft {
            camera: Some(too_soft),
            ..before.clone()
        };
        assert!(
            scene_edits(&c, &a, &before, &draft).is_err(),
            "a blur past 64 is refused"
        );
        depth_of_field(&mut camera, false);
        assert_eq!((camera.focus_px, camera.blur_px.get()), (None, 0.0));
        assert!(!camera.autofocus);
    }

    /// Turning Real lens on or off keeps the blur the camera draws with at its
    /// zoom and focus now, and turning the depth of field off turns it off.
    #[test]
    fn real_lens_keeps_the_blur_it_draws_with() {
        let canvas = Collection::default().canvas;
        let drawn = |c: SceneCamera| {
            c.view(canvas)
                .expect("a valid camera")
                .focus()
                .expect("a depth of field")
                .blur
        };
        let mut camera = SceneCamera::framing(canvas);
        depth_of_field(&mut camera, true);
        camera.fov_deg = Finite32::new(30.0).expect("finite");
        camera.focus_px = Finite32::new(camera.target_distance() * 1.5);
        let before = drawn(camera);
        real_lens(&mut camera, true, canvas.height);
        assert!(camera.fixed_aperture);
        assert!(
            (drawn(camera) - before).abs() < 1e-3,
            "{} vs {before}",
            drawn(camera)
        );
        camera.fov_deg = Finite32::new(15.0).expect("finite");
        assert!(drawn(camera) > before, "zooming in softens the background");
        let zoomed = drawn(camera);
        real_lens(&mut camera, false, canvas.height);
        assert!(!camera.fixed_aperture);
        assert!((drawn(camera) - zoomed).abs() < 1e-3);
        real_lens(&mut camera, true, canvas.height);
        depth_of_field(&mut camera, false);
        assert!(!camera.fixed_aperture);
    }

    /// A keyframe scene's Own camera starts from its parent's, or from the
    /// framing when the parent is 2D; any other scene starts from the framing.
    #[test]
    fn a_keyframe_starts_its_own_camera_from_its_parents_or_the_framing() {
        let scenes: Vec<SceneInfo> = serde_json::from_value(serde_json::json!([
            { "scene_id": "p", "name": "P", "items": [] },
            { "scene_id": "k", "name": "K", "items": [], "variant_of": "p" },
        ]))
        .expect("scenes");
        let mut c = Collection {
            scenes,
            ..Collection::default()
        };
        let p = SceneId::new("p");
        let k = SceneId::new("k");
        let framing = SceneCamera::framing(c.canvas);
        assert_eq!(camera_start(&c, &p), Some(framing));
        assert_eq!(
            camera_start(&c, &k),
            Some(framing),
            "a 2D parent's keyframe may have one"
        );
        let mut parents = framing;
        CameraField::Position(0).set(&mut parents, 300.0);
        c.scenes[0].camera = Some(parents);
        assert_eq!(camera_start(&c, &k), Some(parents));
        assert_eq!(camera_start(&c, &SceneId::new("gone")), None);
    }

    /// A scene whose items already have depth or angles warns that a camera changes them.
    #[test]
    fn items_with_3d_are_noticed() {
        use jstream_control::protocol::{
            Crop, ItemGeometry, ItemInfo, ItemTransform, PlacementForm, Size, Vec2,
        };
        let mut geometry = ItemGeometry::try_new(
            Vec2::new(10.0, 10.0).expect("finite"),
            Size::try_new(10.0, 10.0).expect("positive"),
        )
        .expect("geometry");
        let mut scene: SceneInfo = serde_json::from_value(serde_json::json!({
            "scene_id": "a",
            "name": "A",
            "items": [],
        }))
        .expect("a scene");
        let mut c = Collection {
            scenes: vec![scene.clone()],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        assert!(!has_3d_items(&c, &a));
        geometry.turn_deg = Finite32::new(30.0).expect("finite");
        scene.items.push(ItemInfo {
            motion: Default::default(),
            item_id: "i".into(),
            source_id: "s".into(),
            placement: PlacementForm::Geometry,
            transform: ItemTransform::IDENTITY,
            geometry: Some(geometry),
            crop: Crop::NONE,
            visible: true,
            effects: Vec::new(),
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: jstream_control::protocol::ItemTransition::default(),
            locked: false,
            effects_space: jstream_protocol::EffectsSpace::Box,
        });
        c.scenes = vec![scene];
        assert!(has_3d_items(&c, &a));
    }

    /// The swatch shows a background's colour without its alpha, and picking one keeps
    /// the alpha.
    #[test]
    fn the_swatch_keeps_a_background_s_alpha() {
        assert_eq!(background_swatch("#0F111580"), "#0f1115");
        assert_eq!(background_swatch(""), "#000000");
        assert_eq!(background_swatch("blue"), "#000000");
        assert_eq!(with_swatch(Some("#0f111580"), "#ff0000"), "#ff000080");
        assert_eq!(with_swatch(Some("#0f1115"), "#ff0000"), "#ff0000");
        assert_eq!(with_swatch(None, "#ff0000"), "#ff0000");
    }

    /// Rebinding a scene's hotkey keeps the preset its old binding switched with, and
    /// the keyframes it passes through.
    #[test]
    fn a_rebind_keeps_the_binding_s_preset() {
        let fade = Action::SceneSwitch {
            scene_id: SceneId::new("a"),
            preset_id: Some(TransitionPresetId::new("fade")),
            via: vec![SceneId::new("k")],
        };
        let c = Collection {
            hotkeys: vec![HotkeyBinding::new(Chord::new("F1"), &fade)],
            ..Collection::default()
        };
        let a = SceneId::new("a");
        let edits = scene_edits(&c, &a, &draft("A", Some("F1")), &draft("A", Some("F3")));
        assert_eq!(
            edits.map(|e| e.into_iter().last()),
            Ok(Some(Edit::HotkeySet {
                chord: Chord::new("F3"),
                action: fade,
            }))
        );
    }
}
