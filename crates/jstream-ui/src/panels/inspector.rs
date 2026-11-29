//! The Inspector: what is selected, and how it is placed. For a selected item, a header
//! (name, kind, how many more are selected, labels, Properties & filters, favourite) and
//! a tab strip, both pinned while the rest scrolls, over three tabs of foldable sections
//! ([`Tab`]): Transform holds its box (X, Y, W, H, the size as a % of its source's and
//! rotation, with a W/H link), 3D, crop and blending (mode and opacity); Motion its
//! motion modifiers; Behaviour its scene switches (with a custom curve's points) and
//! hotkeys, and in a keyframe scene the keyframe's timing of the item (ADR-0129). Its
//! source's settings and filters are in the Properties dialog the header's button opens. With no item selected, the
//! selected scene's header over its object count, the scenes that use it as a source,
//! and its transition overrides. Every field sends its edit when it changes, so the
//! canvas and the Inspector show the same committed numbers. A drag on a placement or
//! crop field shows on output as it goes, through a gesture's `live.set` (ADR-0032),
//! and its release commits the gesture in one batch, one undo step (#1734). While the
//! Show panel's selection names something in the open show, its page
//! (`show::inspector`) comes first.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#inspector

use super::curve::CurveEditor;
use super::gesture::EditDrag;
use super::keyframe_timing::{self, KeyframeTimingFields};
use super::motion::MotionSection;
use super::number::{AxisRow, NumberField, Scrubbing};
use super::scene_properties::SceneDialog;
use super::show::inspector as show_inspector;
use super::source_properties::{self, PropertiesDialog};
use super::studio;
use crate::app::SessionContext;
use crate::canvas::live::{Live, Values};
use crate::canvas::model;
use crate::hotkeys;
use crate::icons::{Icon, named};
use crate::panels::labels::{LabelChips, LabelPopover, TagButton, TagPopover, Tagged, carried};
use crate::panels::sources::icon_of;
use crate::store::{Collection, Studio};
use jstream_control::protocol::{
    Bezier, BlendMode, Chord, Crop, Edit, Finite32, FitMode, GestureId, Glide, ItemEasing,
    ItemGeometry, ItemId, ItemInfo, ItemTransition, LabelInfo, MAX_DELAY_MS, PlacementForm,
    SceneId, SourceId, SourceKind, TransitionEffect, TransitionPresetId, TransitionsInfo,
};
use leptos::prelude::*;
use std::collections::HashMap;

/// One of the box's number fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Param {
    /// The left edge, in canvas pixels.
    X,
    /// The top edge.
    Y,
    /// The width.
    W,
    /// The height.
    H,
    /// The rotation, in degrees clockwise.
    Rotation,
}

/// The farthest a box's edge may be placed from the canvas origin, in pixels.
pub const MAX_POSITION: f32 = 10_000.0;
/// The largest width or height the fields accept, in pixels.
pub const MAX_SIZE: f32 = 10_000.0;
/// The smallest width or height the fields accept, in pixels.
pub const MIN_SIZE: f32 = 1.0;
/// The largest crop of one side the fields accept, in source pixels.
pub const MAX_CROP: f32 = 4_000.0;
/// The smallest size, in % of the source's, the W % and H % fields accept.
pub const MIN_PERCENT: f32 = 0.1;
/// The largest size, in % of the source's, the W % and H % fields accept.
pub const MAX_PERCENT: f32 = 10_000.0;

/// The box's width (`across`) or height as a % of its source's own size.
pub fn percent(geometry: &ItemGeometry, source: (u32, u32), across: bool) -> Option<f32> {
    let (side, own) = if across {
        (geometry.size.width.get(), source.0)
    } else {
        (geometry.size.height.get(), source.1)
    };
    (own > 0).then(|| side / own as f32 * 100.0)
}

/// The box with its width (`across`) or height set to `value` % of its source's size
/// (kept to 0.1–10000 %), as the W or H field would set it, `linked` or not.
pub fn with_percent(
    geometry: &ItemGeometry,
    source: (u32, u32),
    across: bool,
    value: f32,
    linked: bool,
) -> Option<ItemGeometry> {
    let value = value.clamp(MIN_PERCENT, MAX_PERCENT) / 100.0;
    if across {
        with_param(geometry, Param::W, value * source.0 as f32, linked)
    } else {
        with_param(geometry, Param::H, value * source.1 as f32, linked)
    }
}

/// The box's top-left corner, as the X and Y fields show it: the corner of the
/// unrotated box, as the canvas's size readout uses.
pub fn top_left(geometry: &ItemGeometry) -> (f32, f32) {
    (
        geometry.center.x.get() - geometry.size.width.get() / 2.0,
        geometry.center.y.get() - geometry.size.height.get() / 2.0,
    )
}

/// What a field shows for `geometry`.
pub fn param_value(geometry: &ItemGeometry, param: Param) -> f32 {
    let (x, y) = top_left(geometry);
    match param {
        Param::X => x,
        Param::Y => y,
        Param::W => geometry.size.width.get(),
        Param::H => geometry.size.height.get(),
        Param::Rotation => geometry.rotation_deg.get(),
    }
}

/// The field's value kept to its range.
pub fn clamp(param: Param, value: f32) -> f32 {
    match param {
        Param::X | Param::Y => value.clamp(-MAX_POSITION, MAX_POSITION),
        Param::W | Param::H => value.clamp(MIN_SIZE, MAX_SIZE),
        Param::Rotation => value.clamp(-360.0, 360.0),
    }
}

/// Rounds to two decimals, as the linked side is kept.
fn round2(value: f32) -> f32 {
    (value * 100.0).round() / 100.0
}

/// The box with one field set to `value` (kept to its range). The top-left corner stays
/// put when the size changes, and with `linked` a new width or height changes the
/// other side to keep the aspect ratio. `None` when the result isn't a valid box.
pub fn with_param(
    geometry: &ItemGeometry,
    param: Param,
    value: f32,
    linked: bool,
) -> Option<ItemGeometry> {
    let value = clamp(param, value);
    let (x, y) = top_left(geometry);
    let (w0, h0) = (geometry.size.width.get(), geometry.size.height.get());
    let rotation = geometry.rotation_deg.get();
    let (x, y, w, h, rotation) = match param {
        Param::X => (value, y, w0, h0, rotation),
        Param::Y => (x, value, w0, h0, rotation),
        Param::W if linked => (x, y, value, linked_side(value * h0 / w0), rotation),
        Param::H if linked => (x, y, linked_side(value * w0 / h0), value, rotation),
        Param::W => (x, y, value, h0, rotation),
        Param::H => (x, y, w0, value, rotation),
        Param::Rotation => (x, y, w0, h0, value),
    };
    crate::canvas::transform::with_box(geometry, x + w / 2.0, y + h / 2.0, w, h, rotation)
}

/// The other side of a linked resize, kept within the sizes a field may send.
fn linked_side(value: f32) -> f32 {
    round2(value).clamp(MIN_SIZE, MAX_SIZE)
}

/// One side of a crop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Cut from the left.
    Left,
    /// Cut from the right.
    Right,
    /// Cut from the top.
    Top,
    /// Cut from the bottom.
    Bottom,
}

/// How much `crop` cuts from `side`.
pub fn crop_side(crop: &Crop, side: Side) -> u32 {
    match side {
        Side::Left => crop.left,
        Side::Right => crop.right,
        Side::Top => crop.top,
        Side::Bottom => crop.bottom,
    }
}

/// The crop with `side` set to `value`, rounded and kept to 0..=4000.
pub fn with_side(crop: &Crop, side: Side, value: f32) -> Crop {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "kept to 0..=4000 and rounded first, so the cast is exact"
    )]
    let value = value.round().clamp(0.0, MAX_CROP) as u32;
    let mut crop = *crop;
    match side {
        Side::Left => crop.left = value,
        Side::Right => crop.right = value,
        Side::Top => crop.top = value,
        Side::Bottom => crop.bottom = value,
    }
    crop
}

/// One of the 3D section's fields (spec-panels.md I9).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Depth3 {
    /// Tilt about the horizontal axis, in degrees.
    Tilt,
    /// Turn about the vertical axis, in degrees.
    Turn,
    /// Offset towards the viewer, in pixels.
    Depth,
    /// The viewer's distance from the canvas, in pixels.
    Perspective,
}

/// The perspective the prototype draws 3D with when an item sets none, in pixels; the
/// first 3D change sets it, since without one the engine draws 3D orthographically, where
/// Depth has no effect (ADR-0050).
pub const DEFAULT_PERSPECTIVE: f32 = 1200.0;

impl Depth3 {
    /// The field's range.
    pub fn range(self) -> (f32, f32) {
        match self {
            Depth3::Tilt | Depth3::Turn => (-180.0, 180.0),
            Depth3::Depth => (-5000.0, 5000.0),
            Depth3::Perspective => (100.0, 20_000.0),
        }
    }
}

/// What a 3D field shows for `geometry`; Perspective shows [`DEFAULT_PERSPECTIVE`] while
/// the item has none.
pub fn depth_value(geometry: &ItemGeometry, field: Depth3) -> f32 {
    match field {
        Depth3::Tilt => geometry.tilt_deg.get(),
        Depth3::Turn => geometry.turn_deg.get(),
        Depth3::Depth => geometry.depth_px.get(),
        Depth3::Perspective => geometry
            .perspective_px
            .map_or(DEFAULT_PERSPECTIVE, Finite32::get),
    }
}

/// Whether the item is drawn in 3D: the folded section's "in use" hint.
pub fn in_3d(geometry: &ItemGeometry) -> bool {
    geometry.tilt_deg.get() != 0.0
        || geometry.turn_deg.get() != 0.0
        || geometry.depth_px.get() != 0.0
}

/// The box with one 3D field set to `value`, kept to its range. A change that puts the
/// item in 3D while it has no perspective gives it [`DEFAULT_PERSPECTIVE`].
pub fn with_depth(geometry: &ItemGeometry, field: Depth3, value: f32) -> Option<ItemGeometry> {
    let (min, max) = field.range();
    let value = Finite32::new(value.clamp(min, max))?;
    let mut next = *geometry;
    match field {
        Depth3::Tilt => next.tilt_deg = value,
        Depth3::Turn => next.turn_deg = value,
        Depth3::Depth => next.depth_px = value,
        Depth3::Perspective => next.perspective_px = Some(value),
    }
    if next.perspective_px.is_none() && in_3d(&next) {
        next.perspective_px = Finite32::new(DEFAULT_PERSPECTIVE);
    }
    Some(next)
}

/// Each fit mode with the name the Inspector shows, in its list's order.
pub const FIT_MODES: [(FitMode, &str); 3] = [
    (FitMode::Fit, "Fit inside"),
    (FitMode::Fill, "Fill (crop)"),
    (FitMode::Stretch, "Stretch"),
];

/// The name the Inspector shows for a fit mode.
pub fn fit_name(mode: FitMode) -> &'static str {
    FIT_MODES
        .iter()
        .find(|(m, _)| *m == mode)
        .map_or("Fit inside", |(_, n)| n)
}

/// A blend mode's name, as the Mode select lists it.
pub fn blend_name(mode: BlendMode) -> &'static str {
    match mode {
        BlendMode::Additive => "Additive",
        BlendMode::Multiply => "Multiply",
        BlendMode::Screen => "Screen",
        BlendMode::Overlay => "Overlay",
        BlendMode::Darken => "Darken",
        BlendMode::Lighten => "Lighten",
        BlendMode::Difference => "Difference",
        BlendMode::Exclusion => "Exclusion",
        _ => "Normal",
    }
}

/// A field's value as the box's `f32`. The fields keep values within ±100000, well
/// inside `f32`'s range.
pub(super) fn to_f32(value: f64) -> f32 {
    #[expect(
        clippy::cast_possible_truncation,
        reason = "field values are clamped to ±100000, well inside f32"
    )]
    let value = value as f32;
    value
}

/// The scenes that show `scene_id` as a source, by name, in display order: a keyframe
/// scene shows its parent's items, so it is left out.
pub fn used_in(collection: &Collection, scene_id: &SceneId) -> Vec<String> {
    let shows_it = |item: &ItemInfo| {
        matches!(
            collection.source(&item.source_id).map(|s| &s.kind),
            Some(SourceKind::Scene { scene_id: shown }) if shown == scene_id
        )
    };
    collection
        .scenes
        .iter()
        .filter(|scene| scene.variant_of.is_none())
        .filter(|scene| scene.items.iter().any(shows_it))
        .map(|scene| scene.name.clone())
        .collect()
}

/// Whether the item's source is placed in more than one scene, so the item is one of
/// several references to it and its name reads in italics. A keyframe scene shows its
/// parent's items and places none of its own, so it doesn't count.
pub fn is_shared(collection: &Collection, item: &ItemInfo) -> bool {
    collection
        .scenes
        .iter()
        .filter(|scene| scene.variant_of.is_none())
        .filter(|scene| scene.items.iter().any(|i| i.source_id == item.source_id))
        .count()
        > 1
}

/// The header's kind tag for an item's source: its kind's name once the descriptor is
/// read, else its kind's ID with a capital ("Color"); "Scene" for a nested scene.
pub fn kind_tag(studio: Studio, kind: &SourceKind) -> String {
    match kind {
        SourceKind::Builtin { kind } => studio
            .descriptors
            .with(|d| d.get(kind).map(|k| k.name.clone()))
            .unwrap_or_else(|| sentence_case(kind)),
        SourceKind::Scene { .. } => "Scene".into(),
        _ => "Unknown".into(),
    }
}

/// `id` with its first letter a capital, for a kind with no name yet.
fn sentence_case(id: &str) -> String {
    let mut chars = id.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// The Transition in and out options: "Default (<the default's name>)" for no override,
/// then every preset, as `(value, label)` with the preset's ID as the value.
pub fn transition_options(transitions: &TransitionsInfo) -> Vec<(String, String)> {
    let default = transitions
        .presets
        .iter()
        .find(|p| p.preset_id == transitions.default)
        .map_or_else(|| transitions.default.to_string(), |p| p.name.clone());
    std::iter::once((String::new(), format!("Default ({default})")))
        .chain(
            transitions
                .presets
                .iter()
                .map(|p| (p.preset_id.to_string(), p.name.clone())),
        )
        .collect()
}

/// The longest delay the Scene switches field offers, in milliseconds (the engine takes
/// up to [`MAX_DELAY_MS`]).
pub const SWITCH_DELAY_MAX: u32 = 3_000;

/// The item easings, as `(value, label)`, in the order the select lists them. The
/// custom curve starts from [`Bezier::BACK_OUT`] (ADR-0129); an item that has another
/// curve shows as it, and keeps its points until another easing is picked.
pub const ITEM_EASINGS: [(ItemEasing, &str, &str); 8] = [
    (ItemEasing::Inherit, "inherit", "Inherit"),
    (ItemEasing::EaseInOut, "ease_in_out", "Ease in-out"),
    (ItemEasing::EaseOut, "ease_out", "Ease out"),
    (ItemEasing::EaseIn, "ease_in", "Ease in"),
    (ItemEasing::Linear, "linear", "Linear"),
    (ItemEasing::Spring, "spring", "Spring"),
    (ItemEasing::Hold, "hold", "Hold, then jump"),
    (
        ItemEasing::CubicBezier(Bezier::BACK_OUT),
        "cubic_bezier",
        "Custom curve",
    ),
];

/// The option value of `easing` in [`ITEM_EASINGS`]: every curve is the custom one.
fn item_easing_value(easing: ItemEasing) -> &'static str {
    ITEM_EASINGS
        .iter()
        .find(|(v, ..)| {
            *v == easing
                || matches!(
                    (v, easing),
                    (ItemEasing::CubicBezier(_), ItemEasing::CubicBezier(_))
                )
        })
        .map_or("inherit", |(_, n, _)| n)
}

/// Whether an item may glide, as `(value, label)`.
pub const GLIDES: [(Glide, &str, &str); 2] = [
    (Glide::Auto, "auto", "Auto"),
    (Glide::Never, "never", "Never"),
];

/// The appear and disappear effects, as `(value, label)`.
pub const EFFECTS: [(TransitionEffect, &str, &str); 5] = [
    (TransitionEffect::Inherit, "inherit", "Inherit"),
    (TransitionEffect::Fade, "fade", "Fade"),
    (TransitionEffect::Scale, "scale", "Scale"),
    (TransitionEffect::Slide, "slide", "Slide"),
    (TransitionEffect::None, "none", "None"),
];

/// The `(value, label)` pairs of one of the lists above.
pub fn option_pairs<T>(
    list: &[(T, &'static str, &'static str)],
) -> Vec<(&'static str, &'static str)> {
    list.iter()
        .map(|(_, value, name)| (*value, *name))
        .collect()
}

/// One field of an item's scene-switch settings, with the value its select gives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchField {
    /// The easing.
    Easing,
    /// Whether it glides to other scenes.
    Glide,
    /// How it appears.
    Appear,
    /// How it disappears.
    Disappear,
}

/// The option value a field shows for `transition`.
pub fn switch_value(transition: &ItemTransition, field: SwitchField) -> &'static str {
    let find = |list: &[(TransitionEffect, &'static str, &str)], e: TransitionEffect| {
        list.iter()
            .find(|(v, ..)| *v == e)
            .map_or("inherit", |(_, n, _)| *n)
    };
    match field {
        SwitchField::Easing => item_easing_value(transition.easing),
        SwitchField::Glide => GLIDES
            .iter()
            .find(|(v, ..)| *v == transition.glide)
            .map_or("auto", |(_, n, _)| n),
        SwitchField::Appear => find(&EFFECTS, transition.appear),
        SwitchField::Disappear => find(&EFFECTS, transition.disappear),
    }
}

/// `transition` with `field` set to the option `value`, or `None` for a value the field
/// has no option for.
pub fn with_switch(
    transition: &ItemTransition,
    field: SwitchField,
    value: &str,
) -> Option<ItemTransition> {
    let mut next = *transition;
    let effect = || {
        EFFECTS
            .iter()
            .find(|(_, n, _)| *n == value)
            .map(|(v, ..)| *v)
    };
    match field {
        SwitchField::Easing => {
            if item_easing_value(next.easing) != value {
                next.easing = ITEM_EASINGS.iter().find(|(_, n, _)| *n == value)?.0;
            }
        }
        SwitchField::Glide => next.glide = GLIDES.iter().find(|(_, n, _)| *n == value)?.0,
        SwitchField::Appear => next.appear = effect()?,
        SwitchField::Disappear => next.disappear = effect()?,
    }
    Some(next)
}

/// `transition` with a delay of `ms`, rounded and kept between 0 and the field's
/// maximum.
pub fn with_delay(transition: &ItemTransition, ms: f64) -> ItemTransition {
    let mut next = *transition;
    next.delay_ms = ms
        .round()
        .clamp(0.0, f64::from(SWITCH_DELAY_MAX.min(MAX_DELAY_MS))) as u32;
    next
}

/// What the Inspector shows: only which thing, so an edit to it doesn't rebuild the
/// panel (and take the focus from the field being typed in).
#[derive(Clone, Debug, PartialEq)]
enum Shown {
    /// Nothing: no collection, or no scene in it.
    Nothing,
    /// The primary selected item, and the scene it is in.
    Item(SceneId, ItemId),
    /// The selected scene, with no item selected.
    Scene(SceneId),
}

fn shown(collection: Option<&Collection>, selection: &crate::store::Selection) -> Shown {
    let Some(collection) = collection else {
        return Shown::Nothing;
    };
    if let Some((scene, item)) = selection
        .item
        .as_ref()
        .and_then(|id| collection.item_in(selection.scene.as_ref(), id))
    {
        return Shown::Item(scene.scene_id.clone(), item.item_id.clone());
    }
    selection
        .scene
        .as_ref()
        .filter(|id| collection.scene(id).is_some())
        .map_or(Shown::Nothing, |id| Shown::Scene(id.clone()))
}

/// The Inspector panel.
#[component]
pub fn Inspector() -> impl IntoView {
    let studio = expect_context::<Studio>();
    let selection_shown = Memo::new(move |_| {
        let selection = studio.selection.get();
        studio.collection.with(|c| shown(c.as_ref(), &selection))
    });
    // Whether a new width or height keeps the aspect ratio. On by default, as in the
    // prototype, and kept while the Inspector is shown.
    let linked = RwSignal::new(true);
    // The tab shown: the one last picked, here or in an earlier session.
    let tab = RwSignal::new(Tab::restore());
    // An Automation row's Edit on a motion modifier asks for the Motion tab.
    if let Some(motion) = use_context::<super::automation::ShowMotion>() {
        Effect::new(move |seen: Option<()>| {
            motion.0.track();
            if seen.is_some() {
                tab.set(Tab::Motion);
            }
        });
    }

    // The Show panel's selection, when it names something in the open show: its page
    // comes first. Selecting a scene or an item elsewhere clears it.
    let show_panel = use_context::<crate::panels::show::ShowPanel>();
    let show_pick = Memo::new(move |_| {
        let panel = show_panel?;
        let id = panel.selected.get()?;
        let open = panel.show()?.id;
        studio.collection.with(|c| {
            let show = c
                .as_ref()?
                .shows
                .iter()
                .find(|s| s.show_id.as_str() == open)?;
            show_inspector::kind_of(show, &id).map(|kind| (open.clone(), id, kind))
        })
    });
    if let Some(panel) = show_panel {
        Effect::new(move |seen: Option<()>| {
            studio.selection.track();
            if seen.is_some() {
                panel.selected.set(None);
            }
        });
    }

    view! {
        <h2>
            "Inspector"
            {move || show_pick.get().map(|(_, _, kind)| view! { <span class="h2-sub">{kind.title()}</span> })}
        </h2>
        {move || match show_pick.get() {
            Some((show, id, kind)) => {
                view! { <show_inspector::ShowPage show_id=show id=id kind=kind /> }.into_any()
            }
            None => view! { {move || match selection_shown.get() {
            Shown::Nothing => view! { <p class="placeholder">"Nothing to inspect."</p> }.into_any(),
            Shown::Item(scene, item) => view! {
                <div class="inspector">
                    <div class="inspector-top">
                        <ItemHeader item=item.clone() />
                        {view! { <ItemSourceProblem item=item.clone() /> }.into_any()}
                        <TabStrip tab=tab scene=scene.clone() item=item.clone() />
                    </div>
                    <super::automation::DrivenBy scene=scene.clone() item=item.clone() />
                    <ObjectSection scene=scene.clone() item=item.clone() tab=tab />
                    <Placement scene=scene.clone() item=item.clone() linked=linked tab=tab />
                    <div class="tab-panel" role="tabpanel" aria-label="Motion"
                        hidden=move || tab.get() != Tab::Motion>
                        <MotionSection scene=scene item=item />
                    </div>
                </div>
            }
            .into_any(),
            Shown::Scene(scene) => view! {
                <div class="inspector">
                    <SceneSections scene=scene.clone() />
                    <super::automation::DrivenBy scene=scene />
                </div>
            }
            .into_any(),
        }} }.into_any(),
        }}
    }
}

/// The browser storage key of the Inspector's last tab.
const TAB_KEY: &str = "jstream.inspector.tab";

/// The tabs of a selected item's Inspector (#1219), each a few folds, so the panel shows
/// one short list at a time instead of one long scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab {
    /// Position and size, 3D, Crop and Blending.
    Transform,
    /// The motion modifiers.
    Motion,
    /// Scene switches and hotkeys.
    Behaviour,
}

impl Tab {
    /// Every tab, in the strip's order.
    pub const ALL: [Tab; 3] = [Tab::Transform, Tab::Motion, Tab::Behaviour];

    /// The tab's name in the strip.
    pub fn label(self) -> &'static str {
        match self {
            Tab::Transform => "Transform",
            Tab::Motion => "Motion",
            Tab::Behaviour => "Behaviour",
        }
    }

    /// The tab as stored.
    pub fn key(self) -> &'static str {
        match self {
            Tab::Transform => "transform",
            Tab::Motion => "motion",
            Tab::Behaviour => "behaviour",
        }
    }

    /// A stored tab read back; anything else is Transform.
    pub fn from_key(key: &str) -> Tab {
        Tab::ALL
            .into_iter()
            .find(|t| t.key() == key)
            .unwrap_or(Tab::Transform)
    }

    /// The tab `by` places along the strip, wrapping at either end.
    pub fn step(self, by: isize) -> Tab {
        let at = Tab::ALL.iter().position(|t| *t == self).unwrap_or(0);
        let n = Tab::ALL.len().cast_signed();
        Tab::ALL[(at.cast_signed() + by).rem_euclid(n).cast_unsigned()]
    }

    /// The tab the browser kept, or Transform.
    fn restore() -> Tab {
        window()
            .local_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(TAB_KEY).ok().flatten())
            .map_or(Tab::Transform, |key| Tab::from_key(&key))
    }

    /// Keeps this tab for the next Inspector and the next session.
    fn keep(self) {
        if let Ok(Some(storage)) = window().local_storage() {
            let _ = storage.set_item(TAB_KEY, self.key());
        }
    }
}

/// The badge after a tab's name: how many motion modifiers the item has, if any.
pub fn tab_badge(tab: Tab, modifiers: usize) -> Option<String> {
    (tab == Tab::Motion && modifiers > 0).then(|| modifiers.to_string())
}

/// The Inspector's tab strip. Left and Right (and Home and End) move between the tabs.
#[component]
fn TabStrip(tab: RwSignal<Tab>, scene: SceneId, item: ItemId) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let modifiers = Memo::new(move |_| {
        studio.collection.with(|c| {
            c.as_ref()
                .and_then(|c| c.item_in(Some(&scene), &item))
                .map_or(0, |(_, i)| i.motion.len())
        })
    });
    let pick = move |next: Tab| {
        tab.set(next);
        next.keep();
    };
    let on_key = move |event: leptos::ev::KeyboardEvent| {
        use leptos::wasm_bindgen::JsCast;
        use leptos::web_sys;
        let now = tab.get_untracked();
        let next = match event.key().as_str() {
            "ArrowRight" => now.step(1),
            "ArrowLeft" => now.step(-1),
            "Home" => Tab::Transform,
            "End" => Tab::Behaviour,
            _ => return,
        };
        event.prevent_default();
        pick(next);
        // The focus follows the picked tab.
        if let Some(button) = event
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|strip| {
                strip
                    .query_selector(&format!("[data-tab=\"{}\"]", next.key()))
                    .ok()
                    .flatten()
            })
            .and_then(|b| b.dyn_into::<web_sys::HtmlElement>().ok())
        {
            let _ = button.focus();
        }
    };
    let tabs = Tab::ALL
        .into_iter()
        .map(|t| {
            let on = move || tab.get() == t;
            view! {
                <button
                    type="button"
                    role="tab"
                    data-tab=t.key()
                    aria-selected=move || on().to_string()
                    tabindex=move || if on() { "0" } else { "-1" }
                    on:click=move |_| pick(t)
                >
                    {t.label()}
                    {move || tab_badge(t, modifiers.get()).map(|n| view! {
                        <span class="tab-badge">{n}</span>
                    })}
                </button>
            }
        })
        .collect_view();
    view! {
        <div class="segmented full inspector-tabs" role="tablist" aria-label="Inspector" on:keydown=on_key>
            {tabs}
        </div>
    }
}

/// The browser storage key of the remembered folds.
const FOLDS_KEY: &str = "jstream.folds";

/// Which sections are folded, by title, remembered across panels and reloads (G11): a
/// section folded in one Inspector stays folded in the next. Provided as context by the
/// shell; kept in the browser's storage, so it lasts as long as the page when storage is
/// off.
#[derive(Clone, Copy)]
pub struct Folds(RwSignal<HashMap<String, bool>>);

impl Folds {
    /// The folds the browser kept, or none.
    pub fn restore() -> Folds {
        let kept = window()
            .local_storage()
            .ok()
            .flatten()
            .and_then(|storage| storage.get_item(FOLDS_KEY).ok().flatten())
            .map(|text| parse_folds(&text))
            .unwrap_or_default();
        Folds(RwSignal::new(kept))
    }

    /// Whether the section `title` is folded: as it was last left, else `default`.
    fn folded(&self, title: &str, default: bool) -> bool {
        self.0.with(|f| f.get(title).copied().unwrap_or(default))
    }

    /// Remembers the section `title` as folded or not.
    fn set(&self, title: &str, folded: bool) {
        self.0.update(|f| {
            f.insert(title.to_owned(), folded);
        });
        if let Ok(Some(storage)) = window().local_storage() {
            let _ = storage.set_item(FOLDS_KEY, &self.0.with_untracked(folds_json));
        }
    }
}

/// The remembered folds as stored: an object of titles to whether they are folded.
pub fn folds_json(folds: &HashMap<String, bool>) -> String {
    serde_json::to_string(folds).unwrap_or_default()
}

/// Stored folds read back; anything else reads as none.
pub fn parse_folds(text: &str) -> HashMap<String, bool> {
    serde_json::from_str(text).unwrap_or_default()
}

/// A foldable section: an uppercase title, a hint shown while folded, and its body. `open` is how it starts the
/// first time; after that it is as it was last left ([`Folds`]).
#[component]
pub(crate) fn Fold(
    title: &'static str,
    open: bool,
    #[prop(optional, into)] hint: Signal<String>,
    children: Children,
) -> impl IntoView {
    let kept = use_context::<Folds>();
    let local = RwSignal::new(!open);
    let folded = move || kept.map_or_else(|| local.get(), |k| k.folded(title, !open));
    let toggle = move |_| {
        let next = !folded();
        match kept {
            Some(k) => k.set(title, next),
            None => local.set(next),
        }
    };
    let hint_text = move || {
        let hint = hint.get();
        (folded() && !hint.is_empty()).then(|| view! { <span class="fold-hint">{hint}</span> })
    };
    view! {
        <section class="fold" class:folded=folded>
            <div class="fold-head">
                <button
                    class="fold-toggle"
                    aria-expanded=move || (!folded()).to_string()
                    on:click=toggle
                >
                    <span class="caret" aria-hidden="true">{move || if folded() { "▸" } else { "▾" }}</span>
                    {title}
                    {hint_text}
                </button>
            </div>
            <div class="fold-body" hidden=folded>{children()}</div>
        </section>
    }
}

/// A star that marks a favourite.
fn star(on: bool) -> impl IntoView {
    view! {
        <svg viewBox="0 0 16 16" width="15" height="15" aria-hidden="true">
            <path
                d="M8 1.5l1.9 4.1 4.5.5-3.4 3 1 4.4L8 11.3 4 13.5l1-4.4-3.4-3 4.5-.5z"
                fill=if on { "#f5b83d" } else { "none" }
                stroke=if on { "#f5b83d" } else { "currentColor" }
                stroke-width="1.3"
                stroke-linejoin="round"
            />
        </svg>
    }
}

/// The favourite button of a header.
fn favourite_button(
    on: impl Fn() -> bool + Copy + Send + Sync + 'static,
    toggle: impl Fn() + Send + Sync + 'static,
) -> impl IntoView {
    let label = move || {
        if on() {
            "Remove from favourites"
        } else {
            "Add to favourites"
        }
    };
    view! {
        <button class="icon-button favourite" class:on=on title=label aria-label=label
            aria-pressed=move || on().to_string() on:click=move |_| toggle()>
            {move || star(on())}
        </button>
    }
}

/// What an item's header shows.
#[derive(Clone, Debug, Default, PartialEq)]
struct Head {
    name: String,
    kind: Option<SourceKind>,
    shared: bool,
    favourite: bool,
    source_id: Option<SourceId>,
    labels: Vec<LabelInfo>,
}

/// The selected item's header (I1): its type icon, its name (in italics when its source
/// is placed in other scenes too), its kind, "+N" for the others selected, its labels'
/// chips, the tag button whose popover opens under the header, and the favourite star.
/// Why the selected item's source shows nothing, or what of its file it leaves out, as
/// the engine reports it (protocol 0.202): the file, what is wrong and what to do.
#[component]
fn ItemSourceProblem(item: ItemId) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let source_id = Memo::new(move |_| {
        studio
            .collection
            .with(|c| Some(c.as_ref()?.item(&item)?.1.source_id.clone()))
    });
    move || {
        source_id
            .get()
            .map(|id| view! { <SourceProblemNote source_id=id /> })
    }
}

/// A source's problem, as a note: a failure in the error colour, a partial load as a
/// warning. Nothing while it has none.
#[component]
pub fn SourceProblemNote(
    /// The source whose problem it shows.
    source_id: SourceId,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    move || {
        studio
            .problems
            .with(|p| p.get(&source_id).cloned())
            .map(|problem| match problem {
                crate::store::SourceProblem::Failed(text) => view! {
                    <p class="callout warn source-problem" role="alert">
                        <Icon name="info" size=14 />
                        <span><strong>"This source failed to load. "</strong>{text}</span>
                    </p>
                }
                .into_any(),
                crate::store::SourceProblem::Partial(text) => view! {
                    <p class="callout source-problem" role="status">
                        <Icon name="info" size=14 />
                        <span>{text}</span>
                    </p>
                }
                .into_any(),
            })
    }
}

#[component]
fn ItemHeader(item: ItemId) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let head = {
        let item = item.clone();
        Memo::new(move |_| {
            studio
                .collection
                .with(|c| {
                    let c = c.as_ref()?;
                    let (_, info) = c.item(&item)?;
                    let source = c.source(&info.source_id);
                    Some(Head {
                        name: c.source_name(&info.source_id),
                        kind: source.map(|s| s.kind.clone()),
                        shared: is_shared(c, info),
                        favourite: source.is_some_and(|s| s.meta.favourite),
                        source_id: Some(info.source_id.clone()),
                        labels: source
                            .map(|s| carried(c, &s.meta.labels))
                            .unwrap_or_default(),
                    })
                })
                .unwrap_or_default()
        })
    };
    let more = move || {
        studio
            .selection
            .with(|s| s.items().count().saturating_sub(1))
    };
    let tag = move || {
        head.with(|h| h.kind.as_ref().map(|k| kind_tag(studio, k)))
            .unwrap_or_default()
    };
    let toggle = move || {
        let Some(s) = session.get() else { return };
        let edit = studio.collection.with_untracked(|c| {
            let c = c.as_ref()?;
            let (_, info) = c.item(&item)?;
            let source = c.source(&info.source_id)?;
            let mut meta = source.meta.clone();
            meta.favourite = !meta.favourite;
            Some(Edit::SourceSetMeta {
                source_id: source.source_id.clone(),
                meta,
            })
        });
        if let Some(edit) = edit {
            studio.apply(&s, vec![edit]);
        }
    };
    let icon = move || head.with(|h| icon_of(h.kind.as_ref()));
    // The Properties dialog of the item's source: a nested scene's is the scene's
    // (DL-03). A source with no dialog has no button.
    let props = use_context::<PropertiesDialog>();
    let scenes = use_context::<SceneDialog>();
    let opens = move || {
        head.with(|h| match &h.kind {
            Some(SourceKind::Scene { .. }) => scenes.is_some(),
            Some(kind) => props.is_some() && source_properties::shows(kind),
            None => false,
        })
    };
    let open = move |_| {
        head.with_untracked(|h| match (&h.kind, &h.source_id) {
            (Some(SourceKind::Scene { scene_id }), _) => {
                if let Some(scenes) = scenes {
                    scenes.open(scene_id.clone());
                }
            }
            (Some(_), Some(source_id)) => {
                if let Some(props) = props {
                    props.open(source_id.clone());
                }
            }
            _ => {}
        });
    };
    let labels = Signal::derive(move || head.with(|h| h.labels.clone()));
    // Only a new source or name rebuilds the tag button, so putting a label on keeps
    // its popover open.
    let picked =
        Memo::new(move |_| head.with(|h| h.source_id.clone().map(|id| (id, h.name.clone()))));
    let popover = TagPopover::new();
    let picker = move || {
        picked
            .get()
            .map(|(_, name)| view! { <TagButton popover=popover name=name always=true /> })
    };
    let pop = move || {
        picked.get().map(|(source_id, _)| {
            view! { <LabelPopover popover=popover target=Tagged::Source(source_id) /> }
        })
    };
    view! {
        <div class="inspector-head">
            {move || view! { <span class="head-icon"><Icon name=icon() size=15 /></span> }}
            <span class="source-title" class:reference=move || head.with(|h| h.shared)
                title=move || head.with(|h| h.name.clone())>
                {move || head.with(|h| h.name.clone())}
            </span>
            <span class="kind-tag">{tag}</span>
            {move || (more() > 0).then(|| view! { <span class="more-tag">"+" {more()}</span> })}
            <LabelChips labels=labels />
            {picker}
            <Show when=opens>
                <button type="button" class="icon-button" title="Properties & filters…"
                    aria-label="Properties & filters…" on:click=open>
                    <Icon name="sliders" size=15 />
                </button>
            </Show>
            {favourite_button(move || head.with(|h| h.favourite), toggle)}
        </div>
        {pop}
    }
}

/// The object of a model item picked in the Sources panel (ADR-0268), on the Transform
/// tab above the item's own fields: its name, its position (an offset in the model's
/// pixels) and its tilt, turn and roll about its centre, each a field that follows a drag
/// live and commits one `source.set_settings` of the model's `object_poses`, Reset,
/// which puts it back where the file has it, and Whole model, which goes back to the
/// item.
#[component]
fn ObjectSection(scene: SceneId, item: ItemId, tab: RwSignal<Tab>) -> impl IntoView {
    use crate::object_poses::{Field, Pose, edit, pose_of};
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let drag = FieldDrag::new(scene, studio, session);
    let picked = {
        let item = item.clone();
        Memo::new(move |_| {
            studio
                .picked_object()
                .filter(|(picked, _)| *picked == item)
                .map(|(_, name)| name)
        })
    };
    // The model's source and its settings, as the collection has them now.
    let source = Memo::new(move |_| {
        studio.collection.with(|c| {
            let c = c.as_ref()?;
            let (_, placed) = c.item(&item)?;
            let source = c.source(&placed.source_id)?;
            Some((source.source_id.clone(), source.settings.clone()))
        })
    });
    let pose = Memo::new(move |_| {
        let name = picked.get()?;
        source.with(|s| s.as_ref().map(|(_, settings)| pose_of(settings, &name)))
    });
    let edit_for = move |pose: Pose| {
        let name = picked.get_untracked()?;
        let (source_id, settings) = source.get_untracked()?;
        Some(edit(source_id, &settings, &name, pose))
    };
    let field = move |which: Field, label: &'static str| {
        let value = Signal::derive(move || pose.get().map(|p| f64::from(p.get(which))));
        let next = move |v: f64, live: bool| {
            let now = pose.get_untracked()?;
            let moved = now.with(which, to_f32(v));
            (live || moved != now).then_some(moved)
        };
        let commit = move |v: f64| {
            next(v, false)
                .and_then(edit_for)
                .map(|edit| drag.send(edit))
                .is_some()
        };
        let live =
            move |scrubbing| drag.follow(scrubbing, move |v| next(v, true).and_then(edit_for));
        let (unit, step, decimals, limit) = match which {
            Field::Offset(_) => ("px", 1.0, 1, jstream_protocol::MAX_OBJECT_OFFSET),
            Field::Rotation(_) => ("°", 0.5, 1, 360.0),
        };
        view! {
            <NumberField label inline=true unit value step decimals min=-limit max=limit
                send=commit live=live />
        }
    };
    let reset = move |_| {
        if let Some(edit) = edit_for(Pose::default())
            && let Some(s) = session.get()
        {
            studio.apply(&s, vec![edit]);
        }
    };
    let whole = move |_| studio.selected_object.set(None);
    view! {
        <Show when=move || picked.with(Option::is_some) && tab.get() == Tab::Transform>
            <Fold title="Object" open=true>
                <div class="note-field">
                    <span>"Name"</span>
                    <span>{move || picked.get().unwrap_or_default()}</span>
                </div>
                <AxisRow label="Position">
                    {field(Field::Offset(0), "X")}
                    {field(Field::Offset(1), "Y")}
                    {field(Field::Offset(2), "Z")}
                </AxisRow>
                <AxisRow label="Rotation">
                    {field(Field::Rotation(0), "Tilt")}
                    {field(Field::Rotation(1), "Turn")}
                    {field(Field::Rotation(2), "Roll")}
                </AxisRow>
                <div class="show-actions">
                    <button
                        type="button"
                        class="sm"
                        title="Put the object back where the model's file has it"
                        disabled=move || pose.get().is_none_or(|p| p.is_rest())
                        on:click=reset
                    >
                        "Reset"
                    </button>
                    <button
                        type="button"
                        class="sm"
                        title="Select the whole model again"
                        on:click=whole
                    >
                        "Whole model"
                    </button>
                </div>
            </Fold>
        </Show>
    }
}

/// The item's Transform tab (its box, 3D, crop and blending) and Behaviour tab (its
/// scene switches and hotkeys). Both stay mounted while another tab shows, so a field
/// keeps what is typed in it.
/// The live values an Inspector edit shows while its field is dragged: an item's
/// geometry or crop, which the engine takes as live values (ADR-0032). `None` for any
/// other edit, which is sent once, on release.
pub fn live_values(edit: &Edit) -> Option<Values> {
    match edit {
        Edit::ItemSetGeometry {
            item_id, geometry, ..
        } => Some((vec![(item_id.clone(), *geometry)], Vec::new())),
        Edit::ItemSetCrop { item_id, crop, .. } => {
            Some((Vec::new(), vec![(item_id.clone(), *crop)]))
        }
        _ => None,
    }
}

/// The gesture of a drag on one of the Placement fields (#1734): opened by the drag's
/// first value, which goes out with `live.set` as every later one does, and ended by
/// the release's batch (`ends_gesture`), so the whole drag is one undo step, or
/// cancelled when the release changes nothing.
#[derive(Clone, Copy)]
struct FieldDrag {
    live: StoredValue<Option<Live>, LocalStorage>,
    scene: StoredValue<SceneId>,
    studio: Studio,
    session: SessionContext,
}

impl FieldDrag {
    fn new(scene: SceneId, studio: Studio, session: SessionContext) -> FieldDrag {
        let live = StoredValue::new_local(None::<Live>);
        // A drag still open when the fields go (the selection changed) leaves no
        // live values behind.
        on_cleanup(move || {
            if let Some(Some(live)) = live.try_update_value(Option::take) {
                live.cancel();
            }
        });
        FieldDrag {
            live,
            scene: StoredValue::new(scene),
            studio,
            session,
        }
    }

    /// Shows `edit`'s value on output, opening the gesture with the first: a box's
    /// geometry or crop, or a source's live setting (a model's object pose, ADR-0268).
    fn show(self, edit: &Edit) {
        let values = live_values(edit);
        if values.is_none() && !matches!(edit, Edit::SourceSetSettings { .. }) {
            return;
        }
        if self.live.with_value(Option::is_none) {
            let Some(open) = self.session.get() else {
                return;
            };
            let studio = self.studio;
            let id = GestureId::new(studio.fresh_id(&open, "field"));
            let live = Live::new(id, self.scene.get_value(), self.session, move |error| {
                studio.problem.set(Some(error.to_string()));
            });
            self.live.set_value(Some(live));
        }
        self.live.with_value(|live| match (live, values) {
            (Some(live), Some((placed, crops))) => live.show(placed, crops),
            (Some(live), None) => live.show_edits(vec![edit.clone()]),
            (None, _) => {}
        });
    }

    /// Sends `edit`: with the open gesture's end once its live values are out, or alone.
    fn send(self, edit: Edit) {
        let Some(live) = self.live.try_update_value(Option::take).flatten() else {
            if let Some(s) = self.session.get() {
                self.studio.apply(&s, vec![edit]);
            }
            return;
        };
        let (studio, session) = (self.studio, self.session);
        let Some((placed, crops)) = live_values(&edit) else {
            if !matches!(edit, Edit::SourceSetSettings { .. }) {
                live.cancel();
                if let Some(s) = self.session.get() {
                    self.studio.apply(&s, vec![edit]);
                }
                return;
            }
            // A setting followed live: its batch ends the gesture, so the drag is one
            // undo step.
            live.commit(move |_, gesture| {
                let Some(open) = session.get() else { return };
                leptos::task::spawn_local(async move {
                    let result =
                        model::commit_edits(&*open.control, vec![edit], gesture.clone()).await;
                    if let Err(error) = result {
                        studio.problem.set(Some(error.to_string()));
                        if let Some(gesture) = gesture {
                            let _cancelled = model::live_cancel(&*open.control, gesture).await;
                        }
                    }
                });
            });
            return;
        };
        live.commit(move |scene_id, gesture| {
            let Some(open) = session.get() else { return };
            leptos::task::spawn_local(async move {
                let result =
                    model::commit(&*open.control, scene_id, placed, crops, gesture.clone()).await;
                if let Err(error) = result {
                    studio.problem.set(Some(error.to_string()));
                    if let Some(gesture) = gesture {
                        // The engine still holds the gesture: drop its live values.
                        let _cancelled = model::live_cancel(&*open.control, gesture).await;
                    }
                }
            });
        });
    }

    /// Follows a field's drag: each value through `edit_for` to output, and an end the
    /// release didn't send (an unchanged value, a lost pointer) cancels the gesture.
    /// `edit_for` gives the stored value too, so a drag back to where it started shows
    /// it rather than keeping the last other frame (#1740's review, N2).
    fn follow(self, scrubbing: Scrubbing, edit_for: impl Fn(f64) -> Option<Edit>) {
        match scrubbing {
            Scrubbing::Moved(v) => {
                if let Some(edit) = edit_for(v) {
                    self.show(&edit);
                }
            }
            Scrubbing::Ended | Scrubbing::Cancelled(_) => {
                if let Some(Some(live)) = self.live.try_update_value(Option::take) {
                    live.cancel();
                }
            }
        }
    }
}

#[component]
fn Placement(
    scene: SceneId,
    item: ItemId,
    linked: RwSignal<bool>,
    tab: RwSignal<Tab>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    // The item as the collection has it now, as the scene shows it: in a keyframe
    // scene, with its overrides.
    let current = {
        let item = item.clone();
        let scene = scene.clone();
        Memo::new(move |_| {
            studio.collection.with(|c| {
                c.as_ref()
                    .and_then(|c| c.item_in(Some(&scene), &item))
                    .map(|(_, i)| i.clone())
            })
        })
    };
    // The keyframe scene's parent, when the scene is one: there only placement,
    // visibility and opacity can change (ADR-0049).
    let keyframe_of = {
        let scene = scene.clone();
        Memo::new(move |_| {
            studio
                .collection
                .with(|c| c.as_ref()?.parent_of(&scene).map(|p| p.name.clone()))
        })
    };
    let geometry = Memo::new(move |_| {
        current.with(|i| {
            i.as_ref()
                .filter(|i| i.placement == PlacementForm::Geometry)
                .and_then(|i| i.geometry)
        })
    });
    // The source's own size, while the engine knows it.
    let source_size = Memo::new(move |_| {
        let source_id = current.with(|i| i.as_ref().map(|i| i.source_id.clone()))?;
        studio.collection.with(|c| {
            studio
                .sizes
                .with(|sizes| c.as_ref()?.source_size(sizes, &source_id))
        })
    });
    let send = move |edit: Edit| {
        if let Some(s) = session.get() {
            studio.apply(&s, vec![edit]);
        }
    };
    let drag = FieldDrag::new(scene.clone(), studio, session);
    // The fields a control can be mapped onto, and their menu.
    let mapper = crate::panels::item_map::ItemMapper::new(scene.clone(), item.clone());
    let ids = StoredValue::new((item, scene));

    // W % or H %: the size as a % of the source's own, blank while that isn't known.
    let percent_field = move |across: bool| {
        let value = Signal::derive(move || {
            let size = source_size.get()?;
            percent(&geometry.get()?, size, across).map(f64::from)
        });
        let edit_for = move |v: f64, live: bool| {
            let (Some(g), Some(size)) = (geometry.get_untracked(), source_size.get_untracked())
            else {
                return None;
            };
            let placed = with_percent(&g, size, across, to_f32(v), linked.get_untracked())
                .filter(|p| live || *p != g)?;
            let (item_id, scene) = ids.get_value();
            Some(Edit::ItemSetGeometry {
                item_id,
                scene_id: Some(scene),
                geometry: placed,
            })
        };
        let commit = move |v: f64| edit_for(v, false).map(|edit| drag.send(edit)).is_some();
        let live = move |scrubbing| drag.follow(scrubbing, move |v| edit_for(v, true));
        let (label, caption) = if across { ("W %", "W") } else { ("H %", "H") };
        view! {
            <NumberField label caption inline=true unit="%" value step=1.0 decimals=1 min=f64::from(MIN_PERCENT)
                max=f64::from(MAX_PERCENT) send=commit live=live />
        }
    };

    let field = move |param: Param| {
        let value =
            Signal::derive(move || geometry.get().map(|g| f64::from(param_value(&g, param))));
        let edit_for = move |v: f64, live: bool| {
            let g = geometry.get_untracked()?;
            let placed = with_param(&g, param, to_f32(v), linked.get_untracked())
                .filter(|p| live || *p != g)?;
            let (item_id, scene) = ids.get_value();
            Some(Edit::ItemSetGeometry {
                item_id,
                scene_id: Some(scene),
                geometry: placed,
            })
        };
        let commit = move |v: f64| edit_for(v, false).map(|edit| drag.send(edit)).is_some();
        let live = move |scrubbing| drag.follow(scrubbing, move |v| edit_for(v, true));
        let (label, step, decimals, fixed, unit) = match param {
            Param::X => ("X", 1.0, 2, false, "px"),
            Param::Y => ("Y", 1.0, 2, false, "px"),
            Param::W => ("W", 1.0, 2, false, "px"),
            Param::H => ("H", 1.0, 2, false, "px"),
            Param::Rotation => ("Rotation", 0.5, 1, true, "°"),
        };
        let (min, max) = match param {
            Param::X | Param::Y => (-MAX_POSITION, MAX_POSITION),
            Param::W | Param::H => (MIN_SIZE, MAX_SIZE),
            Param::Rotation => (-360.0, 360.0),
        };
        // Rotation is a row of its own, its label in the row's label column; the rest
        // are an axis row's fields, each captioned inside its box.
        let inline = param != Param::Rotation;
        let map = mapper.mark(match param {
            Param::X => jstream_protocol::MotionProperty::X,
            Param::Y => jstream_protocol::MotionProperty::Y,
            Param::W => jstream_protocol::MotionProperty::Width,
            Param::H => jstream_protocol::MotionProperty::Height,
            Param::Rotation => jstream_protocol::MotionProperty::Rotation,
        });
        view! {
            <NumberField label unit value step decimals fixed inline=inline min=f64::from(min)
                max=f64::from(max) map send=commit live=live />
        }
    };

    let link_button = view! {
        <button
            type="button"
            class="link-toggle"
            class:on=move || linked.get()
            aria-label="Link width and height"
            aria-pressed=move || linked.get().to_string()
            title=move || if linked.get() {
                "Width and height are linked (keeps the aspect ratio). Click to unlink."
            } else {
                "Width and height are independent. Click to link them."
            }
            on:click=move |_| linked.update(|l| *l = !*l)
        >
            <svg viewBox="0 0 16 16" width="13" height="13" aria-hidden="true" fill="none"
                stroke="currentColor" stroke-width="1.5" stroke-linecap="round">
                <path d="M7 4.5l1-1a2.5 2.5 0 013.5 3.5l-1 1M9 11.5l-1 1A2.5 2.5 0 014.5 9l1-1" />
                // The chain's middle link: gone when the sides are independent.
                <path d="M6.5 9.5l3-3" visibility=move || if linked.get() { "visible" } else { "hidden" } />
            </svg>
        </button>
    }
    .into_any();

    let depth_field = move |which: Depth3| {
        let value =
            Signal::derive(move || geometry.get().map(|g| f64::from(depth_value(&g, which))));
        let edit_for = move |v: f64, live: bool| {
            let g = geometry.get_untracked()?;
            let placed = with_depth(&g, which, to_f32(v)).filter(|p| live || *p != g)?;
            let (item_id, scene) = ids.get_value();
            Some(Edit::ItemSetGeometry {
                item_id,
                scene_id: Some(scene),
                geometry: placed,
            })
        };
        let commit = move |v: f64| edit_for(v, false).map(|edit| drag.send(edit)).is_some();
        let live = move |scrubbing| drag.follow(scrubbing, move |v| edit_for(v, true));
        let (label, unit, step, decimals) = match which {
            Depth3::Tilt => ("Tilt (X)", "°", 0.5, 1),
            Depth3::Turn => ("Turn (Y)", "°", 0.5, 1),
            Depth3::Depth => ("Depth (Z)", "px", 1.0, 0),
            Depth3::Perspective => ("Perspective", "px", 10.0, 0),
        };
        let (min, max) = which.range();
        // Tilt, turn and depth take mappings; the perspective is no motion property.
        let property = match which {
            Depth3::Tilt => Some(jstream_protocol::MotionProperty::Tilt),
            Depth3::Turn => Some(jstream_protocol::MotionProperty::Turn),
            Depth3::Depth => Some(jstream_protocol::MotionProperty::Depth),
            Depth3::Perspective => None,
        };
        match property {
            Some(property) => view! {
                <NumberField label unit value step decimals min=f64::from(min)
                    max=f64::from(max) map=mapper.mark(property) send=commit live=live />
            }
            .into_any(),
            None => view! {
                <NumberField label unit value step decimals min=f64::from(min)
                    max=f64::from(max) send=commit live=live />
            }
            .into_any(),
        }
    };
    // Whether the box turns to face a 3D scene's camera (ADR-0151 decision 2).
    let billboard = Memo::new(move |_| geometry.get().map(|g| g.billboard));
    let toggle_billboard = move |event: leptos::ev::Event| {
        let on = event_target_checked(&event);
        let Some(g) = geometry.get_untracked().filter(|g| g.billboard != on) else {
            return;
        };
        let (item_id, scene) = ids.get_value();
        send(Edit::ItemSetGeometry {
            item_id,
            scene_id: Some(scene),
            geometry: ItemGeometry { billboard: on, ..g },
        });
    };
    let billboard_field = view! {
        <label class="check" title="In a 3D scene, the box turns to face the camera, wherever it moves; its rotation still rolls it">
            <input
                type="checkbox"
                class="inline-check"
                disabled=move || billboard.with(Option::is_none)
                prop:checked=move || billboard.get().unwrap_or(false)
                on:change=toggle_billboard
            />
            "Face the camera"
        </label>
    };
    // The card's surface (ADR-0151 decision 10): lit by a 3D scene's lights, its back
    // hidden, and once lit its shadows, roughness, metalness and glow (A17).
    let surface = Memo::new(move |_| geometry.get().map(|g| g.surface.unwrap_or_default()));
    let set_surface = move |change: fn(&mut jstream_protocol::Surface, bool), on: bool| {
        let Some(g) = geometry.get_untracked() else {
            return;
        };
        let mut next = g.surface.unwrap_or_default();
        change(&mut next, on);
        if g.surface.unwrap_or_default() == next {
            return;
        }
        let (item_id, scene) = ids.get_value();
        send(Edit::ItemSetGeometry {
            item_id,
            scene_id: Some(scene),
            geometry: ItemGeometry {
                surface: (next != jstream_protocol::Surface::DEFAULT).then_some(next),
                ..g
            },
        });
    };
    // A lit card's numbers; the fields are off while the card is unlit, where they
    // change nothing.
    let surface_number = move |which: SurfaceNumber| {
        let value = Signal::derive(move || {
            surface
                .get()
                .filter(|s| s.lit)
                .map(|s| f64::from(which.get(&s)))
        });
        let commit = move |v: f64| {
            let Some(g) = geometry.get_untracked() else {
                return false;
            };
            let before = g.surface.unwrap_or_default();
            let Some(next) = which.with(before, v) else {
                return false;
            };
            if next == before {
                return false;
            }
            let (item_id, scene) = ids.get_value();
            send(Edit::ItemSetGeometry {
                item_id,
                scene_id: Some(scene),
                geometry: ItemGeometry {
                    surface: (next != jstream_protocol::Surface::DEFAULT).then_some(next),
                    ..g
                },
            });
            true
        };
        let (label, max, title) = which.facts();
        view! {
            <span title=title>
                <NumberField label value step=0.05 decimals=2 min=0.0 max send=commit />
            </span>
        }
    };
    let surface_fields = view! {
        <label class="check" title="In a 3D scene, the scene's lights, their shadows and its environment light the card, as a flat 3D surface">
            <input
                type="checkbox"
                class="inline-check"
                disabled=move || surface.with(Option::is_none)
                prop:checked=move || surface.get().is_some_and(|s| s.lit)
                on:change=move |event| {
                    set_surface(|s, on| s.lit = on, event_target_checked(&event));
                }
            />
            "Lit by the scene"
        </label>
        <label class="check" title="Seen from behind, the card draws nothing instead of its mirrored picture">
            <input
                type="checkbox"
                class="inline-check"
                disabled=move || surface.with(Option::is_none)
                prop:checked=move || {
                    surface.get().is_some_and(|s| s.back == jstream_protocol::CardBack::Hide)
                }
                on:change=move |event| {
                    set_surface(
                        |s, on| {
                            s.back = if on {
                                jstream_protocol::CardBack::Hide
                            } else {
                                jstream_protocol::CardBack::Show
                            };
                        },
                        event_target_checked(&event),
                    );
                }
            />
            "Hide the back"
        </label>
        <label class="check" title="A lit card darkens where the scene's lights cast a shadow on it">
            <input
                type="checkbox"
                class="inline-check"
                disabled=move || !surface.get().is_some_and(|s| s.lit)
                prop:checked=move || surface.get().is_some_and(|s| s.shadows)
                on:change=move |event| {
                    set_surface(|s, on| s.shadows = on, event_target_checked(&event));
                }
            />
            "Receives shadows"
        </label>
        <div class="field-grid">
            {surface_number(SurfaceNumber::Roughness)}
            {surface_number(SurfaceNumber::Metalness)}
            {surface_number(SurfaceNumber::Glow)}
        </div>
    };
    let depth_hint = Signal::derive(move || {
        if geometry.get().is_some_and(|g| in_3d(&g) || g.billboard) {
            "in use".to_owned()
        } else {
            String::new()
        }
    });

    // How the cropped source fills the box (`fit_mode`), as OBS's bounding box type.
    let fit = Memo::new(move |_| geometry.get().map(|g| g.fit_mode));
    let send_fit = move |name: String| {
        let Some(mode) = FIT_MODES.iter().find(|(_, n)| *n == name).map(|(m, _)| *m) else {
            return;
        };
        let Some(g) = geometry.get_untracked().filter(|g| g.fit_mode != mode) else {
            return;
        };
        let (item_id, scene) = ids.get_value();
        send(Edit::ItemSetGeometry {
            item_id,
            scene_id: Some(scene),
            geometry: ItemGeometry {
                fit_mode: mode,
                ..g
            },
        });
    };
    let fit_field = view! {
        <label class="select-field">
            <span class="field-label">"Fit"</span>
            <select
                aria-label="Fit"
                title="How the source fills its box: whole inside it, covering it, or stretched to it"
                disabled=move || fit.with(Option::is_none)
                prop:value=move || fit.get().map_or("", fit_name)
                on:change=move |event| send_fit(event_target_value(&event))
            >
                {FIT_MODES
                    .iter()
                    .map(|(_, name)| view! { <option value=*name>{*name}</option> })
                    .collect_view()}
            </select>
        </label>
    };

    let crop = Memo::new(move |_| current.with(|i| i.as_ref().map(|i| i.crop)));
    let crop_field = move |side: Side, label: &'static str, caption: &'static str| {
        let value = Signal::derive(move || crop.get().map(|c| f64::from(crop_side(&c, side))));
        let edit_for = move |v: f64, live: bool| {
            let c = crop.get_untracked()?;
            let next = with_side(&c, side, to_f32(v));
            let (item_id, scene) = ids.get_value();
            (live || next != c).then_some(Edit::ItemSetCrop {
                item_id,
                scene_id: Some(scene),
                crop: next,
            })
        };
        let commit = move |v: f64| edit_for(v, false).map(|edit| drag.send(edit)).is_some();
        let live = move |scrubbing| drag.follow(scrubbing, move |v| edit_for(v, true));
        let map = mapper.mark(match side {
            Side::Left => jstream_protocol::MotionProperty::CropLeft,
            Side::Right => jstream_protocol::MotionProperty::CropRight,
            Side::Top => jstream_protocol::MotionProperty::CropTop,
            Side::Bottom => jstream_protocol::MotionProperty::CropBottom,
        });
        view! {
            <NumberField label caption unit="px" value step=1.0 decimals=0 min=0.0
                max=f64::from(MAX_CROP) inline=true map send=commit live=live />
        }
    };
    let crop_hint = Signal::derive(move || {
        if crop.get().is_some_and(|c| c != Crop::NONE) {
            "cropped".to_owned()
        } else {
            String::new()
        }
    });

    let blend = Memo::new(move |_| current.with(|i| i.as_ref().map(|i| i.blend)));
    let opacity = Signal::derive(move || {
        current.with(|i| i.as_ref().map(|i| f64::from(i.opacity.get()) * 100.0))
    });
    // A drag on the opacity's field or slider follows live (ADR-0213): each frame's
    // value goes out as a gesture's `live.set`, and the release commits it, one undo step.
    let opacity_drag = EditDrag::new();
    let opacity_edit = move |v: f64, live: bool| {
        let max = f64::from(jstream_protocol::MAX_OPACITY) * 100.0;
        let opacity = Finite32::new(to_f32(v.clamp(0.0, max) / 100.0))?;
        if !live && current.with_untracked(|i| i.as_ref().is_some_and(|i| i.opacity == opacity)) {
            return None;
        }
        let (item_id, scene) = ids.get_value();
        Some(Edit::ItemSetOpacity {
            item_id,
            scene_id: Some(scene),
            opacity,
        })
    };
    let send_opacity = move |v: f64| match opacity_edit(v, false) {
        Some(edit) => {
            opacity_drag.send(vec![edit]);
            true
        }
        None => false,
    };
    let follow_opacity =
        move |scrubbing| opacity_drag.follow(scrubbing, move |v| opacity_edit(v, true));
    let send_blend = move |name: String| {
        let Some(mode) = BlendMode::ALL.into_iter().find(|m| blend_name(*m) == name) else {
            return;
        };
        if Some(mode) != blend.get_untracked() {
            send(Edit::ItemSetBlend {
                item_id: ids.get_value().0,
                blend: mode,
            });
        }
    };
    // How the item moves when the program switches scenes (`item.set_transition`).
    let transition = Memo::new(move |_| current.with(|i| i.as_ref().map(|i| i.transition)));
    let send_transition = move |next: ItemTransition| {
        if transition.get_untracked() == Some(next) {
            return false;
        }
        send(Edit::ItemSetTransition {
            item_id: ids.get_value().0,
            transition: next,
        });
        true
    };
    let delay = Signal::derive(move || transition.get().map(|t| f64::from(t.delay_ms)));
    let send_delay = move |ms: f64| {
        transition
            .get_untracked()
            .is_some_and(|t| send_transition(with_delay(&t, ms)))
    };
    let switch_select = move |field: SwitchField,
                              label: &'static str,
                              options: Vec<(&'static str, &'static str)>| {
        view! {
            <label class="select-field">
                <span class="field-label">{label}</span>
                <select
                    aria-label=label
                    prop:value=move || transition.get().map_or("", |t| switch_value(&t, field))
                    on:change=move |event| {
                        let value = event_target_value(&event);
                        if let Some(next) = transition
                            .get_untracked()
                            .and_then(|t| with_switch(&t, field, &value))
                        {
                            send_transition(next);
                        }
                    }
                >
                    {options
                        .into_iter()
                        .map(|(value, name)| view! { <option value=value>{name}</option> })
                        .collect_view()}
                </select>
            </label>
        }
    };
    // A custom curve's points, edited in place (ADR-0129).
    let item_curve = Signal::derive(move || match transition.get().map(|t| t.easing) {
        Some(ItemEasing::CubicBezier(curve)) => Some(curve),
        _ => None,
    });
    let send_item_curve = move |curve: Bezier| {
        transition.get_untracked().is_some_and(|t| {
            send_transition(ItemTransition {
                easing: ItemEasing::CubicBezier(curve),
                ..t
            })
        })
    };
    // The keyframe scene's timing of the item, while the scene is a keyframe (ADR-0129).
    let keyframe_timing = Signal::derive(move || {
        let (item_id, scene) = ids.get_value();
        studio.collection.with(|c| {
            c.as_ref()?
                .scene(&scene)
                .and_then(|s| keyframe_timing::timing_of(s, &item_id))
        })
    });
    let timing_scene = Signal::derive(move || ids.get_value().1);
    let timing_item = Signal::derive(move || ids.get_value().0);
    let timing_hint_text =
        Signal::derive(move || keyframe_timing::timing_hint(keyframe_timing.get()));
    let switch_hint = Signal::derive(move || {
        if transition.get().is_some_and(|t| !t.is_default()) {
            "customised".to_owned()
        } else {
            String::new()
        }
    });
    let blend_hint = Signal::derive(move || {
        blend
            .get()
            .filter(|m| *m != BlendMode::Normal)
            .map(|m| blend_name(m).to_owned())
            .unwrap_or_default()
    });

    view! {
        <div class="tab-panel" role="tabpanel" aria-label="Transform"
            hidden=move || tab.get() != Tab::Transform>
        {mapper.menu()}
        <Fold title="Position and size" open=true>
            <Show when=move || geometry.get().is_none()>
                <p class="note">
                    "This item is still placed in the old form, whose box depends on its \
                     source's size, so its box can't be edited here or on the canvas."
                </p>
            </Show>
            <AxisRow label="Position">{field(Param::X)} {field(Param::Y)}</AxisRow>
            <AxisRow label="Size">{field(Param::W)} {link_button} {field(Param::H)}</AxisRow>
            <AxisRow label="Scale">{percent_field(true)} {percent_field(false)}</AxisRow>
            <div class="field-grid">
                {field(Param::Rotation)}
                {fit_field}
            </div>
        </Fold>
        <Fold title="3D" open=false hint=depth_hint>
            <div class="field-grid">
                {depth_field(Depth3::Tilt)}
                {depth_field(Depth3::Turn)}
                {depth_field(Depth3::Depth)}
                {depth_field(Depth3::Perspective)}
            </div>
            {billboard_field}
            {surface_fields}
        </Fold>
        <Fold title="Crop" open=true hint=crop_hint>
            <div class="axes four">
                {crop_field(Side::Left, "Left", "L")}
                {crop_field(Side::Right, "Right", "R")}
                {crop_field(Side::Top, "Top", "T")}
                {crop_field(Side::Bottom, "Bottom", "B")}
            </div>
        </Fold>
        <Fold title="Blending" open=true hint=blend_hint>
            {move || keyframe_of.get().map(|parent| view! {
                <p class="note keyframe-note">
                    "Keyframe of “" {parent} "”: the blend mode, filters and properties follow \
                     it. Only placement, visibility and opacity change here."
                </p>
            })}
            <div class="field-grid">
                <label class="select-field">
                    <span class="field-label">"Mode"</span>
                    <select
                        disabled=move || keyframe_of.with(Option::is_some)
                        prop:value=move || blend.get().map_or("Normal", blend_name)
                        on:change=move |event| send_blend(event_target_value(&event))
                    >
                        {BlendMode::ALL
                            .into_iter()
                            .map(|mode| {
                                let name = blend_name(mode);
                                // The engine draws every mode (ADR-0082).
                                view! { <option value=name>{name}</option> }
                            })
                            .collect_view()}
                    </select>
                </label>
                // A slider over 0 to 100 %, beside the field that also takes the boost
                // above it. Both follow a drag live and commit once, on release.
                <div class="slider-field">
                    <span class="field-label">"Opacity"</span>
                    <div class="slider-number">
                        <input
                            type="range"
                            min="0"
                            max="100"
                            step="1"
                            aria-label="Opacity"
                            disabled=move || opacity.with(Option::is_none)
                            prop:value=move || opacity.get().map_or(100.0, |v| v.min(100.0)).to_string()
                            on:input=move |event| {
                                if let Ok(v) = event_target_value(&event).parse::<f64>()
                                    && let Some(edit) = opacity_edit(v, true)
                                {
                                    opacity_drag.show(vec![edit]);
                                }
                            }
                            on:change=move |event| {
                                let sent = event_target_value(&event)
                                    .parse::<f64>()
                                    .is_ok_and(send_opacity);
                                if !sent {
                                    opacity_drag.end();
                                }
                            }
                        />
                        <NumberField named=Signal::stored("Opacity".to_owned()) unit="%"
                            value=opacity step=1.0 decimals=0 min=0.0 max=400.0
                            map=mapper.mark(jstream_protocol::MotionProperty::Opacity) send=send_opacity live=follow_opacity />
                    </div>
                </div>
            </div>
        </Fold>
        </div>
        <div class="tab-panel" role="tabpanel" aria-label="Behaviour"
            hidden=move || tab.get() != Tab::Behaviour>
        // A keyframe changes only placement, visibility, opacity, motion and the timing
        // of moves into it (ADR-0049, ADR-0099, ADR-0129), so its items' own switch
        // settings are the parent's and aren't shown here; its timing is, below.
        <Show when=move || keyframe_of.with(Option::is_none)>
            <Fold title="Scene switches" open=true hint=switch_hint>
                <div class="field-grid">
                    <NumberField label="Delay" unit="ms" value=delay step=10.0 decimals=0 min=0.0
                        max=f64::from(SWITCH_DELAY_MAX) send=send_delay />
                    {switch_select(SwitchField::Easing, "Easing", option_pairs(&ITEM_EASINGS))}
                    {switch_select(SwitchField::Glide, "Glide to other scenes", option_pairs(&GLIDES))}
                    {switch_select(SwitchField::Appear, "Appear", option_pairs(&EFFECTS))}
                    {switch_select(SwitchField::Disappear, "Disappear", option_pairs(&EFFECTS))}
                </div>
                // A custom curve's points (ADR-0129).
                <Show when=move || item_curve.with(Option::is_some)>
                    <CurveEditor curve=item_curve send=send_item_curve />
                </Show>
            </Fold>
        </Show>
        // A keyframe's own timing of the item in moves into it (ADR-0129): in place of
        // the item's delay and easing, and the preset's duration.
        <Show when=move || keyframe_of.with(Option::is_some)>
            <Fold title="Timing into this keyframe" open=true hint=timing_hint_text>
                <p class="note">
                    "How the item moves when a switch, a placed keyframe or a hotkey moves \
                     program into this keyframe. A field left at the item's or the preset's \
                     follows them."
                </p>
                <KeyframeTimingFields timing=keyframe_timing scene_id=timing_scene
                    item_id=timing_item send=send />
            </Fold>
        </Show>
        // Keys that show and hide the item with its own effects (ADR-0101). In a keyframe
        // scene they change that keyframe's own placement of the item.
        {move || {
            let (item_id, scene) = ids.get_value();
            let scene_id = keyframe_of.with(Option::is_some).then_some(scene);
            let toggle = jstream_control::protocol::Action::ItemToggle {
                item_id: item_id.clone(),
                scene_id: scene_id.clone(),
            };
            let show = jstream_control::protocol::Action::ItemShow {
                item_id: item_id.clone(),
                scene_id: scene_id.clone(),
            };
            // A MIDI control or a channel can drive whether it shows too (ADR-0207).
            let visible = jstream_control::protocol::ValueTarget::ItemVisible {
                item_id: item_id.clone(),
                scene_id: scene_id.clone(),
            };
            let hide = jstream_control::protocol::Action::ItemHide { item_id, scene_id };
            view! {
                <Fold title="Hotkeys" open=true>
                    <HotkeyRow label="Toggle" action=toggle />
                    <HotkeyRow label="Show" action=show />
                    <HotkeyRow label="Hide" action=hide />
                    <div class="key-value hotkey-row">
                        <span class="key">"Control"</span>
                        <span class="hotkeys">
                            <crate::panels::learn::Learn
                                target=visible
                                range=crate::panels::learn::SWITCH
                                label="Visible"
                            />
                        </span>
                    </div>
                </Fold>
            }
        }}
        </div>
    }
}

/// The selected scene's header (its icon, name, kind, its labels' chips, the tag button
/// whose popover opens under the header, and the favourite star) and sections.
#[component]
fn SceneSections(scene: SceneId) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let id = StoredValue::new(scene);
    let info = Memo::new(move |_| {
        studio
            .collection
            .with(|c| c.as_ref().and_then(|c| c.scene(&id.get_value()).cloned()))
    });
    let name = move || info.with(|s| s.as_ref().map(|s| s.name.clone()).unwrap_or_default());
    let labels = Signal::derive(move || {
        studio.collection.with(|c| {
            c.as_ref()
                .zip(info.with(|s| s.as_ref().map(|s| s.meta.labels.clone())))
                .map(|(c, ids)| carried(c, &ids))
                .unwrap_or_default()
        })
    });
    let popover = TagPopover::new();
    let favourite = move || info.with(|s| s.as_ref().is_some_and(|s| s.meta.favourite));
    let toggle = move || {
        let Some(s) = session.get() else { return };
        let Some(scene) = info.get_untracked() else {
            return;
        };
        let mut meta = scene.meta.clone();
        meta.favourite = !meta.favourite;
        studio.apply(
            &s,
            vec![Edit::SceneSetMeta {
                scene_id: scene.scene_id,
                meta,
            }],
        );
    };
    let objects = move || info.with(|s| s.as_ref().map_or(0, |s| s.items.len()));
    let used = move || {
        let used = studio.collection.with(|c| {
            c.as_ref()
                .map(|c| used_in(c, &id.get_value()))
                .unwrap_or_default()
        });
        if used.is_empty() {
            "none".to_owned()
        } else {
            used.join(", ")
        }
    };

    // The presets, from the shared collection.
    let transitions = Memo::new(move |_| {
        studio
            .collection
            .with(|c| c.as_ref().map(|c| c.transitions.clone()))
    });
    let overrides = move || {
        info.with(|s| {
            s.as_ref()
                .map(|s| (s.transition_in.clone(), s.transition_out.clone()))
                .unwrap_or_default()
        })
    };
    let preset_name = move |id: &TransitionPresetId| {
        transitions
            .with(|t| {
                t.as_ref()
                    .and_then(|t| t.presets.iter().find(|p| &p.preset_id == id))
                    .map(|p| p.name.clone())
            })
            .unwrap_or_else(|| id.to_string())
    };
    let hint = Signal::derive(move || match overrides() {
        (Some(i), Some(o)) => format!("in {}, out {}", preset_name(&i), preset_name(&o)),
        (Some(i), None) => format!("in {}", preset_name(&i)),
        (None, Some(o)) => format!("out {}", preset_name(&o)),
        (None, None) => String::new(),
    });
    // Sets one direction and keeps the other.
    let set = move |into: bool, value: String| {
        let Some(s) = session.get() else { return };
        let chosen = (!value.is_empty()).then(|| TransitionPresetId::new(value));
        let (now_in, now_out) = overrides();
        let (transition_in, transition_out) = if into {
            (chosen, now_out)
        } else {
            (now_in, chosen)
        };
        studio.apply(
            &s,
            vec![studio::overrides_edit(
                id.get_value(),
                transition_in,
                transition_out,
            )],
        );
    };
    let select = move |into: bool, label: &'static str| {
        let current = move || {
            let (i, o) = overrides();
            if into { i } else { o }.map_or_else(String::new, |id| id.to_string())
        };
        view! {
            <div class="key-value">
                <span class="key">{label}</span>
                <select
                    aria-label=label
                    disabled=move || transitions.with(Option::is_none)
                    on:change=move |event| set(into, event_target_value(&event))
                >
                    {move || {
                        let now = current();
                        transitions
                            .with(|t| t.as_ref().map(transition_options))
                            .unwrap_or_else(|| vec![(now.clone(), now.clone())])
                            .into_iter()
                            .map(|(value, name)| {
                                let selected = value == now;
                                view! { <option value=value selected=selected>{name}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </div>
        }
    };

    // A keyframe scene's parent, for its kind tag.
    let keyframe_of = Memo::new(move |_| {
        studio.collection.with(|c| {
            c.as_ref()?
                .parent_of(&id.get_value())
                .map(|p| p.name.clone())
        })
    });
    let kind = move || {
        keyframe_of.get().map_or_else(
            || "Scene".to_owned(),
            |parent| format!("Keyframe of “{parent}”"),
        )
    };
    // A keyframe scene shows the keyframe diamond, as its row does.
    let icon = move || {
        if keyframe_of.with(Option::is_some) {
            return "keyframe";
        }
        info.with(|s| {
            s.as_ref()
                .and_then(|s| s.meta.icon.as_deref())
                .map_or("layers", |icon| named(icon, "layers"))
        })
    };

    view! {
        <div class="inspector-head">
            {move || view! { <span class="head-icon"><Icon name=icon() size=15 /></span> }}
            <span class="source-title" title=name>{name}</span>
            <span class="kind-tag" class:keyframe=move || keyframe_of.with(Option::is_some)>{kind}</span>
            <LabelChips labels=labels />
            <TagButton popover=popover name=Signal::derive(name) always=true />
            {favourite_button(favourite, toggle)}
        </div>
        <LabelPopover popover=popover target=Tagged::Scene(id.get_value()) />
        <Fold title="Scene" open=true>
            <div class="key-value"><span class="key">"Objects"</span><span>{objects}</span></div>
            <div class="key-value"><span class="key">"Used as a source in"</span><span>{used}</span></div>
            <HotkeyRow label="Hotkey" action=hotkeys::switch_to(&id.get_value()) />
        </Fold>
        <Fold title="Transitions" open=true hint=hint>
            {select(true, "Transition in")}
            {select(false, "Transition out")}
            <p class="note">"If both scenes override, the next scene's “in” wins."</p>
        </Fold>
    }
}

/// A Hotkey row: the chords bound to `action` (a scene's `scene.switch` or
/// `scene.zoom_camera`, an item's `item.toggle`, `item.show` or `item.hide`), each with a
/// button that unbinds it, and "Set key", which binds the next chord pressed (Escape
/// cancels). For an action that takes steps (`scene.zoom_camera`), a turn of the wheel
/// over the button with a modifier held binds that wheel chord, such as `Ctrl+WheelUp`
/// (ADR-0112 §3). A binding is sent at once.
#[component]
pub(crate) fn HotkeyRow(
    label: &'static str,
    action: jstream_control::protocol::Action,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let id = StoredValue::new(action);
    let chords = Memo::new(move |_| {
        studio.collection.with(|c| {
            c.as_ref()
                .map(|c| c.chords_for(&id.get_value()))
                .unwrap_or_default()
        })
    });
    let capturing = RwSignal::new(false);
    let takes_steps = id.with_value(jstream_control::protocol::Action::takes_steps);
    let send = move |edits: Vec<Edit>| {
        if let (Some(s), false) = (session.get(), edits.is_empty()) {
            studio.apply(&s, edits);
        }
    };
    let bind = move |chord: Chord| {
        capturing.set(false);
        let edits = studio.collection.with_untracked(|c| {
            c.as_ref()
                .map(|c| hotkeys::bind_edits(c, &id.get_value(), &chord))
                .unwrap_or_default()
        });
        send(edits);
    };
    let on_key = move |event: leptos::ev::KeyboardEvent| {
        if !capturing.get_untracked() {
            return;
        }
        // The key is the capture's: no hotkey runs, and Tab doesn't move the focus.
        event.stop_propagation();
        event.prevent_default();
        if event.key() == "Escape" {
            capturing.set(false);
            return;
        }
        let Some(chord) = hotkeys::of_event(&event) else {
            return;
        };
        bind(chord);
    };
    let on_wheel = move |event: leptos::ev::WheelEvent| {
        if !capturing.get_untracked() || !takes_steps {
            return;
        }
        let shift = event.shift_key();
        let Some(chord) = hotkeys::wheel_chord(
            event.ctrl_key(),
            event.alt_key(),
            shift,
            event.meta_key(),
            hotkeys::wheel_delta(event.delta_x(), event.delta_y(), shift),
        ) else {
            return;
        };
        // The turn is the capture's: no wheel chord runs, and the page doesn't zoom.
        event.stop_propagation();
        event.prevent_default();
        bind(chord);
    };
    let prompt = if takes_steps {
        "Press a key or Ctrl+wheel…"
    } else {
        "Press a key…"
    };
    let focus_only = crate::host::desktop_wheel_focus_only();
    let macos = crate::host::on_macos();
    let chip = move |chord: Chord| {
        let shown = hotkeys::label(&chord);
        let title = format!("Unbind {shown}");
        let note = hotkeys::chord_note(&chord, focus_only, macos);
        view! {
            <span class="hotkey-chip" class:focus-only=note.is_some() title=note>
                <kbd>{shown}</kbd>
                {note.map(|note| view! { <span class="chip-note" aria-label=note>"focus only"</span> })}
                <button
                    type="button"
                    class="icon-button"
                    title=title.clone()
                    aria-label=title
                    on:click=move |_| {
                        let edits = studio.collection.with_untracked(|c| {
                            c.as_ref()
                                .map(|c| c.unbind_edits(&chord, &id.get_value()))
                                .unwrap_or_default()
                        });
                        send(edits);
                    }
                >
                    "×"
                </button>
            </span>
        }
    };
    view! {
        <div class="key-value hotkey-row">
            <span class="key">{label}</span>
            <span class="hotkeys">
                {move || chords.with(Vec::is_empty).then_some(view! { <span class="none">"none"</span> })}
                <For each=move || chords.get() key=|c| c.clone() children=chip />
                <button
                    type="button"
                    class="set-key"
                    class:capturing=move || capturing.get()
                    on:click=move |_| capturing.update(|c| *c = !*c)
                    on:keydown=on_key
                    on:wheel=on_wheel
                    on:blur=move |_| capturing.set(false)
                >
                    {move || if capturing.get() { prompt } else { "Set key" }}
                </button>
            </span>
        </div>
    }
}

/// One of a lit card's surface numbers in the Inspector's 3D fold (A17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceNumber {
    /// 0 is a mirror-like sheen, 1 fully matte.
    Roughness,
    /// 0 is paint or paper, 1 metal.
    Metalness,
    /// How much of its picture a lit card adds back unlit (`emissive`), 0 to 4.
    Glow,
}

impl SurfaceNumber {
    /// The field's label, its largest value and its tooltip.
    pub fn facts(self) -> (&'static str, f64, &'static str) {
        match self {
            SurfaceNumber::Roughness => (
                "Roughness",
                1.0,
                "How matte the lit card is: 0 shines like glass, 1 is fully matte",
            ),
            SurfaceNumber::Metalness => (
                "Metalness",
                1.0,
                "How metallic the lit card is: 0 is paint or paper, 1 metal",
            ),
            SurfaceNumber::Glow => (
                "Glow",
                4.0,
                "How much of its own picture the lit card adds back unlit, so a screen still glows in a dark set",
            ),
        }
    }

    /// The number in `surface`.
    pub fn get(self, surface: &jstream_protocol::Surface) -> f32 {
        match self {
            SurfaceNumber::Roughness => surface.roughness.get(),
            SurfaceNumber::Metalness => surface.metalness.get(),
            SurfaceNumber::Glow => surface.emissive.get(),
        }
    }

    /// `surface` with the number set to `value`, kept to its range; `None` for a value
    /// that isn't finite.
    pub fn with(
        self,
        mut surface: jstream_protocol::Surface,
        value: f64,
    ) -> Option<jstream_protocol::Surface> {
        let (_, max, _) = self.facts();
        let kept = Finite32::new(value.clamp(0.0, max) as f32)?;
        match self {
            SurfaceNumber::Roughness => surface.roughness = kept,
            SurfaceNumber::Metalness => surface.metalness = kept,
            SurfaceNumber::Glow => surface.emissive = kept,
        }
        Some(surface)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{Size, Vec2};

    #[test]
    fn a_surface_number_is_kept_to_its_range() {
        let base = jstream_protocol::Surface::DEFAULT;
        let rough = SurfaceNumber::Roughness.with(base, 0.25).expect("finite");
        assert_eq!(SurfaceNumber::Roughness.get(&rough), 0.25);
        let metal = SurfaceNumber::Metalness.with(base, 3.0).expect("finite");
        assert_eq!(
            SurfaceNumber::Metalness.get(&metal),
            1.0,
            "metalness tops at 1"
        );
        let glow = SurfaceNumber::Glow.with(base, 3.0).expect("finite");
        assert_eq!(SurfaceNumber::Glow.get(&glow), 3.0, "glow goes to 4");
        let low = SurfaceNumber::Glow.with(base, -1.0).expect("finite");
        assert_eq!(SurfaceNumber::Glow.get(&low), 0.0);
        assert!(SurfaceNumber::Glow.with(base, f64::NAN).is_none());
    }

    fn geometry(cx: f32, cy: f32, w: f32, h: f32) -> ItemGeometry {
        ItemGeometry::try_new(
            Vec2::new(cx, cy).expect("finite"),
            Size::try_new(w, h).expect("positive"),
        )
        .expect("a valid box")
    }

    #[test]
    fn a_kind_with_no_name_yet_reads_with_a_capital() {
        assert_eq!(sentence_case("color"), "Color");
        assert_eq!(sentence_case("image_slideshow"), "Image_slideshow");
        assert_eq!(sentence_case(""), "");
    }

    #[test]
    fn fields_show_the_top_left_corner_and_size() {
        let g = geometry(1614.0, 702.0, 460.0, 410.0);
        assert_eq!(param_value(&g, Param::X), 1384.0);
        assert_eq!(param_value(&g, Param::Y), 497.0);
        assert_eq!(param_value(&g, Param::W), 460.0);
        assert_eq!(param_value(&g, Param::H), 410.0);
        assert_eq!(param_value(&g, Param::Rotation), 0.0);
    }

    #[test]
    fn the_size_reads_and_sets_as_a_percent_of_the_sources() {
        let g = geometry(480.0, 270.0, 960.0, 540.0);
        assert_eq!(percent(&g, (1920, 1080), true), Some(50.0));
        assert_eq!(percent(&g, (1920, 1080), false), Some(50.0));
        assert_eq!(percent(&g, (0, 1080), true), None);
        // 25 % across, linked: the height follows; the top-left corner stays.
        let quarter = with_percent(&g, (1920, 1080), true, 25.0, true).expect("a box");
        assert_eq!(
            (quarter.size.width.get(), quarter.size.height.get()),
            (480.0, 270.0)
        );
        assert_eq!(top_left(&quarter), (0.0, 0.0));
        // Unlinked, H % changes the height alone.
        let tall = with_percent(&g, (1920, 1080), false, 100.0, false).expect("a box");
        assert_eq!(
            (tall.size.width.get(), tall.size.height.get()),
            (960.0, 1080.0)
        );
        // Kept to 0.1 %.
        let tiny = with_percent(&g, (1920, 1080), true, 0.0, false).expect("a box");
        assert!((tiny.size.width.get() - 1.92).abs() < 1e-4);
    }

    #[test]
    fn a_new_position_moves_the_box() {
        let g = geometry(100.0, 100.0, 40.0, 20.0);
        let moved = with_param(&g, Param::X, 0.0, true).expect("a box");
        assert_eq!(top_left(&moved), (0.0, 90.0));
        assert_eq!(moved.size, g.size);
        let moved = with_param(&g, Param::Y, -20000.0, true).expect("a box");
        assert_eq!(top_left(&moved).1, -MAX_POSITION);
    }

    #[test]
    fn a_new_size_keeps_the_top_left_corner() {
        let g = geometry(100.0, 100.0, 40.0, 20.0);
        let wider = with_param(&g, Param::W, 80.0, false).expect("a box");
        assert_eq!(top_left(&wider), (80.0, 90.0));
        assert_eq!(
            (wider.size.width.get(), wider.size.height.get()),
            (80.0, 20.0)
        );
    }

    #[test]
    fn linked_sides_keep_the_aspect_ratio() {
        let g = geometry(0.0, 0.0, 460.0, 410.0);
        let wider = with_param(&g, Param::W, 920.0, true).expect("a box");
        assert_eq!(wider.size.height.get(), 820.0);
        let taller = with_param(&g, Param::H, 100.0, true).expect("a box");
        assert_eq!(taller.size.width.get(), 112.2);
        // The linked side never goes below the minimum.
        let thin = geometry(0.0, 0.0, 1000.0, 2.0);
        let narrow = with_param(&thin, Param::W, 10.0, true).expect("a box");
        assert_eq!(narrow.size.height.get(), MIN_SIZE);
        // Nor above the maximum.
        let tall = geometry(0.0, 0.0, 10.0, 1000.0);
        let wide = with_param(&tall, Param::W, 5000.0, true).expect("a box");
        assert_eq!(wide.size.height.get(), MAX_SIZE);
    }

    #[test]
    fn sizes_and_rotations_stay_in_range() {
        let g = geometry(0.0, 0.0, 40.0, 20.0);
        let tiny = with_param(&g, Param::W, -5.0, false).expect("a box");
        assert_eq!(tiny.size.width.get(), MIN_SIZE);
        let turned = with_param(&g, Param::Rotation, 400.0, false).expect("a box");
        assert_eq!(turned.rotation_deg.get(), 360.0);
        assert_eq!(turned.center, g.center);
    }

    #[test]
    fn a_dragged_box_or_crop_shows_live_and_anything_else_waits_for_the_release() {
        // #1734: placement and crop are live values; opacity is not.
        let item = ItemId::new("item");
        let scene = Some(SceneId::new("scene"));
        let g = geometry(10.0, 20.0, 40.0, 30.0);
        let placed = Edit::ItemSetGeometry {
            item_id: item.clone(),
            scene_id: scene.clone(),
            geometry: g,
        };
        assert_eq!(
            live_values(&placed),
            Some((vec![(item.clone(), g)], Vec::new()))
        );
        let crop = with_side(&Crop::NONE, Side::Left, 8.0);
        let cropped = Edit::ItemSetCrop {
            item_id: item.clone(),
            scene_id: scene.clone(),
            crop,
        };
        assert_eq!(
            live_values(&cropped),
            Some((Vec::new(), vec![(item.clone(), crop)]))
        );
        let opacity = Edit::ItemSetOpacity {
            item_id: item,
            scene_id: scene,
            opacity: Finite32::ZERO,
        };
        assert_eq!(live_values(&opacity), None);
    }

    #[test]
    fn crop_sides_round_and_stay_in_range() {
        let crop = with_side(&Crop::NONE, Side::Left, 24.4);
        assert_eq!(crop_side(&crop, Side::Left), 24);
        let crop = with_side(&crop, Side::Bottom, 9000.0);
        assert_eq!(crop.bottom, 4000);
        let crop = with_side(&crop, Side::Top, -3.0);
        assert_eq!(crop.top, 0);
        assert_eq!(crop.left, 24);
    }

    #[test]
    fn a_first_3d_change_brings_a_perspective() {
        let g = geometry(100.0, 100.0, 40.0, 20.0);
        assert!(!in_3d(&g));
        assert_eq!(depth_value(&g, Depth3::Perspective), DEFAULT_PERSPECTIVE);
        let tilted = with_depth(&g, Depth3::Tilt, 30.0).expect("a box");
        assert!(in_3d(&tilted));
        assert_eq!(tilted.tilt_deg.get(), 30.0);
        assert_eq!(
            tilted.perspective_px.map(Finite32::get),
            Some(DEFAULT_PERSPECTIVE)
        );
        // A set perspective is kept, and every field stays in its range.
        let far = with_depth(&tilted, Depth3::Perspective, 50_000.0).expect("a box");
        assert_eq!(far.perspective_px.map(Finite32::get), Some(20_000.0));
        let turned = with_depth(&far, Depth3::Turn, -400.0).expect("a box");
        assert_eq!(depth_value(&turned, Depth3::Turn), -180.0);
        assert_eq!(turned.perspective_px, far.perspective_px);
        // Setting only the perspective leaves the item flat.
        let flat = with_depth(&g, Depth3::Perspective, 800.0).expect("a box");
        assert!(!in_3d(&flat));
        assert_eq!(flat.center, g.center);
    }

    #[test]
    fn folds_read_back_what_was_stored() {
        let mut folds = HashMap::new();
        folds.insert("3D".to_owned(), false);
        folds.insert("Crop".to_owned(), true);
        assert_eq!(parse_folds(&folds_json(&folds)), folds);
        assert!(parse_folds("not json").is_empty());
    }

    #[test]
    fn a_stored_tab_reads_back_and_anything_else_is_transform() {
        for tab in Tab::ALL {
            assert_eq!(Tab::from_key(tab.key()), tab);
        }
        assert_eq!(Tab::from_key("properties"), Tab::Transform);
        assert_eq!(Tab::from_key(""), Tab::Transform);
    }

    #[test]
    fn the_arrow_keys_step_along_the_tabs_and_wrap() {
        assert_eq!(Tab::Transform.step(1), Tab::Motion);
        assert_eq!(Tab::Motion.step(1), Tab::Behaviour);
        assert_eq!(Tab::Behaviour.step(1), Tab::Transform);
        assert_eq!(Tab::Transform.step(-1), Tab::Behaviour);
        assert_eq!(Tab::Behaviour.step(-1), Tab::Motion);
    }

    #[test]
    fn only_the_motion_tab_counts_and_only_when_there_is_one() {
        assert_eq!(tab_badge(Tab::Motion, 0), None);
        assert_eq!(tab_badge(Tab::Motion, 2).as_deref(), Some("2"));
        assert_eq!(tab_badge(Tab::Transform, 2), None);
        assert_eq!(tab_badge(Tab::Behaviour, 2), None);
    }

    #[test]
    fn every_fit_mode_has_its_own_name() {
        for mode in [FitMode::Fit, FitMode::Fill, FitMode::Stretch] {
            let name = fit_name(mode);
            assert_eq!(
                FIT_MODES.iter().find(|(_, n)| *n == name).map(|(m, _)| *m),
                Some(mode)
            );
        }
    }

    #[test]
    fn every_blend_mode_has_a_distinct_name() {
        let names: Vec<_> = BlendMode::ALL.into_iter().map(blend_name).collect();
        assert_eq!(names[0], "Normal");
        let mut unique = names.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), names.len());
    }

    #[test]
    fn scene_switch_fields_read_and_write_the_item_s_settings() {
        let t = ItemTransition::default();
        for field in [
            SwitchField::Easing,
            SwitchField::Appear,
            SwitchField::Disappear,
        ] {
            assert_eq!(switch_value(&t, field), "inherit");
        }
        assert_eq!(switch_value(&t, SwitchField::Glide), "auto");
        let next = with_switch(&t, SwitchField::Glide, "never").expect("an option");
        assert_eq!(next.glide, Glide::Never);
        let next = with_switch(&next, SwitchField::Appear, "slide").expect("an option");
        assert_eq!(next.appear, TransitionEffect::Slide);
        assert_eq!(switch_value(&next, SwitchField::Appear), "slide");
        let next = with_switch(&next, SwitchField::Easing, "spring").expect("an option");
        assert_eq!(next.easing, ItemEasing::Spring);
        assert_eq!(with_switch(&t, SwitchField::Disappear, "spin"), None);
        assert!(!next.is_default());
        assert_eq!(with_delay(&t, 152.4).delay_ms, 152);
        assert_eq!(with_delay(&t, 9000.0).delay_ms, SWITCH_DELAY_MAX);
        assert_eq!(with_delay(&t, -5.0).delay_ms, 0);
    }

    /// ADR-0129's easings: ease in and hold by name, and a custom curve that starts from
    /// the back-out curve, reads as custom whatever its points, and keeps them when
    /// picked again.
    #[test]
    fn the_easing_select_offers_ease_in_hold_and_a_custom_curve() {
        let t = ItemTransition::default();
        let next = with_switch(&t, SwitchField::Easing, "ease_in").expect("an option");
        assert_eq!(next.easing, ItemEasing::EaseIn);
        let next = with_switch(&t, SwitchField::Easing, "hold").expect("an option");
        assert_eq!(switch_value(&next, SwitchField::Easing), "hold");
        let curve = with_switch(&t, SwitchField::Easing, "cubic_bezier").expect("an option");
        assert_eq!(curve.easing, ItemEasing::CubicBezier(Bezier::BACK_OUT));
        let own = ItemTransition {
            easing: ItemEasing::CubicBezier(Bezier {
                x1: Finite32::ZERO,
                y1: Finite32::ONE,
                x2: Finite32::ONE,
                y2: Finite32::ZERO,
            }),
            ..t
        };
        assert_eq!(switch_value(&own, SwitchField::Easing), "cubic_bezier");
        assert_eq!(
            with_switch(&own, SwitchField::Easing, "cubic_bezier"),
            Some(own)
        );
    }
}
