//! The Sources panel (spec-panels.md 2's Scene objects panel): the selected scene's items, top of the
//! stack first, under the `In “<scene>”, top to bottom` caption and the search box and
//! favourites and labels filter. Each row shows its source's type icon and name (in
//! italics when the source is placed in other scenes too), the chips of its labels, a
//! visibility eye, the tag button and a favourite star; the labels popover opens under
//! the row. The label manager opens over the rows (`labels.rs`).
//! A click selects an item (Shift adds or takes it out), a double click opens its
//! Properties dialog, F2 renames its source in place and Del removes it from the scene;
//! rows are reordered by dragging them (`item.reorder`). A nested scene's row has a caret
//! that shows its items under it (OB-04): a click on one of them opens that scene with
//! it selected, and a drop on the nested scene's row, or beside one of its items, moves
//! the dragged item into it (`item.move`). A right-click on a row opens the
//! selected items' menu (`item_menu.rs`), plus deleting the source everywhere through
//! `delete.plan`, and one on the panel's empty space opens the panel's menu, whose Add
//! source opens the Add source dialog (`add_source.rs`). The tool bar under the rows
//! (OB-10) adds a source, removes the selected items, opens the primary one's Properties
//! or Filters, and moves the selection one step up or down the stack.
//!
//! A keyframe scene lists its parent's items as it shows them (ADR-0049): the eye
//! writes the keyframe's override, and what would change the parent's items (Del,
//! dragging, Add source) is off, as the caption says. The children of the groups in its
//! tree list at its overrides too, and a click selects one there, so the Inspector
//! writes its override (#846).
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#objects

use crate::app::SessionContext;
use crate::dock::PanelId;
use crate::icons::Icon;
use crate::item_menu;
use crate::menu::{Entry, Menus};
use crate::panels::add_source::{AddSourceDialog, type_label};
use crate::panels::confirm::{Confirm, Pending};
use crate::panels::inspector::is_shared;
use crate::panels::labels::{
    LabelChips, LabelEditor, LabelManager, LabelPopover, TagButton, TagPopover, Tagged, carried,
};
use crate::panels::scenes::RenameField;
use crate::panels::tree::{
    Filter, Reorder, SearchBar, Side, Star, Tool, ToolBar, dropped_at, indent,
};
use crate::store::{Collection, SourceProblem, Studio, apply, plan_delete, plan_summary};
use crate::texture_layers;
use jstream_control::protocol::{
    BusInfo, DeleteTarget, Edit, FilterId, FilterInfo, ItemId, LabelId, Reference, SceneId,
    SceneInfo, SceneRole, SourceId, SourceInfo, SourceKind, TextureMap,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use std::collections::HashSet;

/// One row of the list, as the view needs it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Row {
    item_id: ItemId,
    source_id: SourceId,
    name: String,
    /// The source's type icon.
    icon: &'static str,
    visible: bool,
    /// Whether the item's canvas box is locked (ADR-0096).
    locked: bool,
    /// Whether the source is placed in other scenes too.
    shared: bool,
    favourite: bool,
    /// The scene the item is in: the selected one, or a scene nested in it.
    scene_id: SceneId,
    /// How deep it is nested under the selected scene's own items.
    depth: usize,
    /// Whether it is a child of a group in the selected keyframe scene's tree, shown at
    /// the keyframe's overrides, which it can override (#846, protocol 0.55).
    keyframed: bool,
    /// The scene the item nests, when that has items to show under it.
    nests: Option<SceneId>,
    /// Whether its items show under it.
    open: bool,
    /// Whether a search keeps it open, for a match inside it.
    kept: bool,
    /// The scenes its filters use (a mask, matte, clip or effect source), shown as
    /// child rows under it while it is open (OB-05).
    refs: Vec<SceneRef>,
    /// The labels the source carries, for the filter. The row's chips follow the
    /// collection themselves, so a label put on doesn't rebuild the row and close its
    /// popover.
    label_ids: Vec<LabelId>,
}

/// A scene one of a row's filters uses, for its child row (spec-panels.md O6).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct SceneRef {
    /// The filter that uses it.
    filter_id: FilterId,
    /// The scene.
    scene_id: SceneId,
    /// The scene's name.
    name: String,
    /// What the filter does with it: "Alpha mask", "Luma matte", "Clip to" or "Effect
    /// source".
    role: &'static str,
    /// Whether the filter shapes the picture (a mask's purple badge) rather than takes an
    /// effect's input (amber).
    mask: bool,
    /// Whether the filter is on; an off one's badge is grey.
    on: bool,
}

impl SceneRef {
    /// The badge's tooltip: "Alpha mask (off): uses the scene “Cam shape”".
    fn title(&self) -> String {
        let off = if self.on { "" } else { " (off)" };
        format!("{}{off}: uses the scene “{}”", self.role, self.name)
    }
}

/// The scenes `filters` use, in chain order: every scene reference in their settings.
/// The engine's `scene_mask` names its role by its `mode`; any other kind's scene is an
/// effect source.
fn scene_refs(collection: &Collection, filters: &[FilterInfo]) -> Vec<SceneRef> {
    let mut out = Vec::new();
    for filter in filters {
        let (role, mask) = match filter.kind.as_str() {
            "scene_mask" => match filter.settings.get("mode").and_then(|m| m.as_str()) {
                Some("luma") => ("Luma matte", true),
                Some("clip") => ("Clip to", true),
                _ => ("Alpha mask", true),
            },
            _ => ("Effect source", false),
        };
        for (_, value) in filter.settings.iter() {
            if let Some(Reference::Scene { scene_id }) = Reference::from_value(value) {
                let name = collection
                    .scene(&scene_id)
                    .map_or_else(|| scene_id.to_string(), |s| s.name.clone());
                out.push(SceneRef {
                    filter_id: filter.filter_id.clone(),
                    scene_id,
                    name,
                    role,
                    mask,
                    on: filter.enabled,
                });
            }
        }
    }
    out
}

impl Row {
    /// What rebuilds the row when it changes: everything but its labels.
    fn key(&self) -> Row {
        Row {
            label_ids: Vec::new(),
            ..self.clone()
        }
    }
}

/// The icon of a source of this kind: its type's, the scene icon for a nested scene.
pub(crate) fn icon_of(kind: Option<&SourceKind>) -> &'static str {
    match kind {
        Some(SourceKind::Builtin { kind }) => type_label(kind).map_or("image", |(_, icon)| icon),
        Some(SourceKind::Scene { .. }) => "layers",
        _ => "image",
    }
}

/// The selected scene's items, top of the stack first, each open nested scene's items
/// under it. `shows` says whether a row of this name, a favourite or not, carrying these
/// labels, passes the filters; while `filtering`, a nested scene shows when it or anything inside it does,
/// and opens to show its matches.
fn rows(
    collection: &Collection,
    scene_id: &SceneId,
    open: &HashSet<ItemId>,
    filtering: bool,
    shows: &dyn Fn(&str, bool, &[LabelId]) -> bool,
) -> Vec<Row> {
    let mut out = Vec::new();
    let mut walk = Walk {
        collection,
        open,
        filtering,
        shows,
        seen: vec![scene_id.clone()],
        keyframe: collection.is_keyframe(scene_id).then(|| scene_id.clone()),
    };
    walk.level(scene_id, 0, true, &mut out);
    out
}

/// The walk down the nested scenes that [`rows`] makes.
struct Walk<'a> {
    collection: &'a Collection,
    open: &'a HashSet<ItemId>,
    filtering: bool,
    shows: &'a dyn Fn(&str, bool, &[LabelId]) -> bool,
    /// The scenes on the way down, which a nested scene can't repeat.
    seen: Vec<SceneId>,
    /// The selected scene, when it is a keyframe scene: the groups in its tree list
    /// their items at its overrides.
    keyframe: Option<SceneId>,
}

impl Walk<'_> {
    /// Adds `scene_id`'s rows at `depth` to `out`. `through` says whether the level is
    /// in the selected scene's tree: the scene itself, or a group placed in it through
    /// groups only.
    fn level(&mut self, scene_id: &SceneId, depth: usize, through: bool, out: &mut Vec<Row>) {
        let collection = self.collection;
        let Some(scene) = collection.scene(scene_id) else {
            return;
        };
        // A keyframe's own items are its parent's at its overrides already; a group's in
        // its tree take them here.
        let keyframed = depth > 0 && through && self.keyframe.is_some();
        for item in scene.items.iter().rev() {
            let item = match &self.keyframe {
                Some(keyframe) if keyframed => collection
                    .keyframe_child(keyframe, &item.item_id)
                    .unwrap_or(item),
                _ => item,
            };
            let source = collection.source(&item.source_id);
            let nests = match source.map(|s| &s.kind) {
                Some(SourceKind::Scene { scene_id: nested })
                    if !self.seen.contains(nested)
                        && collection
                            .scene(nested)
                            .is_some_and(|s| !s.items.is_empty()) =>
                {
                    Some(nested.clone())
                }
                _ => None,
            };
            let mut inside = Vec::new();
            if let Some(nested) = &nests {
                let group = collection
                    .scene(nested)
                    .is_some_and(|s| s.role == SceneRole::Group);
                self.seen.push(nested.clone());
                self.level(nested, depth + 1, through && group, &mut inside);
                self.seen.pop();
            }
            let name = collection.source_name(&item.source_id);
            let favourite = source.is_some_and(|s| s.meta.favourite);
            let label_ids = source.map(|s| s.meta.labels.clone()).unwrap_or_default();
            let kept = self.filtering && !inside.is_empty();
            if self.filtering && !kept && !(self.shows)(&name, favourite, &label_ids) {
                continue;
            }
            // The source's chain applies wherever it is placed, the item's effects here.
            let mut filters = source.map(|s| s.filters.video.clone()).unwrap_or_default();
            filters.extend(item.effects.iter().cloned());
            let refs = scene_refs(collection, &filters);
            // A nested scene opens when asked; a row with only scene references starts
            // open, as the prototype's does, and its caret folds it. Any other row opens
            // when asked too: a model's objects (protocol 0.198). Its open state is part
            // of the row's key, so a toggle draws the row again.
            let toggled = self.open.contains(&item.item_id);
            let open = kept
                || if nests.is_none() && !refs.is_empty() {
                    !toggled
                } else {
                    toggled
                };
            out.push(Row {
                item_id: item.item_id.clone(),
                source_id: item.source_id.clone(),
                name,
                icon: icon_of(source.map(|s| &s.kind)),
                visible: item.visible,
                locked: item.locked,
                shared: is_shared(collection, item),
                favourite,
                scene_id: scene_id.clone(),
                depth,
                keyframed,
                nests,
                open,
                kept,
                refs,
                label_ids,
            });
            if open {
                out.append(&mut inside);
            }
        }
    }
}

/// A scene-reference child row (spec-panels.md O6): its role badge, then the scene's
/// name. A click selects the scene. It has no tag, star or eye, and isn't dragged.
fn ref_row(studio: Studio, r: SceneRef, depth: usize) -> impl IntoView {
    let title = r.title();
    let label = title.clone();
    let scene_id = r.scene_id.clone();
    let tone = match (r.on, r.mask) {
        (false, _) => "off",
        (true, true) => "mask",
        (true, false) => "fx",
    };
    let icon = if r.mask { "mask" } else { "sparkle" };
    view! {
        <li
            class="row tree-row ref-row"
            style:padding-left=indent(depth)
            data-tree-ref=r.filter_id.to_string()
        >
            <span class="tree-caret"></span>
            <button class="row-main" title=title on:click=move |_| studio.select_scene(scene_id.clone())>
                <span class=format!("ref-badge {tone}") aria-label=label>
                    <Icon name=icon size=12 />
                </span>
                <Icon name="layers" size=15 />
                <span class="tree-label">{r.name}</span>
            </button>
        </li>
    }
}

/// One object of a model item's source (protocol 0.198): its name, under the model's
/// row. The pointer over it shows that object's box on the canvas; a click selects the
/// model's item and the object (ADR-0268), which the Inspector and the canvas's gizmo
/// then move and turn. It has no tag, star or eye, and isn't dragged.
fn object_row(
    studio: Studio,
    (item_id, index): (ItemId, usize),
    name: String,
    depth: usize,
) -> impl IntoView {
    let over = (item_id.clone(), index);
    let select = (item_id.clone(), name.clone());
    let picked = (item_id.clone(), name.clone());
    let is_picked = move || studio.picked_object().as_ref() == Some(&picked);
    let title = format!("Object “{name}” of this model: select it to move and turn it");
    view! {
        <li
            class="row tree-row object-row"
            class:selected=is_picked.clone()
            aria-selected=move || if is_picked() { "true" } else { "false" }
            style:padding-left=indent(depth)
            data-tree-object=format!("{item_id}/{index}")
            on:pointerenter=move |_| studio.hovered_object.set(Some(over.clone()))
            on:pointerleave=move |_| studio.hovered_object.set(None)
        >
            <span class="tree-caret"></span>
            <button
                class="row-main"
                title=title
                on:click=move |_| studio.select_object(select.0.clone(), select.1.clone())
            >
                <Icon name="cube" size=15 />
                <span class="tree-label">{name}</span>
            </button>
        </li>
    }
}

/// One named material's base-colour texture of a model item's source (ADR-0300), or its
/// emissive or normal map (ADR-0309), under the model's row. A click opens the scene
/// that layers it: the one the model's texture slot on that material and map shows,
/// or, the first time, a new one made with the file's texture placed in it and put in
/// the model's first free slot. There the
/// texture takes filters, layers, animation and shaders like any picture, and the model
/// shows the result live.
fn texture_row(
    studio: Studio,
    session: SessionContext,
    (model, material, map): (SourceId, String, TextureMap),
    depth: usize,
) -> impl IntoView {
    let layered = {
        let (model, material) = (model.clone(), material.clone());
        Memo::new(move |_| {
            studio.collection.with(|c| {
                c.as_ref()
                    .and_then(|c| texture_layers::layer_scene(c, &model, &material, map))
            })
        })
    };
    let can_layer = {
        let model = model.clone();
        Memo::new(move |_| {
            studio.collection.with(|c| {
                c.as_ref().is_some_and(|c| {
                    texture_layers::free_slot(c, &model).is_some()
                        && c.source(&model)
                            .and_then(|s| s.settings.get("file"))
                            .is_some_and(|f| !f.is_null())
                })
            })
        })
    };
    let what = match map {
        TextureMap::BaseColor => "Texture",
        TextureMap::Emissive => "Emissive map",
        TextureMap::Normal => "Normal map",
    };
    let title = {
        let material = material.clone();
        move || {
            if layered.with(Option::is_some) {
                format!("{what} of “{material}”: open the scene that layers it")
            } else if can_layer.get() {
                format!(
                    "{what} of “{material}”: open it as a scene of its own, to add filters, \
                     layers or a shader that the model shows"
                )
            } else {
                format!("{what} of “{material}”: every texture slot of this model is in use")
            }
        }
    };
    let disabled = move || layered.with(Option::is_none) && !can_layer.get();
    let label = match texture_layers::map_words(map) {
        None => material.clone(),
        Some(words) => format!("{material} · {words}"),
    };
    let open_layer = move |_| {
        if let Some(scene) = layered.get_untracked() {
            studio.select_scene(scene);
            return;
        }
        let Some(s) = session.get() else { return };
        let ids = texture_layers::LayerIds {
            scene: SceneId::new(studio.fresh_id(&s, "scene")),
            texture: SourceId::new(studio.fresh_id(&s, "source")),
            item: ItemId::new(studio.fresh_id(&s, "item")),
            nest: SourceId::new(studio.fresh_id(&s, "source")),
        };
        let (scene, item) = (ids.scene.clone(), ids.item.clone());
        let edits = studio.collection.with_untracked(|c| {
            c.as_ref()
                .and_then(|c| texture_layers::layer_edits(c, &model, (&material, map), ids))
        });
        if let Some(edits) = edits {
            studio.apply(&s, edits);
            studio.select_scene(scene);
            studio.select_item(Some(item));
        }
    };
    view! {
        <li class="row tree-row texture-row" style:padding-left=indent(depth)>
            <span class="tree-caret"></span>
            <button class="row-main" title=title disabled=disabled on:click=open_layer>
                <Icon name="image" size=15 />
                <span class="tree-label">{label}</span>
                {move || layered.with(Option::is_some).then(|| view! {
                    <span class="ref-badge fx" aria-label="Layered">
                        <Icon name="layers" size=12 />
                    </span>
                })}
            </button>
        </li>
    }
}

/// The sources list.
#[component]
pub fn Sources() -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    // The row being renamed, by item: a source placed twice is renamed in one row.
    let renaming = RwSignal::new(None::<ItemId>);
    let pending = RwSignal::new(None::<Pending>);
    let menus = use_context::<Menus>();
    let adder = use_context::<AddSourceDialog>();
    let item_cx = item_menu::Context::from_page();
    let pasting = crate::clipboard::Pasting::from_page();
    let filter = Filter::new();
    let reorder = Reorder::new();
    // A row with audio dragged out towards the Show panel's tracks: its source's audio
    // (ADR-0216's "Add source audio").
    let show_panel = use_context::<crate::panels::show::ShowPanel>();
    let carry = move |event: &leptos::ev::PointerEvent, dropped: bool| {
        let Some(panel) = show_panel else { return };
        let source = reorder.dragged.get_untracked().and_then(|key| {
            studio.collection.with_untracked(|c| {
                let c = c.as_ref()?;
                let (_, item) = c.item(&ItemId::new(key))?;
                let source = c.source(&item.source_id)?;
                source
                    .audio
                    .is_some()
                    .then(|| (source.source_id.to_string(), source.name.clone()))
            })
        });
        match source {
            Some((id, name)) => panel.carry_source(&id, &name, event, dropped),
            None if dropped => panel.carry.set(None),
            None => {}
        }
    };
    // The nested scenes' rows that show their items, by item.
    let expanded = RwSignal::new(HashSet::<ItemId>::new());
    let manager = use_context::<LabelManager>();

    let scene = move || studio.selection.with(|s| s.scene.clone());
    // The selected scene's parent's name, when it is a keyframe scene.
    let keyframe_of = Memo::new(move |_| {
        let scene_id = scene()?;
        studio
            .collection
            .with(|c| c.as_ref()?.parent_of(&scene_id).map(|p| p.name.clone()))
    });
    let in_keyframe = move || keyframe_of.with(Option::is_some);
    let scene_name = move || {
        let scene_id = scene()?;
        studio
            .collection
            .with(|c| c.as_ref()?.scene(&scene_id).map(|s| s.name.clone()))
    };
    // Back out of a nested scene (a group) to the one above it: the scene the panel came
    // down from, kept on `trail`, or else the first scene that nests it, with the item
    // that holds it selected.
    let trail = StoredValue::new(Vec::<SceneId>::new());
    let last_scene = StoredValue::new(None::<SceneId>);
    Effect::new(move |_| {
        let Some(to) = scene() else { return };
        let from = last_scene.get_value();
        if from.as_ref() != Some(&to) {
            studio.collection.with_untracked(|c| {
                if let Some(c) = c.as_ref() {
                    trail.update_value(|t| step_trail(c, t, from.as_ref(), &to));
                }
            });
            last_scene.set_value(Some(to));
        }
    });
    let up = Memo::new(move |_| {
        let scene_id = scene()?;
        let prefer = trail.with_value(|t| t.last().cloned());
        studio.collection.with(|c| {
            let c = c.as_ref()?;
            let (parent, item) = holder(c, &scene_id, prefer.as_ref())?;
            Some((parent.clone(), item, c.scene(&parent)?.name.clone()))
        })
    });
    let go_up = move || {
        if let Some((parent, item, _)) = up.get_untracked() {
            studio.select_scene(parent);
            studio.select_item(Some(item));
        }
    };
    // The selected scene's own items, top first.
    let all_rows = move || {
        let Some(scene_id) = scene() else {
            return Vec::new();
        };
        let none = HashSet::new();
        studio.collection.with(|c| {
            c.as_ref()
                .map(|c| rows(c, &scene_id, &none, false, &|_, _, _| true))
                .unwrap_or_default()
        })
    };
    let shown_rows = move || {
        let Some(scene_id) = scene() else {
            return Vec::new();
        };
        let filtering = filter.active();
        let shows =
            |name: &str, favourite: bool, labels: &[LabelId]| filter.shows(name, favourite, labels);
        // A model's objects arriving gives its row a caret.
        studio.objects.track();
        studio.textures.track();
        expanded.with(|open| {
            studio.collection.with(|c| {
                c.as_ref()
                    .map(|c| rows(c, &scene_id, open, filtering, &shows))
                    .unwrap_or_default()
            })
        })
    };

    let ask_delete = move |source_id: SourceId, name: String| {
        let Some(s) = session.get() else { return };
        spawn_local(async move {
            match plan_delete(&s, DeleteTarget::Source { source_id }).await {
                Ok((rev, edits)) => pending.set(Some(Pending {
                    question: format!("Delete source “{name}” from every scene?"),
                    detail: plan_summary(&edits),
                    rev,
                    edits,
                })),
                Err(error) => studio.report(&error),
            }
        });
    };
    let confirm_delete = move |plan: Pending| {
        let Some(s) = session.get() else { return };
        spawn_local(async move {
            if let Err(error) = apply(&s, plan.edits, Some(plan.rev)).await {
                studio.report(&error);
            }
        });
    };
    let send = move |edit: Edit| {
        if let Some(s) = session.get() {
            studio.apply(&s, vec![edit]);
        }
    };
    // The list is top first and `item.reorder` counts from the bottom, so a drop above a
    // row goes after it in the scene's order.
    let drop = move |moved: String, target: String, side: Side| {
        let Some(scene_id) = scene() else { return };
        // A row dropped on itself, or into its own nested scene, is no move.
        if moved == target {
            return;
        }
        // Into a nested scene, or beside one of its items: an `item.move` there.
        let into = studio.collection.with_untracked(|c| {
            let c = c.as_ref()?;
            let (target_scene, item) = c.item(&ItemId::new(target.clone()))?;
            if side == Side::Into {
                let SourceKind::Scene { scene_id: nested } = &c.source(&item.source_id)?.kind
                else {
                    return None;
                };
                let top = c.scene(nested)?.items.len();
                return Some((nested.clone(), top));
            }
            if target_scene.scene_id == scene_id {
                return None;
            }
            let at = target_scene
                .items
                .iter()
                .position(|i| i.item_id == item.item_id)?;
            // The list is top first: above a row is one place higher in the stack.
            let index = if side == Side::Before { at + 1 } else { at };
            Some((target_scene.scene_id.clone(), index))
        });
        if let Some((into, index)) = into {
            send(Edit::ItemMove {
                item_id: ItemId::new(moved),
                scene_id: into,
                index: u32::try_from(index).unwrap_or(u32::MAX),
            });
            return;
        }
        if side == Side::Into {
            return;
        }
        let index = studio.collection.with_untracked(|c| {
            let order: Vec<&str> = c
                .as_ref()?
                .scene(&scene_id)?
                .items
                .iter()
                .map(|i| i.item_id.as_str())
                .collect();
            let side = match side {
                Side::Before => Side::After,
                Side::After => Side::Before,
                Side::Into => Side::Into,
            };
            dropped_at(&order, &moved.as_str(), &target.as_str(), side)
        });
        if let Some(index) = index {
            send(Edit::ItemReorder {
                item_id: ItemId::new(moved),
                index,
            });
        }
    };

    // Every driver in the collection (crate::automation), worked out once a change and
    // shared by the rows' automation badges.
    let drivers = Memo::new(move |_| {
        studio.collection.with(|c| {
            c.as_ref()
                .map(crate::automation::drivers)
                .unwrap_or_default()
        })
    });
    let row = move |row: Row| {
        let Row {
            item_id,
            source_id,
            name,
            icon,
            visible,
            locked,
            shared,
            favourite,
            scene_id: row_scene,
            depth,
            keyframed,
            nests,
            open,
            kept,
            refs,
            ..
        } = row;
        let labels = {
            let id = source_id.clone();
            Signal::derive(move || {
                studio.collection.with(|c| {
                    c.as_ref()
                        .and_then(|c| Some(carried(c, &c.source(&id)?.meta.labels)))
                        .unwrap_or_default()
                })
            })
        };
        // A badge while the source's page is granted anything (ADR-0124).
        let page_badge = {
            let id = source_id.clone();
            move || {
                studio.collection.with(|c| {
                    let c = c.as_ref()?;
                    page_api_grant(c.source(&id)?, &c.buses)
                })
            }
        };
        // A source that failed to start, or shows its file only in part, says so on its
        // row: the badge's tip is the engine's reason, which names the file. A component
        // of its own, boxed, so the row's view stays small on the stack.
        let problem_badge = {
            let id = source_id.clone();
            move || view! { <SourceProblemBadge source_id=id.clone() /> }.into_any()
        };
        // A badge while anything changes the item by itself: its motion, a mapping, a
        // key, a sequence (crate::automation), listed in its tooltip.
        let auto_badge = {
            let id = item_id.clone();
            let scene = row_scene.clone();
            move || {
                let all = drivers.read();
                studio.collection.with(|c| {
                    let c = c.as_ref()?;
                    let lines: Vec<String> = crate::automation::of_item_among(&all, c, &scene, &id)
                        .iter()
                        .filter(|d| !matches!(d.origin, crate::automation::Origin::PageApi { .. }))
                        .map(crate::automation::Driver::line)
                        .collect();
                    auto_tip(&lines)
                })
            }
        };
        let key = item_id.to_string();
        // A nested scene's item is selected in its own scene, which the panel then shows,
        // but a group's child in a keyframe's tree in the keyframe, which overrides it.
        let inside = depth > 0;
        let select_here = {
            let scene = row_scene.clone();
            move |id: ItemId| {
                if inside && !keyframed {
                    studio.select_scene(scene.clone());
                }
                studio.select_item(Some(id));
            }
        };
        let selected = {
            let id = item_id.clone();
            move || studio.selection.with(|s| s.contains(&id))
        };
        let is_renaming = {
            let id = item_id.clone();
            move || renaming.with(|r| r.as_ref() == Some(&id))
        };
        // A click selects the item alone; Shift-click adds it to the selection or takes
        // it out, as on the canvas.
        let select = {
            let id = item_id.clone();
            let select_here = select_here.clone();
            move |event: leptos::ev::MouseEvent| {
                if event.shift_key() && !inside {
                    studio.toggle_item(&id);
                } else {
                    select_here(id.clone());
                }
            }
        };
        let open_properties = {
            let id = item_id.clone();
            let select_here = select_here.clone();
            move |_| {
                if let Some(cx) = item_cx {
                    select_here(id.clone());
                    cx.properties(id.clone());
                }
            }
        };
        let rename = {
            let id = source_id.clone();
            let old = name.clone();
            move |to: String| {
                renaming.set(None);
                let to = to.trim().to_owned();
                if !to.is_empty() && to != old {
                    send(Edit::SourceRename {
                        source_id: id.clone(),
                        name: to,
                    });
                }
            }
        };
        // F2 renames the source, Del removes the item from the scene, and Ctrl+D and
        // Ctrl+Shift+D duplicate it as a reference or a clone, as the menu's hints say.
        // Ctrl+C copies the selection, or the row's item when it isn't selected, and
        // Ctrl+V pastes into the selected scene (KB-05). In a keyframe, Del, the
        // duplicates and Ctrl+V do nothing, and run no hotkey either.
        let on_key = {
            let item = item_id.clone();
            let scene_id = row_scene.clone();
            move |event: leptos::ev::KeyboardEvent| match event.key().as_str() {
                "c" | "C" if event.ctrl_key() || event.meta_key() => {
                    if let Some(p) = pasting {
                        let chosen: Vec<ItemId> = studio
                            .selection
                            .with_untracked(|s| s.items().cloned().collect());
                        let items = if chosen.contains(&item) {
                            chosen
                        } else {
                            vec![item.clone()]
                        };
                        p.copy_items(&scene_id, &items);
                    }
                }
                "v" | "V" if event.ctrl_key() || event.meta_key() => {
                    event.prevent_default();
                    if let (Some(p), Some(target)) = (pasting.filter(|_| !in_keyframe()), scene()) {
                        p.paste(&target);
                    }
                }
                "d" | "D" if event.ctrl_key() || event.meta_key() => {
                    event.prevent_default();
                    if let Some(cx) = item_cx.filter(|_| !in_keyframe()) {
                        cx.duplicate_selected(
                            &scene_id,
                            std::slice::from_ref(&item),
                            event.shift_key(),
                        );
                    }
                }
                "F2" => {
                    event.prevent_default();
                    renaming.set(Some(item.clone()));
                }
                "Delete" => {
                    event.prevent_default();
                    if !in_keyframe() {
                        send(Edit::ItemRemove {
                            item_id: item.clone(),
                        });
                    }
                }
                // Backspace backs out of a nested scene, as a file browser goes up.
                "Backspace" if up.with_untracked(Option::is_some) => {
                    event.prevent_default();
                    go_up();
                }
                _ => {}
            }
        };
        let toggle = {
            let item = item_id.clone();
            move |_: leptos::ev::MouseEvent| {
                // A nested scene's item belongs to that scene, which a keyframe doesn't
                // override, unless it is a group's in the keyframe's tree.
                if inside && in_keyframe() && !keyframed {
                    return;
                }
                // Addressed to the selected scene: in a keyframe, its override.
                send(Edit::ItemSetVisible {
                    item_id: item.clone(),
                    scene_id: if inside && !keyframed { None } else { scene() },
                    visible: !visible,
                });
            }
        };
        // The lock belongs to the item, so a keyframe sets it on its parent's item too.
        let toggle_lock = {
            let item = item_id.clone();
            move |_: leptos::ev::MouseEvent| {
                send(Edit::ItemSetLocked {
                    item_id: item.clone(),
                    locked: !locked,
                });
            }
        };
        let lock_label = format!("Lock {name}");
        let toggle_favourite = {
            let id = source_id.clone();
            move || {
                let edit = studio.collection.with_untracked(|c| {
                    let source = c.as_ref()?.source(&id)?;
                    let mut meta = source.meta.clone();
                    meta.favourite = !meta.favourite;
                    Some(Edit::SourceSetMeta {
                        source_id: id.clone(),
                        meta,
                    })
                });
                if let Some(edit) = edit {
                    send(edit);
                }
            }
        };
        // A right-click on the row opens the selected items' menu, after selecting the
        // item alone unless it is already selected. With one item, deleting its source
        // everywhere follows.
        let on_row_context = {
            let id = item_id.clone();
            let (source, name) = (source_id.clone(), name.clone());
            let row_scene = row_scene.clone();
            let select_here = select_here.clone();
            move |event: leptos::ev::MouseEvent| {
                let (Some(menus), Some(cx)) = (menus, item_cx) else {
                    return;
                };
                if inside || !studio.selection.with_untracked(|s| s.contains(&id)) {
                    select_here(id.clone());
                }
                let items: Vec<ItemId> = studio
                    .selection
                    .with_untracked(|s| s.items().cloned().collect());
                // A group's child in a keyframe's tree takes the keyframe's menu, whose
                // placement choices write its overrides and whose other choices are off.
                let Some(scene_id) = (if keyframed {
                    scene()
                } else {
                    Some(row_scene.clone())
                }) else {
                    return;
                };
                let mut entries =
                    item_menu::entries(cx, &scene_id, &items, item_menu::Scope::Objects);
                if entries.is_empty() {
                    return;
                }
                if items.len() == 1 {
                    // F2's rename, after Properties and Edit filters, which lead.
                    let rename = id.clone();
                    entries.insert(
                        2.min(entries.len()),
                        Entry::item("Rename", move || renaming.set(Some(rename.clone())))
                            .hint("F2"),
                    );
                    let (source, name) = (source.clone(), name.clone());
                    entries.extend([
                        Entry::Sep,
                        Entry::item("Delete source everywhere…", move || {
                            ask_delete(source.clone(), name.clone());
                        }),
                    ]);
                }
                menus.open(&event, entries);
            }
        };
        let drop_side = {
            let key = key.clone();
            move |side: Side| {
                let key = key.clone();
                move || {
                    reorder
                        .target
                        .with(|t| t.as_ref().is_some_and(|(id, s)| *id == key && *s == side))
                }
            }
        };
        let dragging = {
            let key = key.clone();
            move || reorder.dragged.with(|d| d.as_deref() == Some(key.as_str()))
        };
        let press = {
            let key = key.clone();
            move |event: leptos::ev::PointerEvent| {
                if !inside
                    && !in_keyframe()
                    && !filter.active()
                    && renaming.with_untracked(Option::is_none)
                {
                    reorder.down(&key, &event);
                }
            }
        };
        let shown = name.clone();
        let eye_label = format!("Show or hide {name}");
        let star_name = name.clone();
        let picker_name = name.clone();
        let popover = TagPopover::new();
        let popover_target = Tagged::Source(source_id.clone());
        let popover_indent = indent(depth);
        let container = nests.is_some();
        // A model loaded with several objects lists them under its row (protocol 0.198).
        let objects: Vec<String> = studio.objects.with_untracked(|known| {
            known
                .get(&source_id)
                .map(|objects| objects.iter().map(|o| o.name.clone()).collect())
                .unwrap_or_default()
        });
        // Its caret opens them, or opens them with the scenes its filters use.
        let object_rows = open.then(|| {
            let item = item_id.clone();
            objects
                .iter()
                .enumerate()
                .map(|(index, name)| {
                    object_row(studio, (item.clone(), index), name.clone(), depth + 1)
                })
                .collect_view()
        });
        // A model's named materials' textures, each a layer of its own (ADR-0300), their
        // emissive and normal maps too (ADR-0309).
        let textures: Vec<(String, TextureMap)> = studio.textures.with_untracked(|known| {
            known
                .get(&source_id)
                .map(|textures| {
                    textures
                        .iter()
                        .map(|t| (t.material.clone(), t.map))
                        .collect()
                })
                .unwrap_or_default()
        });
        let texture_rows = open.then(|| {
            textures
                .iter()
                .map(|(material, map)| {
                    texture_row(
                        studio,
                        session,
                        (source_id.clone(), material.clone(), *map),
                        depth + 1,
                    )
                })
                .collect_view()
        });
        let caret =
            (nests.is_some() || !refs.is_empty() || !objects.is_empty() || !textures.is_empty())
                .then(|| {
                    let id = item_id.clone();
                    let label = format!("{} {name}", if open { "Collapse" } else { "Expand" });
                    let toggle = move |_| {
                        expanded.update(|open| {
                            if !open.remove(&id) {
                                open.insert(id.clone());
                            }
                        });
                    };
                    view! {
                        <button
                            type="button"
                            class="tree-caret"
                            aria-label=label
                            aria-expanded=open.to_string()
                            disabled=kept
                            on:click=toggle
                        >
                            {if open { "▾" } else { "▸" }}
                        </button>
                    }
                });
        view! {
            <li
                class="row tree-row"
                class:selected=selected
                class:hidden=!visible
                class:inside=inside
                class:drop-before=drop_side(Side::Before)
                class:drop-after=drop_side(Side::After)
                class:drop-into=drop_side(Side::Into)
                class:dragging=dragging
                style:padding-left=indent(depth)
                data-tree-id=key
                data-tree-container=container.then_some("true")
                on:contextmenu=on_row_context
                on:keydown=on_key
                on:pointerdown=press
            >
                {match caret {
                    Some(caret) => caret.into_any(),
                    None => view! { <span class="tree-caret"></span> }.into_any(),
                }}
                <Show
                    when=is_renaming
                    fallback=move || {
                        let name = shown.clone();
                        view! {
                            <button class="row-main" on:click=select.clone() on:dblclick=open_properties.clone()>
                                <Icon name=icon size=15 />
                                <span class="tree-label" class:reference=shared>{name}</span>
                            </button>
                        }
                    }
                >
                    <RenameField value=name.clone() done=rename.clone() />
                </Show>
                <LabelChips labels=labels />
                {move || page_badge().map(|tip| view! {
                    <span class="page-api-badge" title=tip.clone() aria-label=tip>"API"</span>
                })}
                {problem_badge}
                {move || auto_badge().map(|tip| view! {
                    <span class="auto-badge" title=tip.clone() aria-label=tip><Icon name="bolt" size=12 /></span>
                })}
                <button
                    type="button"
                    class="hov tree-tool eye"
                    class:on=!visible
                    title="Visible in this scene"
                    aria-label=eye_label
                    aria-pressed=(!visible).to_string()
                    on:click=toggle
                >
                    <Icon name=if visible { "eye" } else { "eye-off" } size=14 />
                </button>
                <button
                    type="button"
                    class="hov tree-tool lock"
                    class:on=locked
                    title="Lock on the canvas"
                    aria-label=lock_label
                    aria-pressed=locked.to_string()
                    on:click=toggle_lock
                >
                    <Icon name="lock" size=14 />
                </button>
                <TagButton popover=popover name=picker_name />
                <Star name=star_name on=Signal::stored(favourite) toggle=toggle_favourite />
            </li>
            {move || popover.open.get().then(|| view! {
                <li class="tree-pop-row">
                    <LabelPopover popover=popover target=popover_target.clone() indent=popover_indent.clone() />
                </li>
            })}
            {open.then(|| refs.into_iter().map(|r| ref_row(studio, r, depth + 1)).collect_view())}
            {object_rows}
            {texture_rows}
        }
    };

    // A right-click in the panel opens its menu (spec-workspace.md 5.2.4).
    let on_context = move |event: leptos::ev::MouseEvent| {
        let (Some(menus), Some(scene_id)) = (menus, scene()) else {
            return;
        };
        let group_into = scene_id.clone();
        let paste_into = scene_id.clone();
        let open = move |scene_type: bool| {
            let scene_id = scene_id.clone();
            move || {
                if let Some(adder) = adder {
                    adder.open(scene_id.clone(), scene_type);
                }
            }
        };
        let select_all = move || {
            let items: Vec<ItemId> = all_rows().into_iter().rev().map(|r| r.item_id).collect();
            studio.select_items(items);
        };
        let fixed = adder.is_none() || in_keyframe();
        menus.open(
            &event,
            vec![
                Entry::item("Add source…", open(false)).disabled_if(fixed),
                Entry::item("Add scene as source…", open(true)).disabled_if(fixed),
                {
                    Entry::item("New group", move || {
                        if let Some(cx) = item_cx {
                            let items: Vec<ItemId> = studio
                                .selection
                                .with_untracked(|s| s.items().cloned().collect());
                            cx.group(&group_into, &items);
                        }
                    })
                    .disabled_if(item_cx.is_none() || in_keyframe())
                },
                Entry::Sep,
                Entry::item("Select all", select_all).hint("Ctrl+A"),
                {
                    Entry::item("Paste", move || {
                        if let Some(p) = pasting {
                            p.paste(&paste_into);
                        }
                    })
                    .hint("Ctrl+V")
                    .disabled_if(!pasting.is_some_and(|p| p.clipboard.has_items()) || in_keyframe())
                },
            ],
        );
    };

    // The tool bar (OB-10) acts on the selected items of the shown scene, top first.
    let chosen = move || {
        let Some(scene_id) = scene() else {
            return Vec::new();
        };
        studio.collection.with(|c| {
            let Some(order) = c.as_ref().and_then(|c| c.scene(&scene_id)) else {
                return Vec::new();
            };
            studio.selection.with(|s| {
                order
                    .items
                    .iter()
                    .rev()
                    .map(|i| i.item_id.clone())
                    .filter(|id| s.contains(id))
                    .collect::<Vec<ItemId>>()
            })
        })
    };
    // The reorders one arrow would send: none at the edge, so the arrow turns off there.
    let moves = move |layer: item_menu::Layer| -> Vec<Edit> {
        let Some(scene_id) = scene() else {
            return Vec::new();
        };
        let items = chosen();
        let order: Vec<ItemId> = studio.collection.with(|c| {
            c.as_ref()
                .and_then(|c| c.scene(&scene_id))
                .map(|s| s.items.iter().map(|i| i.item_id.clone()).collect())
                .unwrap_or_default()
        });
        item_menu::restack(&order, &items, layer)
            .into_iter()
            .map(|(item_id, index)| Edit::ItemReorder { item_id, index })
            .collect()
    };
    let restack = move |layer: item_menu::Layer| {
        let edits = untrack(|| moves(layer));
        if let Some(s) = session.get()
            && !edits.is_empty()
        {
            studio.apply(&s, edits);
        }
    };
    let primary = move || chosen().into_iter().next();
    let tools = vec![
        Tool::new(
            "Add source",
            "plus",
            move || adder.is_none() || scene().is_none() || in_keyframe(),
            move || {
                if let (Some(adder), Some(scene_id)) = (adder, scene()) {
                    adder.open(scene_id, false);
                }
            },
        ),
        Tool::new(
            "Remove from scene",
            "trash",
            move || item_cx.is_none() || chosen().is_empty() || in_keyframe(),
            move || {
                if let Some(cx) = item_cx {
                    cx.remove(&chosen());
                }
            },
        ),
        Tool::new(
            "Properties",
            "gear",
            move || item_cx.is_none() || chosen().len() != 1,
            move || {
                if let (Some(cx), Some(id)) = (item_cx, primary()) {
                    cx.properties(id);
                }
            },
        ),
        Tool::new(
            "Filters",
            "sliders",
            move || item_cx.is_none() || chosen().len() != 1,
            move || {
                if let (Some(cx), Some(id)) = (item_cx, primary()) {
                    cx.filters(id);
                }
            },
        ),
        Tool::new(
            "Move up",
            "up",
            move || in_keyframe() || moves(item_menu::Layer::Forward).is_empty(),
            move || restack(item_menu::Layer::Forward),
        ),
        Tool::new(
            "Move down",
            "down",
            move || in_keyframe() || moves(item_menu::Layer::Backward).is_empty(),
            move || restack(item_menu::Layer::Backward),
        ),
    ];

    view! {
        <section class="panel sources-panel tree-panel" on:contextmenu=on_context>
            <h2>"Sources"</h2>
            <SearchBar what="sources" filter=filter labels=PanelId::Objects />
            {move || manager.is_some_and(|m| m.shown_in(PanelId::Objects)).then(|| view! { <LabelEditor /> })}
            <Confirm pending=pending confirm=confirm_delete />
            <Show
                when=move || scene().is_some()
                fallback=|| view! { <p class="placeholder">"Select a scene."</p> }
            >
                <div class="tree-head">
                    {move || up.get().map(|(_, _, parent)| {
                        let label = format!("Back to “{parent}”");
                        view! {
                            <button
                                type="button"
                                class="tree-up"
                                title=format!("{label} (Backspace)")
                                aria-label=label
                                on:click=move |_| go_up()
                            >
                                <Icon name="up" size=12 />
                                {parent.clone()}
                            </button>
                            <span class="tree-up-sep" aria-hidden="true">"›"</span>
                        }
                    })}
                    <p class="tree-caption">"In “" {scene_name} "”, top to bottom"</p>
                </div>
                {move || keyframe_of.get().map(|parent| view! {
                    <p class="tree-caption keyframe-note">
                        "Keyframe of “" {parent} "”: its objects. Add, remove and restack them there."
                    </p>
                })}
                <ul
                    class="rows tree-rows"
                    class:reordering=move || reorder.dragged.with(Option::is_some)
                    on:pointermove=move |event| {
                        reorder.moved(&event);
                        carry(&event, false);
                    }
                    on:pointerup=move |event| {
                        carry(&event, true);
                        reorder.up(drop);
                    }
                    on:pointercancel=move |_| {
                        if let Some(panel) = show_panel {
                            panel.carry.set(None);
                        }
                        reorder.cancel();
                    }
                >
                    <For each=shown_rows key=Row::key children=row />
                </ul>
                {move || {
                    let none = all_rows().is_empty();
                    if none {
                        Some(view! {
                            <p class="placeholder">
                                "No sources yet. Click + below, or right-click here, to add one."
                            </p>
                        }.into_any())
                    } else if shown_rows().is_empty() {
                        Some(view! { <p class="placeholder">"Nothing matches these filters."</p> }.into_any())
                    } else {
                        None
                    }
                }}
            </Show>
            <ToolBar label="Source tools" tools=tools />
        </section>
    }
}

/// The automation badge's tooltip: "Automated: " and each driver on its own line, or
/// `None` when nothing drives the item.
pub fn auto_tip(lines: &[String]) -> Option<String> {
    (!lines.is_empty()).then(|| format!("Automated:\n{}", lines.join("\n")))
}

/// What a `browser` source's page is granted, as its Sources badge's tooltip ("Page API:
/// clock, visibility, scenes, audio levels (Mic)"), or `None` while `page_api` is off
/// (ADR-0124). It reads the settings as the engine does: each kind only while its own
/// checkbox is on.
pub fn page_api_grant(source: &SourceInfo, buses: &[BusInfo]) -> Option<String> {
    let builtin = matches!(&source.kind, SourceKind::Builtin { kind } if kind == "browser");
    let on = |param: &str| {
        source
            .settings
            .get(param)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    if !builtin || !on("page_api") {
        return None;
    }
    let mut kinds = vec!["clock".to_owned(), "visibility".to_owned()];
    if on("page_api_scenes") {
        kinds.push("scenes".into());
    }
    let names = source
        .settings
        .get("page_api_values")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .trim();
    if on("page_api_shared_values") && !names.is_empty() {
        kinds.push(format!("shared values ({names})"));
    }
    if on("page_api_audio")
        && let Some(Reference::Bus { bus_id }) = source
            .settings
            .get("page_api_bus")
            .and_then(Reference::from_value)
    {
        let name = buses
            .iter()
            .find(|bus| bus.bus_id == bus_id)
            .map_or_else(|| bus_id.to_string(), |bus| bus.name.clone());
        kinds.push(format!("audio levels ({name})"));
    }
    if on("page_api_tempo") {
        kinds.push("tempo".to_owned());
    }
    if on("page_api_midi") {
        let input = source
            .settings
            .get("page_api_midi_input")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .trim();
        kinds.push(if input.is_empty() {
            "MIDI (every input)".to_owned()
        } else {
            format!("MIDI ({input})")
        });
    }
    if on("page_api_data") {
        // As the engine reads it: only an empty name means every sender.
        let input = source
            .settings
            .get("page_api_data_input")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        kinds.push(if input.is_empty() {
            "DAW data (every sender)".to_owned()
        } else {
            format!("DAW data ({input})")
        });
    }
    Some(format!("Page API: {}", kinds.join(", ")))
}

/// The item that nests `scene_id` one level up, and the scene it is in: in `prefer`, the
/// scene the panel came down from, when that holds it, or else the first scene that does.
/// None for a scene no other one nests (a top-level scene), and for a keyframe.
fn holder(
    c: &Collection,
    scene_id: &SceneId,
    prefer: Option<&SceneId>,
) -> Option<(SceneId, ItemId)> {
    let pick = |scene: &SceneInfo| -> Option<(SceneId, ItemId)> {
        if &scene.scene_id == scene_id || scene.variant_of.is_some() {
            return None;
        }
        let item = scene.items.iter().find(|item| {
            c.source(&item.source_id).is_some_and(|source| {
                matches!(&source.kind, SourceKind::Scene { scene_id: nested } if nested == scene_id)
            })
        })?;
        Some((scene.scene_id.clone(), item.item_id.clone()))
    };
    prefer
        .and_then(|p| c.scene(p))
        .and_then(pick)
        .or_else(|| c.scenes.iter().find_map(pick))
}

/// The trail of scenes the panel came down through, after the selection moves from
/// `from` to `to`: down into a scene `from` nests adds `from`, back up to a scene on the
/// trail cuts it there, and anything else starts it over.
fn step_trail(c: &Collection, trail: &mut Vec<SceneId>, from: Option<&SceneId>, to: &SceneId) {
    if let Some(at) = trail.iter().position(|s| s == to) {
        trail.truncate(at);
    } else if let Some(from) =
        from.filter(|from| holder(c, to, Some(from)).is_some_and(|(scene, _)| &scene == *from))
    {
        trail.push(from.clone());
    } else {
        trail.clear();
    }
}

/// A source's "Failed" or "Partial" badge on its row, with the engine's reason as its tip
/// (protocol 0.202). Nothing while the source has no problem.
#[component]
fn SourceProblemBadge(source_id: SourceId) -> impl IntoView {
    let studio = expect_context::<Studio>();
    move || {
        studio
            .problems
            .with(|p| p.get(&source_id).cloned())
            .map(|problem| {
                let failed = matches!(problem, SourceProblem::Failed(_));
                let tip = if failed {
                    format!("Failed to load: {}", problem.text())
                } else {
                    problem.text().to_owned()
                };
                view! {
                    <span
                        class="source-problem-badge"
                        class:failed=failed
                        title=tip.clone()
                        aria-label=tip
                        role=failed.then_some("alert")
                    >
                        {if failed { "Failed" } else { "Partial" }}
                    </span>
                }
            })
    }
}

#[cfg(test)]
mod tests {
    use super::rows;
    use crate::store::Collection;
    use jstream_control::protocol::ItemId;
    use jstream_control::protocol::{
        Canvas, Crop, Finite32, ItemInfo, ItemTransform, PlacementForm, SceneId, SceneInfo,
        SceneRole, SourceInfo, SourceKind,
    };
    use std::collections::HashSet;

    fn collection() -> Collection {
        let item = |id: &str, source: &str, visible: bool| ItemInfo {
            motion: Default::default(),
            item_id: id.into(),
            source_id: source.into(),
            placement: PlacementForm::Legacy,
            transform: ItemTransform::IDENTITY,
            geometry: None,
            crop: Crop::NONE,
            visible,
            effects: Vec::new(),
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: jstream_control::protocol::ItemTransition::default(),
            locked: false,
            effects_space: jstream_protocol::EffectsSpace::Box,
        };
        Collection {
            canvas: Canvas {
                width: 1280,
                height: 720,
            },
            sources: vec![SourceInfo {
                source_id: "cam".into(),
                name: "Camera".into(),
                kind: SourceKind::Builtin {
                    kind: "webcam".into(),
                },
                settings: Default::default(),
                duplicated_from: None,
                audio: None,
                filters: Default::default(),
                meta: Default::default(),
            }],
            scenes: vec![SceneInfo {
                overrides: Vec::new(),
                filters: Default::default(),
                variant_of: None,
                scene_id: "main".into(),
                name: "Main".into(),
                role: SceneRole::Scene,
                folder: None,
                meta: Default::default(),
                options: Default::default(),
                camera_anchor: None,
                camera_motion: Vec::new(),
                ptz_shots: Vec::new(),
                camera_follow: None,
                timelines: Vec::new(),
                items: vec![item("bottom", "cam", true), item("top", "gone", false)],
                transition_in: None,
                transition_out: None,
                camera: None,
            }],
            ..Collection::default()
        }
    }

    fn all(c: &Collection, scene: &str) -> Vec<super::Row> {
        rows(
            c,
            &SceneId::new(scene),
            &HashSet::new(),
            false,
            &|_, _, _| true,
        )
    }

    /// `main` holds the camera and a nested `grp`, which holds a logo and a nested
    /// `inner` holding a title; `inner` also nests `grp`, which the walk doesn't repeat.
    fn nested() -> Collection {
        let mut c = collection();
        let scene = |id: &str, items: Vec<ItemInfo>| SceneInfo {
            scene_id: id.into(),
            name: id.into(),
            camera_anchor: None,
            camera_motion: Vec::new(),
            ptz_shots: Vec::new(),
            camera_follow: None,
            timelines: Vec::new(),
            items,
            ..c.scenes[0].clone()
        };
        let source = |id: &str, kind: SourceKind| SourceInfo {
            source_id: id.into(),
            name: id.to_uppercase(),
            kind,
            ..c.sources[0].clone()
        };
        let shows = |scene: &str| SourceKind::Scene {
            scene_id: scene.into(),
        };
        let item = |id: &str, source: &str| ItemInfo {
            item_id: id.into(),
            source_id: source.into(),
            ..c.scenes[0].items[0].clone()
        };
        c.sources.extend([
            source("grp_src", shows("grp")),
            source("inner_src", shows("inner")),
            source(
                "logo",
                SourceKind::Builtin {
                    kind: "image".into(),
                },
            ),
            source(
                "title",
                SourceKind::Builtin {
                    kind: "text".into(),
                },
            ),
        ]);
        c.scenes = vec![
            scene("main", vec![item("cam", "cam"), item("g", "grp_src")]),
            scene("grp", vec![item("logo1", "logo"), item("in", "inner_src")]),
            scene(
                "inner",
                vec![item("title1", "title"), item("loop", "grp_src")],
            ),
        ];
        c
    }

    fn shown(rows: &[super::Row]) -> Vec<String> {
        rows.iter()
            .map(|r| {
                let caret = match (&r.nests, r.open) {
                    (None, _) => "",
                    (Some(_), true) => "-",
                    (Some(_), false) => "+",
                };
                format!(
                    "{}{}{caret}@{}",
                    "  ".repeat(r.depth),
                    r.item_id,
                    r.scene_id
                )
            })
            .collect()
    }

    #[test]
    fn a_nested_scene_opens_to_show_its_items() {
        let c = nested();
        assert_eq!(shown(&all(&c, "main")), ["g+@main", "cam@main"]);
        let open: HashSet<ItemId> = [ItemId::new("g"), ItemId::new("in")].into();
        let rows = rows(&c, &SceneId::new("main"), &open, false, &|_, _, _| true);
        assert_eq!(
            shown(&rows),
            [
                "g-@main",
                "  in-@grp",
                "    loop@inner",
                "    title1@inner",
                "  logo1@grp",
                "cam@main",
            ]
        );
    }

    /// In a keyframe scene a group's children in its tree list at the keyframe's
    /// overrides and can be overridden there; a plain nested scene's can't (#846).
    #[test]
    fn a_keyframe_lists_its_groups_children_at_its_overrides() {
        let mut c = nested();
        c.scenes[1].role = SceneRole::Group;
        let mut keyframe = c.scenes[0].clone();
        keyframe.scene_id = "k".into();
        keyframe.variant_of = Some("main".into());
        c.scenes.push(keyframe);
        // `logo1` hidden in the keyframe: what `Collection::from_result` derives.
        let mut children = c.scenes[1].items.clone();
        children[0].visible = false;
        c.keyframe_children.insert("k".into(), children);
        let open: HashSet<ItemId> = [ItemId::new("g"), ItemId::new("in")].into();
        let rows = rows(&c, &SceneId::new("k"), &open, false, &|_, _, _| true);
        let facts: Vec<(String, bool, bool)> = rows
            .iter()
            .map(|r| (r.item_id.to_string(), r.keyframed, r.visible))
            .collect();
        let fact = |id: &str, keyframed: bool, visible: bool| (id.to_owned(), keyframed, visible);
        assert_eq!(
            facts,
            [
                fact("g", false, true),
                fact("in", true, true),
                fact("loop", false, true),
                fact("title1", false, true),
                fact("logo1", true, false),
                fact("cam", false, true),
            ]
        );
        // In the parent nothing is keyframed, and the group's own items show as they are.
        let rows = rows_of(&c, "main", &open);
        assert!(rows.iter().all(|r| !r.keyframed));
        assert!(rows.iter().all(|r| r.visible));
    }

    fn rows_of(c: &Collection, scene: &str, open: &HashSet<ItemId>) -> Vec<super::Row> {
        rows(c, &SceneId::new(scene), open, false, &|_, _, _| true)
    }

    /// A plain item's row (a model's, whose caret shows its objects) opens when asked, and
    /// its key changes with it, so the list draws it again (#1879's check on a real
    /// model: the caret did nothing).
    #[test]
    fn a_plain_row_opens_when_asked_and_its_key_changes() {
        let c = nested();
        let shut = rows_of(&c, "main", &HashSet::new());
        let cam = |rows: &[super::Row]| rows.iter().find(|r| r.item_id.as_str() == "cam").cloned();
        let open = rows_of(&c, "main", &HashSet::from([ItemId::new("cam")]));
        let (shut, open) = (cam(&shut).expect("a row"), cam(&open).expect("a row"));
        assert!(!shut.open && open.open);
        assert_ne!(shut.key(), open.key());
    }

    #[test]
    fn a_search_keeps_the_nested_scenes_that_hold_a_match_open() {
        let c = nested();
        let rows = rows(
            &c,
            &SceneId::new("main"),
            &HashSet::new(),
            true,
            &|name, _, _| name == "TITLE",
        );
        assert_eq!(shown(&rows), ["g-@main", "  in-@grp", "    title1@inner"]);
        assert!(rows[0].kept && rows[1].kept && !rows[2].kept);
    }

    #[test]
    fn a_label_inside_a_nested_scene_keeps_its_scenes_open() {
        let mut c = nested();
        let label = super::LabelId::new("lower-third");
        for source in &mut c.sources {
            if source.source_id.as_str() == "title" {
                source.meta.labels = vec![label.clone()];
            }
        }
        let rows = rows(
            &c,
            &SceneId::new("main"),
            &HashSet::new(),
            true,
            &|_, _, labels| labels.contains(&label),
        );
        assert_eq!(shown(&rows), ["g-@main", "  in-@grp", "    title1@inner"]);
        assert_eq!(rows[2].label_ids, std::slice::from_ref(&label));
        assert!(rows[0].label_ids.is_empty() && rows[0].kept);
    }

    #[test]
    fn rows_list_the_top_of_the_stack_first() {
        let rows = all(&collection(), "main");
        let ids: Vec<&str> = rows.iter().map(|r| r.item_id.as_str()).collect();
        assert_eq!(ids, ["top", "bottom"]);
        assert!(!rows[0].visible && rows[1].visible);
        assert_eq!(
            (rows[1].name.as_str(), rows[1].icon, rows[1].shared),
            ("Camera", "webcam", false)
        );
        assert_eq!(rows[0].name, "gone", "a missing source shows its ID");
        assert!(all(&collection(), "other").is_empty());
    }

    /// OB-05: a mask filter on the camera's source and a displacement-like effect on
    /// the item show their scenes as child rows, open until folded.
    #[test]
    fn filters_that_use_a_scene_show_it_under_the_object() {
        use jstream_control::protocol::{FilterInfo, Settings};
        use serde_json::json;
        let mut c = collection();
        let mut shape = c.scenes[0].clone();
        shape.scene_id = "shape".into();
        shape.name = "Cam shape".into();
        shape.items.clear();
        c.scenes.push(shape);
        let filter = |id: &str, kind: &str, on: bool, settings: Settings| FilterInfo {
            filter_id: id.into(),
            kind: kind.into(),
            enabled: on,
            settings,
        };
        let scene = json!({"type": "scene", "scene_id": "shape"});
        c.sources[0].filters.video = vec![
            filter(
                "f1",
                "scene_mask",
                false,
                [("scene", scene.clone()), ("mode", json!("luma"))]
                    .into_iter()
                    .collect(),
            ),
            filter("f2", "blur", true, Settings::new()),
        ];
        c.scenes[0].items[0].effects = vec![filter(
            "f3",
            "warp",
            true,
            [("map", scene)].into_iter().collect(),
        )];
        let rows = all(&c, "main");
        let cam = rows
            .iter()
            .find(|r| r.item_id == ItemId::new("bottom"))
            .expect("row");
        assert!(cam.open, "open by default");
        let refs: Vec<(&str, &str, bool, bool)> = cam
            .refs
            .iter()
            .map(|r| (r.role, r.name.as_str(), r.mask, r.on))
            .collect();
        assert_eq!(
            refs,
            [
                ("Luma matte", "Cam shape", true, false),
                ("Effect source", "Cam shape", false, true)
            ]
        );
        assert_eq!(
            cam.refs[0].title(),
            "Luma matte (off): uses the scene “Cam shape”"
        );
        // The caret folds it.
        let folded: HashSet<ItemId> = [ItemId::new("bottom")].into();
        let rows = super::rows(&c, &SceneId::new("main"), &folded, false, &|_, _, _| true);
        assert!(
            !rows
                .iter()
                .find(|r| r.item_id == ItemId::new("bottom"))
                .expect("row")
                .open
        );
        // Without scene references nothing opens.
        assert!(!all(&collection(), "main")[1].open);
    }

    #[test]
    fn the_badge_names_what_a_page_is_granted() {
        use super::page_api_grant;
        use jstream_control::protocol::{BusId, BusInfo, Reference};
        use serde_json::json;
        let page = |pairs: &[(&str, serde_json::Value)]| SourceInfo {
            source_id: "page".into(),
            name: "Page".into(),
            kind: SourceKind::Builtin {
                kind: "browser".into(),
            },
            settings: pairs
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
            duplicated_from: None,
            audio: None,
            filters: Default::default(),
            meta: Default::default(),
        };
        let mic: BusInfo = serde_json::from_value(
            json!({"bus_id": "mic", "name": "Mic", "gain_db": 0.0, "muted": false}),
        )
        .expect("a bus");
        let bus = Reference::Bus {
            bus_id: BusId::new("mic"),
        }
        .to_value();
        assert_eq!(page_api_grant(&page(&[]), &[]), None);
        assert_eq!(
            page_api_grant(&page(&[("page_api", json!(true))]), &[]).as_deref(),
            Some("Page API: clock, visibility")
        );
        // Names and a bus without their checkboxes grant nothing.
        let unchecked = page(&[
            ("page_api", json!(true)),
            ("page_api_values", json!("status.*")),
            ("page_api_bus", bus.clone()),
        ]);
        assert_eq!(
            page_api_grant(&unchecked, std::slice::from_ref(&mic)).as_deref(),
            Some("Page API: clock, visibility")
        );
        let all = page(&[
            ("page_api", json!(true)),
            ("page_api_scenes", json!(true)),
            ("page_api_shared_values", json!(true)),
            ("page_api_values", json!("status.*")),
            ("page_api_audio", json!(true)),
            ("page_api_bus", bus),
            ("page_api_tempo", json!(true)),
            ("page_api_midi", json!(true)),
            ("page_api_midi_input", json!("Keys")),
            ("page_api_data", json!(true)),
            ("page_api_data_input", json!("Bitwig")),
        ]);
        assert_eq!(
            page_api_grant(&all, &[mic]).as_deref(),
            Some(
                "Page API: clock, visibility, scenes, shared values (status.*), audio levels \
                 (Mic), tempo, MIDI (Keys), DAW data (Bitwig)"
            )
        );
        // The DAW data with no sender named reads every sender's keys.
        assert_eq!(
            page_api_grant(
                &page(&[("page_api", json!(true)), ("page_api_data", json!(true))]),
                &[]
            )
            .as_deref(),
            Some("Page API: clock, visibility, DAW data (every sender)")
        );
    }

    #[test]
    fn a_nested_scene_backs_out_to_the_scene_it_came_down_from() {
        let c = nested();
        let id = |s: &str| SceneId::new(s);
        // A top-level scene has nothing above it; a nested one has the first holder.
        assert_eq!(super::holder(&c, &id("main"), None), None);
        assert_eq!(
            super::holder(&c, &id("grp"), None),
            Some((id("main"), ItemId::new("g")))
        );
        // `grp` is in `main` and in `inner`: the scene it came from wins.
        assert_eq!(
            super::holder(&c, &id("grp"), Some(&id("inner"))),
            Some((id("inner"), ItemId::new("loop")))
        );
        // Down main → grp → inner keeps the trail; back up to grp cuts it there.
        let mut trail = Vec::new();
        super::step_trail(&c, &mut trail, Some(&id("main")), &id("grp"));
        super::step_trail(&c, &mut trail, Some(&id("grp")), &id("inner"));
        assert_eq!(trail, vec![id("main"), id("grp")]);
        super::step_trail(&c, &mut trail, Some(&id("inner")), &id("grp"));
        assert_eq!(trail, vec![id("main")]);
        // A jump to an unrelated scene starts it over.
        super::step_trail(&c, &mut trail, Some(&id("grp")), &id("main"));
        assert!(trail.is_empty());
    }
}
