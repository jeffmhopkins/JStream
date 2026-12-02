//! Filters (spec-panels.md 5, spec-workspace.md 6.2.6 to 6.4): the selected item's
//! source's video and audio chains (ADR-0026) in the Filters panel and the Properties
//! dialog (whose list and pane are [`PropertiesAndFilters`]), a scene's chain and the selected item's own effects (ADR-0065) in the Filters
//! panel, the program output's and each output's chains (ADR-0080) in the Filters panel
//! once an FX button picks them, and the Add filter dialog and the Filters window over them. A row turns its
//! filter on or off, shows a summary of its settings, opens its settings, drags to
//! another place in its chain and removes it. A filter with three settings or fewer
//! opens in place under its row; one with more opens the Filters window (after OBS's):
//! a scope switcher (Source, This item, Scene), the chain on the left and the selected
//! filter's settings on the right, over an undimmed canvas. Its changes apply at once
//! and Cancel puts back what it did (`window_restore`). Settings forms come from the kind's
//! descriptor (ADR-0025) through the Inspector's form (`properties.rs`).
//!
//! `kind.list` names the engine's filter kinds; the prototype's catalogue gives the
//! groups and hints of the ones it knows. The catalogue, the summary and the choice of
//! in place or dialog are plain functions, tested natively.
//!
//! Docs: docs/UI-FEATURES.md#filters, docs/UI-FEATURES.md#dialogs

use crate::app::SessionContext;
use crate::dialog::Modal;
use crate::dock::PanelId;
use crate::icons::Icon;
use crate::panels::add_source::{has_picture, type_label};
use crate::panels::custom_shader::{self, ShaderEditor};
use crate::panels::device_preview::{SavedPreview, Shows};
use crate::panels::filter_presets::{preset_patch, presets};
use crate::panels::gesture::EditDrag;
use crate::panels::learn::LearnOwner;
use crate::panels::properties::{Form, LiveField, draft_patch, value_of};
use crate::panels::tree::{Reorder, Side, dropped_at};
use crate::settings::{SettingsDialog, SettingsPage};
use crate::store::{Collection, Studio, apply, query};
use crate::workspace::DockState;
use jstream_control::protocol::{
    Action, Edit, EffectsSpace, FOLLOW_POINTER_KIND, FilterChain, FilterChains, FilterId,
    FilterInfo, FilterOwner, HistoryOp, ItemId, KindCategory, KindDescriptor, KindSummary,
    MAX_CHAIN_FILTERS, OutputKind, OutputState, OverrideField, ParamType, Query, QueryResult,
    Reference, Rev, SceneId, Settings, SourceId, SourceInfo, SourceKind,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};

/// The most settings a filter has to open in place under its row (F7).
pub const EASY_PARAMS: usize = 3;

/// The prototype's catalogue entry for a filter kind it knows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Known {
    chain: FilterChain,
    group: &'static str,
    name: &'static str,
    hint: &'static str,
}

/// The video groups, in the catalogue's order (spec-workspace.md 6.4.7).
const VIDEO_GROUPS: [&str; 7] = [
    "Color and keying",
    "Detail",
    "Style",
    "Motion and timing",
    "Uses another scene",
    "Effect packs",
    "Other",
];

/// The audio groups, in the catalogue's order.
const AUDIO_GROUPS: [&str; 7] = [
    "Levels and dynamics",
    "Cleanup",
    "Tone",
    "Timing",
    "Mastering",
    "Plugins",
    "Other",
];

/// The kinds the prototype's catalogue has, by the engine's kind ID, in its order. The
/// engine's kinds the prototype lacks (pixelate, aspect ratio, image mask) join the
/// group they fit, and its wishes the engine lacks are left out.
const KNOWN: [(&str, Known); 33] = {
    use FilterChain::{Audio, Video};
    const fn k(
        chain: FilterChain,
        group: &'static str,
        name: &'static str,
        hint: &'static str,
    ) -> Known {
        Known {
            chain,
            group,
            name,
            hint,
        }
    }
    const CK: &str = "Color and keying";
    const LD: &str = "Levels and dynamics";
    [
        (
            "color_correction",
            k(
                Video,
                CK,
                "Color correction",
                "Gamma, contrast, saturation, hue",
            ),
        ),
        (
            "apply_lut",
            k(Video, CK, "Apply LUT", "A .cube or .png color look"),
        ),
        (
            "chroma_key",
            k(Video, CK, "Chroma key", "Remove a green or blue screen"),
        ),
        (
            "color_key",
            k(Video, CK, "Color key", "Remove any one color"),
        ),
        (
            "luma_key",
            k(Video, CK, "Luma key", "Remove dark or bright areas"),
        ),
        (
            "image_mask",
            k(Video, CK, "Image mask", "Cut out by an image’s shape"),
        ),
        ("sharpen", k(Video, "Detail", "Sharpen", "Crisper detail")),
        (
            "blur",
            k(Video, "Detail", "Blur", "Gaussian, whole image or an area"),
        ),
        (
            "pixelate",
            k(
                Video,
                "Detail",
                "Pixelate",
                "Big square pixels, whole image or an area",
            ),
        ),
        (
            "rounded_corners",
            k(
                Video,
                "Style",
                "Rounded corners",
                "Round the corners, optional border",
            ),
        ),
        (
            "border",
            k(
                Video,
                "Style",
                "Border",
                "Rounded, dashed, gradient or double edges",
            ),
        ),
        (
            "drop_shadow",
            k(Video, "Style", "Drop shadow", "Soft shadow behind"),
        ),
        (
            "outline",
            k(Video, "Style", "Outline", "A stroke around the shape"),
        ),
        (
            "glow",
            k(
                Video,
                "Style",
                "Glow",
                "Soft light around a shape’s edge, past an item’s box",
            ),
        ),
        (
            "bloom",
            k(Video, "Style", "Bloom", "Bright parts give off light"),
        ),
        (
            "vignette",
            k(Video, "Style", "Vignette", "Darken or tint the edges"),
        ),
        (
            "scanlines",
            k(
                Video,
                "Style",
                "Scanlines",
                "A CRT or monitor-screen look, with grain and flicker",
            ),
        ),
        (
            "hologram",
            k(
                Video,
                "Style",
                "Hologram",
                "A projected hologram: one colour, see-through, scanlines and a reveal",
            ),
        ),
        (
            "ambient_occlusion",
            k(
                Video,
                "Style",
                "Ambient occlusion",
                "Shade creases and contact, on a 3D scene",
            ),
        ),
        (
            "depth_bloom",
            k(
                Video,
                "Style",
                "Depth bloom",
                "Bloom that stops at what's in front, on a 3D scene",
            ),
        ),
        (
            "depth_fog",
            k(
                Video,
                "Style",
                "Depth fog",
                "Fog by distance, on a 3D scene",
            ),
        ),
        (
            "floor_reflection",
            k(
                Video,
                "Style",
                "Floor reflection",
                "Mirror the scene in a level floor, on a 3D scene",
            ),
        ),
        (
            "volumetric_fog",
            k(
                Video,
                "Style",
                "Volumetric fog",
                "Drifting fog lit by the scene's lights, on a 3D scene",
            ),
        ),
        (
            "aspect_ratio",
            k(
                Video,
                "Style",
                "Aspect ratio",
                "Crop, pad or stretch to a shape",
            ),
        ),
        (
            "scroll",
            k(
                Video,
                "Motion and timing",
                "Scroll",
                "Continuously scroll the image",
            ),
        ),
        (
            "video_delay",
            k(
                Video,
                "Motion and timing",
                "Video delay",
                "Hold the picture back to match audio",
            ),
        ),
        (
            "follow_pointer",
            k(
                Video,
                "Motion and timing",
                "Follow pointer",
                "The scene’s camera glides after the pointer over this capture",
            ),
        ),
        (
            "scene_mask",
            k(
                Video,
                "Uses another scene",
                "Scene mask",
                "Cut out by another scene’s shape",
            ),
        ),
        ("gain", k(Audio, LD, "Gain", "Turn it up or down")),
        (
            "compressor",
            k(Audio, LD, "Compressor", "Even out loud and quiet"),
        ),
        ("limiter", k(Audio, LD, "Limiter", "Never go over a level")),
        (
            "noise_gate",
            k(Audio, LD, "Noise gate", "Silence below a level"),
        ),
        (
            "delay",
            k(
                Audio,
                "Timing",
                "Audio delay",
                "Hold the sound back to match video",
            ),
        ),
    ]
};

fn known(kind: &str) -> Option<(usize, Known)> {
    KNOWN
        .iter()
        .position(|(id, _)| *id == kind)
        .map(|at| (at, KNOWN[at].1))
}

/// A filter kind to offer in the Add filter dialog.
#[derive(Clone, Debug, PartialEq)]
pub struct FilterType {
    /// The kind's ID.
    pub kind: String,
    /// The chain it goes on.
    pub chain: FilterChain,
    /// Its group in the catalogue.
    pub group: &'static str,
    /// Its name.
    pub name: String,
    /// What it does, in a few words; empty when the prototype doesn't know it.
    pub hint: &'static str,
}

/// The chain a filter kind's category puts it on, if it is a filter kind.
fn chain_of(category: KindCategory) -> Option<FilterChain> {
    match category {
        KindCategory::VideoFilter => Some(FilterChain::Video),
        KindCategory::AudioFilter => Some(FilterChain::Audio),
        _ => None,
    }
}

/// The audio group CLAP plugins are offered under.
const PLUGINS_GROUP: &str = "Plugins";

/// The Plugins group when an audio chain has no CLAP plugin to offer: where to look, and
/// a link to the Settings dialog's Audio page, whose Audio plugins section says (#1212).
fn no_clap_plugins(settings: Option<SettingsDialog>) -> AnyView {
    view! {
        <div class="add-filter-group">{PLUGINS_GROUP}</div>
        <p class="add-filter-clap">
            "No CLAP audio plugins found. "
            {settings.map(|settings| view! {
                <button
                    type="button"
                    class="link"
                    on:click=move |_| settings.open(SettingsPage::Audio)
                >
                    "Where to install them…"
                </button>
            })}
        </p>
    }
    .into_any()
}

/// The prefix of a CLAP plugin's kind, `clap/<plugin id>` (ADR-0035): one kind per
/// audio effect the engine's scan found.
const CLAP_PREFIX: &str = "clap/";

/// The filter type `kind_id` names, from `kind.list`'s summary when it has one: the
/// prototype's name, group and hint when it knows the kind, a CLAP plugin's kind
/// (`clap/<plugin id>`) under Plugins by the plugin's name, an effect pack's kind
/// (`pack/effect`) under Effect packs, and anything else under Other by its engine name.
fn filter_type(kind_id: &str, chain: FilterChain, engine_name: Option<&str>) -> FilterType {
    let fallback = engine_name.unwrap_or(kind_id).to_owned();
    match known(kind_id) {
        Some((_, k)) => FilterType {
            kind: kind_id.to_owned(),
            chain: k.chain,
            group: k.group,
            name: k.name.to_owned(),
            hint: k.hint,
        },
        None if chain == FilterChain::Audio && kind_id.starts_with(CLAP_PREFIX) => FilterType {
            kind: kind_id.to_owned(),
            chain,
            group: PLUGINS_GROUP,
            name: fallback,
            hint: "A CLAP audio effect",
        },
        None => FilterType {
            kind: kind_id.to_owned(),
            chain,
            group: if kind_id.contains('/') {
                "Effect packs"
            } else {
                "Other"
            },
            name: fallback,
            hint: if kind_id.contains('/') {
                "From an effect pack"
            } else {
                ""
            },
        },
    }
}

/// A filter's name: the prototype's for a kind it knows, else `kind.list`'s, else its
/// kind ID.
pub fn filter_name(kinds: &[KindSummary], kind_id: &str) -> String {
    if let Some((_, k)) = known(kind_id) {
        return k.name.to_owned();
    }
    kinds
        .iter()
        .find(|k| k.kind_id == kind_id && chain_of(k.category).is_some())
        .map_or_else(|| kind_id.to_owned(), |k| k.name.clone())
}

/// Whether `kind.list` marks `kind_id` quarantined: an effect-pack kind a GPU device
/// loss was blamed on, bypassed until a person re-enables it (ADR-0087).
pub fn quarantined(kinds: &[KindSummary], kind_id: &str) -> bool {
    kinds.iter().any(|k| k.kind_id == kind_id && k.quarantined)
}

/// The filter kinds to offer for an owner with these chains: every filter kind
/// `kind.list` reported for them, video first, in the catalogue's group order and the
/// prototype's order within a group, then by name.
pub fn catalogue(kinds: &[KindSummary], video: bool, audio: bool) -> Vec<FilterType> {
    let mut types: Vec<FilterType> = kinds
        .iter()
        .filter_map(|k| {
            let chain = chain_of(k.category)?;
            let wanted = match chain {
                FilterChain::Video => video,
                FilterChain::Audio => audio,
            };
            wanted.then(|| filter_type(&k.kind_id, chain, Some(&k.name)))
        })
        .collect();
    let rank = |t: &FilterType| {
        let groups: &[&str] = match t.chain {
            FilterChain::Video => &VIDEO_GROUPS,
            FilterChain::Audio => &AUDIO_GROUPS,
        };
        (
            t.chain == FilterChain::Audio,
            groups
                .iter()
                .position(|g| *g == t.group)
                .unwrap_or(groups.len()),
            known(&t.kind).map_or(KNOWN.len(), |(at, _)| at),
        )
    };
    types.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.name.cmp(&b.name)));
    types
}

/// Whether `owner` may take a Follow pointer filter (ADR-0120): an item's own effects,
/// on an item that shows a display or window capture. The Add filter dialog offers the
/// kind only there.
pub fn takes_follow(collection: &Collection, owner: &FilterOwner) -> bool {
    let FilterOwner::Item { item_id } = owner else {
        return false;
    };
    collection
        .item(item_id)
        .and_then(|(_, item)| collection.source(&item.source_id))
        .is_some_and(|source| {
            matches!(&source.kind, SourceKind::Builtin { kind } if kind == "display" || kind == "window")
        })
}

/// The Add filter entry that writes a new custom shader (#1232): not a kind, so the
/// dialog makes one first. No kind ID has a `+`.
pub const NEW_SHADER: &str = "+custom-shader";

/// The catalogue with the Custom shader entry for an owner with a video chain: last in
/// the Effect packs group, before Other and the audio kinds. An engine that lists no
/// kinds gets none, so the dialog still says it lists no filters.
pub fn with_custom(mut types: Vec<FilterType>, video: bool) -> Vec<FilterType> {
    if !video || types.is_empty() {
        return types;
    }
    let at = types
        .iter()
        .position(|t| t.chain == FilterChain::Audio || t.group == "Other")
        .unwrap_or(types.len());
    types.insert(
        at,
        FilterType {
            kind: NEW_SHADER.to_owned(),
            chain: FilterChain::Video,
            group: "Effect packs",
            name: "Custom shader".to_owned(),
            hint: "Start from the shader library or write your own WGSL, with live compile. It becomes an effect pack any item can use.",
        },
    );
    types
}

/// Whether a type matches the dialog's search: its name, hint or group, in any case.
pub fn type_matches(t: &FilterType, search: &str) -> bool {
    let search = search.trim().to_lowercase();
    search.is_empty()
        || [t.name.as_str(), t.hint, t.group]
            .iter()
            .any(|s| s.to_lowercase().contains(&search))
}

/// How a filter's settings open from its row (F7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Opens {
    /// It has no settings.
    Nothing,
    /// In place, under its row: it has [`EASY_PARAMS`] settings or fewer.
    InPlace,
    /// In the Filters window.
    Dialog,
}

/// How the settings of a filter of this kind open. A custom shader's open the Filters
/// window, whatever their number, since its shader editor opens from there.
pub fn opens(kind: &KindDescriptor) -> Opens {
    if custom_shader::pack_of(&kind.kind_id).is_some() {
        return Opens::Dialog;
    }
    match kind.params.len() {
        0 => Opens::Nothing,
        n if n <= EASY_PARAMS => Opens::InPlace,
        _ => Opens::Dialog,
    }
}

/// What a row says about a filter's settings (F6).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Summary {
    /// Nothing: it has no settings, or its kind isn't described yet.
    Empty,
    /// A value, or "Label value · Label value", or "defaults".
    Text(String),
    /// The scene a scene-input filter uses, by name.
    Scene(String),
    /// A scene-input filter with no scene chosen.
    NoScene,
}

/// The number of decimals a number of this step shows: as many as the step has, and up
/// to two with no step.
fn decimals(step: Option<f64>) -> usize {
    match step {
        Some(step) if step > 0.0 && step < 1.0 => {
            let text = format!("{step}");
            text.split('.').nth(1).map_or(0, str::len).min(4)
        }
        Some(_) => 0,
        None => 2,
    }
}

/// A number as a summary shows it: rounded to its step's decimals, with a true minus
/// sign, then its unit (`%` and `°` attached, others after a space).
pub fn number_text(value: &Value, step: Option<f64>, integer: bool, unit: Option<&str>) -> String {
    let n = value.as_f64().unwrap_or_default();
    let text = if integer {
        format!("{}", n.round())
    } else {
        let d = decimals(step);
        let fixed = format!("{n:.d$}");
        if step.is_none() && fixed.contains('.') {
            fixed.trim_end_matches('0').trim_end_matches('.').to_owned()
        } else {
            fixed
        }
    };
    // `-0` reads as 0.
    let text = if text
        .trim_start_matches('-')
        .chars()
        .all(|c| c == '0' || c == '.')
    {
        text.trim_start_matches('-').to_owned()
    } else {
        text.replacen('-', "−", 1)
    };
    match unit {
        Some(u @ ("%" | "°")) => format!("{text}{u}"),
        Some(u) if !u.is_empty() => format!("{text} {u}"),
        _ => text,
    }
}

/// A numeric parameter's value as a summary shows it, or `None` for another type.
fn param_number(
    param: &jstream_control::protocol::ParamDescriptor,
    value: &Value,
) -> Option<String> {
    match &param.ty {
        ParamType::Int { step, unit, .. } => Some(number_text(
            value,
            step.map(|s| s as f64),
            true,
            unit.as_deref(),
        )),
        ParamType::Float { step, unit, .. } => {
            Some(number_text(value, *step, false, unit.as_deref()))
        }
        _ => None,
    }
}

/// The summary of a filter with these settings (F6): a scene-input filter's scene; a
/// filter whose one setting is a number, that value; otherwise up to two numbers changed
/// from their defaults, or "defaults".
pub fn summary(
    kind: &KindDescriptor,
    settings: &Settings,
    scene_name: impl Fn(&SceneId) -> Option<String>,
) -> Summary {
    if let Some(scene) = kind.params.iter().find(|p| p.ty == ParamType::Scene) {
        return match Reference::from_value(value_of(scene, settings)) {
            Some(Reference::Scene { scene_id }) => {
                Summary::Scene(scene_name(&scene_id).unwrap_or_else(|| scene_id.to_string()))
            }
            _ => Summary::NoScene,
        };
    }
    match kind.params.as_slice() {
        [] => Summary::Empty,
        [one] => match param_number(one, value_of(one, settings)) {
            Some(text) => Summary::Text(text),
            None => Summary::Text(changed_or_defaults(kind, settings)),
        },
        _ => Summary::Text(changed_or_defaults(kind, settings)),
    }
}

fn changed_or_defaults(kind: &KindDescriptor, settings: &Settings) -> String {
    let changed: Vec<String> = kind
        .params
        .iter()
        .filter(|p| *value_of(p, settings) != p.default)
        .filter_map(|p| {
            param_number(p, value_of(p, settings)).map(|text| format!("{} {text}", p.label))
        })
        .take(2)
        .collect();
    if changed.is_empty() {
        "defaults".to_owned()
    } else {
        changed.join(" · ")
    }
}

/// The scenes a scene-input filter on `source_id` may use (F8): every scene but the one
/// being edited and those that place the source, whose picture would then contain
/// itself. The engine refuses any other cycle.
pub fn scene_choices(
    collection: &Collection,
    editing: Option<&SceneId>,
    source_id: &SourceId,
) -> Vec<(SceneId, String)> {
    collection
        .listed_scenes()
        .filter(|s| Some(&s.scene_id) != editing)
        .filter(|s| !s.items.iter().any(|i| i.source_id == *source_id))
        .map(|s| (s.scene_id.clone(), s.name.clone()))
        .collect()
}

/// The chains a source has (ADR-0026): video unless its kind is audio-only, audio when
/// it has a mixer channel and isn't a nested scene.
pub fn chains_of(source: &SourceInfo) -> (bool, bool) {
    match &source.kind {
        SourceKind::Builtin { kind } => (has_picture(kind), source.audio.is_some()),
        SourceKind::Scene { .. } => (true, false),
        _ => (true, source.audio.is_some()),
    }
}

/// The type icon and name of a source, for the panel's header.
fn source_icon(source: &SourceInfo) -> &'static str {
    match &source.kind {
        SourceKind::Builtin { kind } => type_label(kind).map_or("image", |(_, icon)| icon),
        _ => "layers",
    }
}

/// Whether an output carries sound, and so has an audio chain: a stream and a recording
/// do, the virtual camera doesn't.
pub fn output_has_audio(kind: &OutputKind) -> bool {
    matches!(kind, OutputKind::Rtmp { .. } | OutputKind::Record { .. })
}

/// The chains `owner` shows, as (video, audio). A source's follow its kind
/// ([`chains_of`]); a scene has a video chain, and so does an item whose source has a
/// picture: its effects (ADR-0065). The program output and every output have a video
/// chain, and an audio chain unless the output has no sound (the virtual camera)
/// (ADR-0080).
pub fn owner_chains(collection: &Collection, owner: &FilterOwner) -> (bool, bool) {
    match owner {
        FilterOwner::Source { source_id } => collection
            .source(source_id)
            .map_or((false, false), chains_of),
        FilterOwner::Master => (true, true),
        FilterOwner::Output { output_id } => match collection.output(output_id) {
            Some(output) => (true, output_has_audio(&output.kind)),
            None => (false, false),
        },
        FilterOwner::Scene { .. } => (true, false),
        FilterOwner::Item { item_id } | FilterOwner::Keyframe { item_id, .. } => (
            collection
                .item(item_id)
                .and_then(|(_, item)| collection.source(&item.source_id))
                .is_some_and(|source| chains_of(source).0),
            false,
        ),
        _ => (false, false),
    }
}

/// What the panel and the dialogs call `owner`: a source's or a scene's name, an item's
/// source's name, "Program output" for the master stage, and an output's ID, as the
/// Outputs panel shows it.
pub fn owner_name(collection: &Collection, owner: &FilterOwner) -> String {
    match owner {
        FilterOwner::Source { source_id } => collection.source_name(source_id),
        FilterOwner::Master => "Program output".into(),
        FilterOwner::Output { output_id } => output_id.to_string(),
        FilterOwner::Scene { scene_id } => collection
            .scene(scene_id)
            .map_or_else(|| scene_id.to_string(), |s| s.name.clone()),
        FilterOwner::Item { item_id } | FilterOwner::Keyframe { item_id, .. } => {
            collection.item(item_id).map_or_else(
                || item_id.to_string(),
                |(_, item)| collection.source_name(&item.source_id),
            )
        }
        _ => String::new(),
    }
}

/// The note under the panel's title (F2): where `owner`'s chains apply.
pub fn owner_note(collection: &Collection, owner: &FilterOwner) -> &'static str {
    match owner {
        FilterOwner::Master => "Master chain: applies to everything leaving JStream.",
        FilterOwner::Output { .. } if owner_chains(collection, owner).1 => {
            "Only this output, after the program filters."
        }
        FilterOwner::Output { .. } => "Only this output, after the program filters. No sound.",
        FilterOwner::Scene { .. } => "Scene filters apply to the whole scene, top to bottom.",
        FilterOwner::Item { .. } => "Only this item, after its crop, top to bottom.",
        FilterOwner::Keyframe { .. } => {
            "Only this item in this keyframe, after its crop, top to bottom."
        }
        _ => "Applies everywhere this source appears, top to bottom.",
    }
}

/// The Add filter dialog's foot: where a filter added to `owner` applies.
fn owner_foot(owner: &FilterOwner) -> &'static str {
    match owner {
        FilterOwner::Master => "Applies to everything leaving JStream.",
        FilterOwner::Output { .. } => "Applies to this output only, after the program filters.",
        FilterOwner::Scene { .. } => "Applies to the whole scene.",
        FilterOwner::Item { .. } => "Applies to this item only, after its crop.",
        FilterOwner::Keyframe { .. } => "Applies to this item in this keyframe only.",
        _ => "Applies everywhere this source appears.",
    }
}

/// Whether a filter of `kind` would hold a reference the delete checks follow: a
/// setting that names a scene, a source or a bus. A master or output filter can't hold
/// one yet (ADR-0080), so the Add filter dialog won't add such a kind to those chains.
/// A file (an asset setting, such as Apply LUT's) is not one: any chain may name it.
pub fn refers(kind: &KindDescriptor) -> bool {
    kind.params.iter().any(|p| {
        matches!(
            p.ty,
            ParamType::Scene | ParamType::Source { .. } | ParamType::Bus
        )
    })
}

/// The Add filter dialog's note on what an output's first video filter costs (ADR-0080
/// §3), from its next start when it is `running`. A stream or a recording that
/// `encodes` gets its own GPU pass and encoder session, beside the `sessions` in use
/// now; a virtual camera, which opens no encoder session, only a GPU pass of its own.
pub fn first_video_cost(encodes: bool, sessions: u32, running: bool) -> String {
    let when = if running {
        " It takes effect the next time this output starts."
    } else {
        ""
    };
    if encodes {
        format!(
            "A video filter gives this output its own GPU pass and encoder session, even \
             while the filter is off. Encoder sessions in use now: {sessions}.{when}"
        )
    } else {
        format!(
            "A video filter gives the virtual camera its own GPU pass, even while the \
             filter is off; it opens no encoder session.{when}"
        )
    }
}

/// The Add filter dialog's subtitle for `owner`, which `name` names: "For “Backdrop”", or
/// for an item's effects "For this item of “Backdrop”", as its source is shared.
fn add_sub(owner: &FilterOwner, name: &str) -> String {
    match owner {
        FilterOwner::Item { .. } => format!("For this item of “{name}”"),
        FilterOwner::Keyframe { .. } => format!("For this item of “{name}” in this keyframe"),
        _ => format!("For “{name}”"),
    }
}

/// The panel header's icon for `owner`.
fn owner_icon(collection: &Collection, owner: &FilterOwner) -> &'static str {
    match owner {
        FilterOwner::Source { source_id } => {
            collection.source(source_id).map_or("image", source_icon)
        }
        FilterOwner::Master | FilterOwner::Output { .. } => "out",
        _ => "layers",
    }
}

/// The source a filter's settings form leaves out of its source choices: the owner's
/// own, and none (an ID no source has) for any other owner.
fn own_source(owner: &FilterOwner) -> SourceId {
    owner
        .source_id()
        .cloned()
        .unwrap_or_else(|| SourceId::new(""))
}

/// The owner of the chain `scene_id` shows (FL-06): the scene's own, or for a keyframe
/// scene its parent's, since a keyframe has no filters of its own (ADR-0065 §3).
pub fn scene_owner(collection: &Collection, scene_id: &SceneId) -> FilterOwner {
    let scene_id = collection
        .parent_of(scene_id)
        .map_or(scene_id, |parent| &parent.scene_id)
        .clone();
    FilterOwner::Scene { scene_id }
}

/// The owner of item `item_id`'s effects as scene `scene_id` shows it (FL-09): its own
/// ([`FilterOwner::Item`]), or in a keyframe scene that shows it the keyframe's
/// ([`FilterOwner::Keyframe`]), with whether the keyframe overrides them (ADR-0088).
/// `None` when the item has no picture, so no effects.
pub fn effects_owner(
    collection: &Collection,
    scene_id: Option<&SceneId>,
    item_id: &ItemId,
) -> Option<(FilterOwner, Option<bool>)> {
    let keyframe = scene_id.filter(|scene_id| {
        collection.is_keyframe(scene_id)
            && collection
                .chains(&FilterOwner::Keyframe {
                    scene_id: (*scene_id).clone(),
                    item_id: item_id.clone(),
                })
                .is_some()
    });
    let (owner, overridden) = match keyframe {
        Some(scene_id) => {
            let overridden = collection.scene(scene_id).is_some_and(|scene| {
                scene
                    .overrides
                    .iter()
                    .any(|o| &o.item_id == item_id && o.effects.is_some())
            });
            (
                FilterOwner::Keyframe {
                    scene_id: scene_id.clone(),
                    item_id: item_id.clone(),
                },
                Some(overridden),
            )
        }
        None => (
            FilterOwner::Item {
                item_id: item_id.clone(),
            },
            None,
        ),
    };
    owner_chains(collection, &owner)
        .0
        .then_some((owner, overridden))
}

/// Whether `scene_id`'s picture holds `inner`'s: it is `inner`, a keyframe of a scene that
/// holds it, or it places a nested scene that does.
fn holds_scene(collection: &Collection, scene_id: &SceneId, inner: &SceneId) -> bool {
    fn walk(c: &Collection, at: &SceneId, inner: &SceneId, seen: &mut HashSet<SceneId>) -> bool {
        if at == inner {
            return true;
        }
        if !seen.insert(at.clone()) {
            return false;
        }
        let Some(scene) = c.scene(at) else {
            return false;
        };
        if let Some(parent) = &scene.variant_of
            && walk(c, parent, inner, seen)
        {
            return true;
        }
        scene.items.iter().any(|item| {
            matches!(
                c.source(&item.source_id).map(|s| &s.kind),
                Some(SourceKind::Scene { scene_id }) if walk(c, scene_id, inner, seen)
            )
        })
    }
    walk(collection, scene_id, inner, &mut HashSet::new())
}

/// The scenes a scene-input filter on `owner` may use (F8). For a scene's chain, every
/// scene whose picture doesn't hold the scene itself; for an item's effects, every scene
/// whose picture doesn't hold the item's scene, since the reference is an edge from that
/// scene (ADR-0065 §3), and for its effects in a keyframe every scene whose picture
/// doesn't hold the keyframe (ADR-0088); for any other owner, [`scene_choices`]'.
pub fn owner_scene_choices(
    collection: &Collection,
    owner: &FilterOwner,
    editing: Option<&SceneId>,
) -> Vec<(SceneId, String)> {
    match owner {
        FilterOwner::Scene { scene_id } => collection
            .listed_scenes()
            .filter(|s| !holds_scene(collection, &s.scene_id, scene_id))
            .map(|s| (s.scene_id.clone(), s.name.clone()))
            .collect(),
        FilterOwner::Item { item_id } => {
            let Some((home, _)) = collection.item(item_id) else {
                return Vec::new();
            };
            collection
                .listed_scenes()
                .filter(|s| !holds_scene(collection, &s.scene_id, &home.scene_id))
                .map(|s| (s.scene_id.clone(), s.name.clone()))
                .collect()
        }
        FilterOwner::Keyframe { scene_id, .. } => collection
            .listed_scenes()
            .filter(|s| !holds_scene(collection, &s.scene_id, scene_id))
            .map(|s| (s.scene_id.clone(), s.name.clone()))
            .collect(),
        _ => scene_choices(collection, editing, &own_source(owner)),
    }
}

/// Shows `owner`'s chains in the Filters panel, as a scene's Edit filters… does.
pub fn show_filters(dialogs: Option<FilterDialogs>, dock: Option<DockState>, owner: FilterOwner) {
    if let Some(dialogs) = dialogs {
        dialogs.pick(owner);
    }
    if let Some(dock) = dock {
        dock.0.update(|d| d.show(PanelId::Filters));
    }
}

/// A filter of an owner, by its ID.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Target {
    /// The chain's owner.
    pub owner: FilterOwner,
    /// The filter.
    pub filter_id: FilterId,
}

/// The filter dialogs' state as context: the owner the Add filter dialog adds to, the
/// owner and filter the Filters window opens on, a filter just added, which its row opens in
/// place, and the owner an FX button picked for the Filters panel.
#[derive(Clone, Copy)]
pub struct FilterDialogs {
    add: RwSignal<Option<FilterOwner>>,
    /// The Filters window's owner and the filter it opens on, while it is open.
    edit: RwSignal<Option<(FilterOwner, Option<FilterId>)>>,
    fresh: RwSignal<Option<FilterId>>,
    picked: RwSignal<Option<FilterOwner>>,
    /// The revision of the batch that added the filter the Filters window opened on,
    /// when it opened right after that add.
    added_at: RwSignal<Option<Rev>>,
    /// The row an in-place click last landed on, and when (the event's `timeStamp`), so
    /// a double-click opens that row's settings even when the first click folded its
    /// editor and the panel scrolled another element under the pointer (#984).
    clicked: StoredValue<Option<(Target, f64)>>,
    /// While the Filters window is open: the window's number and every filter edit sent
    /// from it (its rows, its pane and the Add filter dialog over it), so Cancel can put
    /// each back.
    log: StoredValue<Option<(u64, Vec<Edit>)>>,
    /// A filter the Add filter dialog added while the window was open, and the revision
    /// of its batch: the window selects it, keeping what it changed before.
    landed: RwSignal<Option<(FilterId, Rev)>>,
    /// A custom shader just added: its pane opens the shader editor when it shows.
    shader: RwSignal<Option<FilterId>>,
}

/// How long after a row's first click a double-click still opens that row's settings:
/// longer than any platform's double-click interval.
pub const DOUBLE_CLICK_MS: f64 = 800.0;

/// The filter a double-click at `at` opens: the row whose first click came at most
/// [`DOUBLE_CLICK_MS`] before it, wherever the pointer is now (#984).
pub fn double_click_target(clicked: Option<&(Target, f64)>, at: f64) -> Option<&Target> {
    clicked
        .filter(|(_, when)| at >= *when && at - when <= DOUBLE_CLICK_MS)
        .map(|(target, _)| target)
}

impl FilterDialogs {
    /// Both dialogs closed, and nothing picked.
    pub fn new() -> FilterDialogs {
        FilterDialogs {
            add: RwSignal::new(None),
            edit: RwSignal::new(None),
            fresh: RwSignal::new(None),
            picked: RwSignal::new(None),
            added_at: RwSignal::new(None),
            clicked: StoredValue::new(None),
            log: StoredValue::new(None),
            landed: RwSignal::new(None),
            shader: RwSignal::new(None),
        }
    }

    /// Notes filter edits just sent, while the Filters window is open.
    fn sent(&self, edits: &[Edit]) {
        self.log.update_value(|log| {
            if let Some((_, log)) = log {
                log.extend(edits.iter().filter(|e| is_filter_edit(e)).cloned());
            }
        });
    }

    /// Whether the open Filters window has sent `param` of `target`.
    fn sent_param(&self, target: &Target, param: &str) -> bool {
        self.log.with_value(|log| {
            log.as_ref().is_some_and(|(_, log)| {
                log.iter().any(|e| {
                    matches!(e, Edit::FilterSetSettings { owner, filter_id, patch }
                        if *owner == target.owner && *filter_id == target.filter_id
                            && patch.get(param).is_some())
                })
            })
        })
    }

    /// Forgets the row a click landed on when a first click lands anywhere else in the
    /// panel (an editor's field, Add filter), so a double-click there opens nothing. The
    /// row's own click reaches the panel too, with the time it recorded.
    fn click_elsewhere(&self, event: &leptos::ev::MouseEvent) {
        let at = event.time_stamp();
        if event.detail() == 1
            && self
                .clicked
                .with_value(|c| c.as_ref().is_some_and(|(_, when)| *when != at))
        {
            self.clicked.set_value(None);
        }
    }

    /// Opens the Filters window on the row an in-place click landed on just
    /// before a double-click at `at`, if one did ([`double_click_target`]).
    fn open_double_clicked(&self, at: f64) {
        let target = self
            .clicked
            .with_value(|c| double_click_target(c.as_ref(), at).cloned());
        if let Some(target) = target {
            self.clicked.set_value(None);
            self.edit(target.owner, target.filter_id);
        }
    }

    /// Opens the Add filter dialog for `owner`'s chains.
    pub fn add(&self, owner: FilterOwner) {
        self.add.set(Some(owner));
    }

    /// Opens the Filters window on a filter.
    pub fn edit(&self, owner: FilterOwner, filter_id: FilterId) {
        self.added_at.set(None);
        self.edit.set(Some((owner, Some(filter_id))));
    }

    /// Opens the Filters window on `owner`'s chains, with their first filter selected.
    pub fn open(&self, owner: FilterOwner) {
        self.added_at.set(None);
        self.edit.set(Some((owner, None)));
    }

    /// Opens the Filters window on a filter just added by the batch that made revision
    /// `rev`, which the collection may not hold yet.
    fn edit_added(&self, owner: FilterOwner, filter_id: FilterId, rev: Rev) {
        self.added_at.set(Some(rev));
        self.edit.set(Some((owner, Some(filter_id))));
    }

    /// Has the Filters panel show `owner`'s chains (the program output's or an
    /// output's, from its FX button, or a scene's, from its Edit filters…) until another
    /// item or scene is selected or [`unpick`] runs.
    ///
    /// [`unpick`]: FilterDialogs::unpick
    pub fn pick(&self, owner: FilterOwner) {
        self.picked.set(Some(owner));
    }

    /// Has the Filters panel show the selection's chains again: the selected item's
    /// source's, or with no item the selected scene's.
    pub fn unpick(&self) {
        self.picked.set(None);
    }

    /// The owner an FX button picked, read reactively.
    pub fn picked(&self) -> Option<FilterOwner> {
        self.picked.get()
    }
}

impl Default for FilterDialogs {
    fn default() -> FilterDialogs {
        FilterDialogs::new()
    }
}

/// An owner's filter, and the chain it is on, read reactively.
fn filter_of(studio: Studio, target: &Target) -> Option<(FilterChain, FilterInfo)> {
    studio.collection.with(|c| {
        let chains = c.as_ref()?.chains(&target.owner)?;
        [FilterChain::Video, FilterChain::Audio]
            .into_iter()
            .find_map(|chain| {
                chains
                    .chain(chain)
                    .iter()
                    .find(|f| f.filter_id == target.filter_id)
                    .map(|f| (chain, f.clone()))
            })
    })
}

/// The edits that move filter `filter`, at `index` of `owner`'s `chain`, to `kind`: it
/// goes, and a filter `new_id` of that kind takes its place, on or off as it was, with
/// its settings carried through `renames` (each old ID's value moves to its new ID,
/// unless that ID has one) and fitted to `kind` ([`fit_settings`]). The engine refuses
/// a key the new kind doesn't declare, and doesn't apply an effect's renames itself
/// yet. Save as pack… sends them for a custom shader (#1295).
pub fn move_to_kind(
    owner: &FilterOwner,
    chain: FilterChain,
    index: usize,
    filter: &FilterInfo,
    new_id: FilterId,
    kind: &KindDescriptor,
    renames: &[(String, String)],
) -> Vec<Edit> {
    let mut carried = filter.settings.clone();
    for (old, new) in renames {
        if !carried.0.contains_key(new)
            && let Some(value) = carried.0.remove(old)
        {
            carried.0.insert(new.clone(), value);
        }
    }
    vec![
        Edit::FilterRemove {
            owner: owner.clone(),
            filter_id: filter.filter_id.clone(),
        },
        Edit::FilterAdd {
            owner: owner.clone(),
            chain,
            filter_id: new_id,
            kind: kind.kind_id.clone(),
            settings: fit_settings(kind, &carried),
            enabled: (!filter.enabled).then_some(false),
            index: u32::try_from(index).ok(),
        },
    ]
}

/// Reads the descriptor of each kind in `kinds` not yet read, once each: the mock
/// engine and an engine without a kind describe none, and a refusal isn't news.
fn describe_all(
    studio: Studio,
    session: SessionContext,
    kinds: Vec<String>,
    tried: StoredValue<HashSet<String>>,
) {
    let Some(s) = session.get() else {
        return;
    };
    for kind in kinds {
        let fresh = tried
            .try_update_value(|t| t.insert(kind.clone()))
            .unwrap_or(false);
        let known = studio.descriptors.with_untracked(|d| d.contains_key(&kind));
        if fresh && !known {
            let s = s.clone();
            spawn_local(async move {
                let _ = studio.descriptor(&s, &kind).await;
            });
        }
    }
}

/// The Filters panel (spec-panels.md 5): the chains an FX button or a scene's Edit
/// filters… picked (FL-07, FL-06), else the selected item's source's with the item's own
/// effects under them (FL-09), else the selected scene's (FL-06).
#[component]
pub fn Filters() -> impl IntoView {
    let studio = expect_context::<Studio>();
    let dialogs = expect_context::<FilterDialogs>();
    let session = expect_context::<SessionContext>();
    let selected = Memo::new(move |_| studio.selection.with(|s| (s.scene.clone(), s.item.clone())));
    // Selecting another item or scene shows its chains again.
    Effect::new(move |before: Option<(Option<SceneId>, Option<ItemId>)>| {
        let now = selected.get();
        if before.is_some_and(|before| before != now) {
            dialogs.unpick();
        }
        now
    });
    // The owner shown, with its header: icon, name and note.
    let shown = Memo::new(move |_| {
        let picked = dialogs.picked();
        let (scene, item) = selected.get();
        studio.collection.with(|c| {
            let c = c.as_ref()?;
            let owner = match picked.filter(|p| c.chains(p).is_some()) {
                Some(owner) => owner,
                None => match item.as_ref().and_then(|item| c.item(item)) {
                    Some((_, item)) => {
                        c.source(&item.source_id)?;
                        FilterOwner::Source {
                            source_id: item.source_id.clone(),
                        }
                    }
                    None => {
                        let owner = scene_owner(c, scene.as_ref()?);
                        c.chains(&owner)?;
                        owner
                    }
                },
            };
            let head = (
                owner_icon(c, &owner),
                owner_name(c, &owner),
                owner_note(c, &owner),
            );
            Some((owner_chains(c, &owner), head, owner))
        })
    });
    let chains =
        Memo::new(move |_| shown.with(|s| s.as_ref().map(|(chains, _, o)| (o.clone(), *chains))));
    // The selected item's own filters (ADR-0065), beside its source's, while the panel
    // shows that source's and the item has a picture: in a keyframe scene, as the
    // keyframe shows them, with whether it overrides them (ADR-0088).
    let effects = Memo::new(move |_| {
        let source = shown.with(|s| matches!(s, Some((_, _, FilterOwner::Source { .. }))));
        let (scene, item) = selected.get();
        let item = item?;
        let effects = studio.collection.with(|c| {
            c.as_ref()
                .and_then(|c| effects_owner(c, scene.as_ref(), &item))
        });
        effects.filter(|_| source)
    });
    // Which list a "Source | This item" segmented control shows (C14): it stays on the
    // item's filters from one item to the next, and an item without them shows its
    // source's.
    let item_scope = RwSignal::new(false);
    let on_item = Memo::new(move |_| item_scope.get() && effects.with(Option::is_some));
    // The owner the list shows, which the header describes and the window opens on.
    let active = Memo::new(move |_| {
        if on_item.get() {
            effects.with(|e| e.as_ref().map(|(owner, _)| owner.clone()))
        } else {
            shown.with(|s| s.as_ref().map(|(_, _, owner)| owner.clone()))
        }
    });
    let count = move |owner: Option<FilterOwner>| {
        studio.collection.with(|c| {
            c.as_ref()
                .zip(owner)
                .and_then(|(c, owner)| c.chains(&owner).map(|ch| ch.video.len() + ch.audio.len()))
                .unwrap_or(0)
        })
    };
    let scope = move |item: bool, label: &'static str| {
        let on = move || on_item.get() == item;
        let n = move || {
            count(if item {
                effects.with(|e| e.as_ref().map(|(owner, _)| owner.clone()))
            } else {
                shown.with(|s| s.as_ref().map(|(_, _, owner)| owner.clone()))
            })
        };
        view! {
            <button
                type="button"
                role="tab"
                aria-selected=move || on().to_string()
                class:on=on
                on:click=move |_| item_scope.set(item)
            >
                {label}
                <span class="count">{n}</span>
            </button>
        }
    };
    view! {
        <section
            class="panel filters-panel"
            on:click=move |event: leptos::ev::MouseEvent| dialogs.click_elsewhere(&event)
            on:dblclick=move |event: leptos::ev::MouseEvent| dialogs.open_double_clicked(event.time_stamp())
        >
            {move || match shown.with(|s| s.as_ref().map(|(_, head, _)| head.clone())) {
                None => view! {
                    <div class="filters-head">
                        <Icon name="layers" size=18 />
                        <div class="filters-titles">
                            <span class="filters-title">"Nothing selected"</span>
                        </div>
                    </div>
                    <p class="placeholder">"Select a source or a scene."</p>
                }
                .into_any(),
                Some((icon, name, _)) => {
                    // Where the list shown applies.
                    let note = move || {
                        studio.collection.with(|c| {
                            c.as_ref()
                                .zip(active.get())
                                .map(|(c, owner)| owner_note(c, &owner))
                                .unwrap_or_default()
                        })
                    };
                    // The quick view links to the Filters window, which has the room.
                    let open = move |_| {
                        if let Some(owner) = active.get_untracked() {
                            dialogs.open(owner);
                        }
                    };
                    view! {
                        <div class="filters-head">
                            <Icon name=icon size=18 />
                            <div class="filters-titles">
                                <span class="filters-title">{name}</span>
                                <span class="filters-note">{note}</span>
                            </div>
                            <button
                                type="button"
                                class="filters-open"
                                title="Open the Filters window"
                                aria-label="Open the Filters window"
                                on:click=open
                            >
                                <Icon name="sliders" size=15 />
                            </button>
                        </div>
                    }
                    .into_any()
                }
            }}
            <Show when=move || effects.with(Option::is_some)>
                <div class="segmented full filters-panel-scopes" role="tablist" aria-label="Filters of">
                    {scope(false, "Source")}
                    {scope(true, "This item")}
                </div>
            </Show>
            {move || {
                (!on_item.get()).then(|| chains.get()).flatten().map(|(owner, (video, audio))| {
                    let add = {
                        let owner = owner.clone();
                        move |_| dialogs.add(owner.clone())
                    };
                    view! {
                        <Chains owner=owner video=video audio=audio in_place=true />
                        {(video || audio).then(|| view! {
                            <button type="button" class="filters-add" on:click=add>"+ Add filter…"</button>
                        })}
                    }
                })
            }}
            {move || {
                on_item.get().then(|| effects.get()).flatten().map(|(owner, overridden)| {
                    let add = {
                        let owner = owner.clone();
                        move |_| dialogs.add(owner.clone())
                    };
                    // In a keyframe: whether it follows the item's own filters, and a
                    // button that follows them again.
                    let follow = overridden.map(|overridden| {
                        let owner = owner.clone();
                        let follow = move |_| {
                            let FilterOwner::Keyframe { scene_id, item_id } = owner.clone() else {
                                return;
                            };
                            if let Some(s) = session.get() {
                                studio.apply(
                                    &s,
                                    vec![Edit::ItemClearOverride {
                                        scene_id,
                                        item_id,
                                        field: OverrideField::Effects,
                                    }],
                                );
                            }
                        };
                        if overridden {
                            view! {
                                <p class="filters-keyframe">
                                    "This keyframe has its own filters for this item. "
                                    <button type="button" class="filters-follow" on:click=follow>
                                        "Follow the item"
                                    </button>
                                </p>
                            }
                            .into_any()
                        } else {
                            view! {
                                <p class="filters-keyframe">
                                    "Follows the item’s own filters. A change here gives this keyframe its own."
                                </p>
                            }
                            .into_any()
                        }
                    });
                    view! {
                        <div class="filters-effects">
                            {follow}
                            <Chains owner=owner.clone() video=true audio=false in_place=true />
                            <button type="button" class="filters-add" on:click=add>"+ Add filter…"</button>
                        </div>
                    }
                })
            }}
        </section>
    }
}

/// An owner's chains: a section per chain with its count and rows, each change sent at
/// once. With `in_place` (the Filters panel) a filter with few settings opens under its
/// row and a click opens the settings; in the Properties dialog a double-click does.
#[component]
pub fn Chains(
    /// The chains' owner.
    owner: FilterOwner,
    /// Whether it has a video chain.
    video: bool,
    /// Whether it has an audio chain.
    audio: bool,
    /// Whether rows open their settings in place.
    #[prop(optional)]
    in_place: bool,
    /// In the Filters window: the selected filter, which a click on a row picks.
    #[prop(optional)]
    pick: Option<RwSignal<Option<FilterId>>>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let dialogs = expect_context::<FilterDialogs>();
    let chains = {
        let owner = owner.clone();
        Memo::new(move |_| {
            studio.collection.with(|c| {
                c.as_ref()
                    .and_then(|c| c.chains(&owner))
                    .map(Cow::into_owned)
                    .unwrap_or_default()
            })
        })
    };
    let tried = StoredValue::new(HashSet::<String>::new());
    Effect::new(move |_| {
        let kinds: HashSet<String> = chains.with(|c| {
            c.video
                .iter()
                .chain(&c.audio)
                .map(|f| f.kind.clone())
                .collect()
        });
        describe_all(studio, session, kinds.into_iter().collect(), tried);
    });
    // The filter open in place, and a just-added one, which opens once it shows.
    let expanded = RwSignal::new(None::<FilterId>);
    if in_place {
        Effect::new(move |_| {
            let Some(fresh) = dialogs.fresh.get() else {
                return;
            };
            let here =
                chains.with(|c| c.video.iter().chain(&c.audio).any(|f| f.filter_id == fresh));
            if here {
                expanded.set(Some(fresh));
                dialogs.fresh.set(None);
            }
        });
    }
    let reorder = Reorder::new();
    let drop = {
        let owner = owner.clone();
        move |moved: String, target: String, side: Side| {
            let (moved, target) = (FilterId::new(moved), FilterId::new(target));
            let index = chains.with_untracked(|c| {
                [&c.video, &c.audio].into_iter().find_map(|chain| {
                    let order: Vec<&FilterId> = chain.iter().map(|f| &f.filter_id).collect();
                    dropped_at(&order, &&moved, &&target, side)
                })
            });
            if let (Some(index), Some(s)) = (index, session.get()) {
                let edits = vec![Edit::FilterReorder {
                    owner: owner.clone(),
                    filter_id: moved,
                    index,
                }];
                dialogs.sent(&edits);
                studio.apply(&s, edits);
            }
        }
    };
    let owner_of_space = owner.clone();
    let effects = matches!(
        owner,
        FilterOwner::Item { .. } | FilterOwner::Keyframe { .. }
    );
    let chain = move |which: FilterChain| {
        let (title, icon, empty) = chain_head(effects, which);
        let list = Memo::new(move |_| chains.with(|c| c.chain(which).to_vec()));
        let count = move || count_text(list.with(Vec::len));
        let owner = owner.clone();
        let drop = drop.clone();
        view! {
            <div class="filter-chain" data-chain=which.as_str()>
                <div class="filter-chain-head">
                    <Icon name=icon size=14 />
                    <span class="filter-chain-title">{title}</span>
                    <span class="filter-chain-count">{count}</span>
                </div>
                <Show
                    when=move || list.with(|l| !l.is_empty())
                    fallback=move || view! { <p class="filter-empty">{empty}</p> }
                >
                    <ul
                        class="filter-rows"
                        aria-label=if effects { "Item filters".to_owned() } else { format!("{title} filters") }
                        class:reordering=move || reorder.dragged.with(Option::is_some)
                        on:pointermove=move |event| reorder.moved(&event)
                        on:pointerup={
                            let drop = drop.clone();
                            move |_| reorder.up(drop.clone())
                        }
                        on:pointercancel=move |_| reorder.cancel()
                    >
                        <For
                            each=move || list.get()
                            key=|f| (f.filter_id.clone(), f.enabled, f.kind.clone())
                            children={
                                let owner = owner.clone();
                                move |f: FilterInfo| view! {
                                    <Row
                                        owner=owner.clone()
                                        filter=f
                                        in_place=in_place
                                        expanded=expanded
                                        reorder=reorder
                                        pick=pick
                                    />
                                }
                            }
                        />
                    </ul>
                </Show>
            </div>
        }
    };
    let space = match &owner_of_space {
        // Not under a keyframe's effects: the space belongs to the item in every scene
        // (ADR-0106), where the panel says a keyframe's effects are its own.
        FilterOwner::Item { item_id } if video => {
            Some(view! { <EffectsSpaceCheck item_id=item_id.clone() /> })
        }
        _ => None,
    };
    view! {
        <div class="filter-chains" class:in-place=in_place>
            {video.then(|| chain(FilterChain::Video))}
            {audio.then(|| chain(FilterChain::Audio))}
            {space}
        </div>
    }
}

/// An item's "Over the canvas" toggle row under its own filters (ADR-0106, C14): on,
/// they run after the item is placed, so a mask lines up with the canvas however the
/// item is moved or flipped; off, they run over its box and move with it. It applies
/// at once, so it is a switch (UI-DESIGN › Controls).
#[component]
fn EffectsSpaceCheck(item_id: ItemId) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let dialogs = expect_context::<FilterDialogs>();
    let canvas = {
        let item_id = item_id.clone();
        Memo::new(move |_| {
            studio.collection.with(|c| {
                c.as_ref()
                    .and_then(|c| c.item(&item_id))
                    .is_some_and(|(_, item)| item.effects_space == EffectsSpace::Canvas)
            })
        })
    };
    let toggle = move |_| {
        let space = if canvas.get_untracked() {
            EffectsSpace::Box
        } else {
            EffectsSpace::Canvas
        };
        if let Some(s) = session.get() {
            let edits = vec![Edit::ItemSetEffectsSpace {
                item_id: item_id.clone(),
                space,
            }];
            dialogs.sent(&edits);
            studio.apply(&s, edits);
        }
    };
    view! {
        <div class="toggle-row effects-space" title="Run the item’s filters after it is placed, over the canvas, so a mask lines up with the canvas however the item is moved or flipped">
            <span class="toggle-row-label">"Over the canvas"</span>
            <button
                type="button"
                role="switch"
                class="switch"
                class:on=move || canvas.get()
                aria-label="Over the canvas"
                aria-checked=move || canvas.get().to_string()
                on:click=toggle
            >
                <span class="switch-knob"></span>
            </button>
        </div>
    }
}

/// A chain's heading, icon and empty text: an item's own chain (ADR-0065) is "Video",
/// with "No item filters." when empty, and any other owner's chains "Video" and "Audio".
fn chain_head(effects: bool, which: FilterChain) -> (&'static str, &'static str, &'static str) {
    match (effects, which) {
        (true, _) => ("Video", "monitor", "No item filters."),
        (false, FilterChain::Video) => ("Video", "monitor", "No video filters."),
        (false, FilterChain::Audio) => ("Audio", "speaker", "No audio filters."),
    }
}

/// A chain's count: "1 filter" or "N filters".
fn count_text(n: usize) -> String {
    if n == 1 {
        "1 filter".to_owned()
    } else {
        format!("{n} filters")
    }
}

/// One filter's row (F5), and its settings under it while open in place (F8).
#[component]
fn Row(
    owner: FilterOwner,
    filter: FilterInfo,
    in_place: bool,
    expanded: RwSignal<Option<FilterId>>,
    reorder: Reorder,
    pick: Option<RwSignal<Option<FilterId>>>,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let dialogs = expect_context::<FilterDialogs>();
    let name = studio
        .kinds
        .with_untracked(|k| filter_name(k.as_deref().unwrap_or_default(), &filter.kind));
    let filter_id = filter.filter_id.clone();
    let enabled = filter.enabled;
    let target = Target {
        owner: owner.clone(),
        filter_id: filter_id.clone(),
    };
    let descriptor = {
        let kind = filter.kind.clone();
        Memo::new(move |_| studio.descriptors.with(|d| d.get(&kind).cloned()))
    };
    let settings = {
        let target = target.clone();
        Signal::derive(move || {
            filter_of(studio, &target)
                .map(|(_, f)| f.settings)
                .unwrap_or_default()
        })
    };
    let summary = Memo::new(move |_| {
        let Some(kind) = descriptor.get() else {
            return Summary::Empty;
        };
        settings.with(|s| {
            summary(&kind, s, |id| {
                studio
                    .collection
                    .with(|c| c.as_ref().and_then(|c| c.scene(id)).map(|s| s.name.clone()))
            })
        })
    });
    let how = move || descriptor.with(|d| d.as_ref().map_or(Opens::Nothing, opens));
    let held = {
        let kind = filter.kind.clone();
        Memo::new(move |_| {
            studio
                .kinds
                .with(|k| quarantined(k.as_deref().unwrap_or_default(), &kind))
        })
    };
    let reenable = {
        let kind = filter.kind.clone();
        move |event: leptos::ev::MouseEvent| {
            event.stop_propagation();
            if let Some(s) = session.get() {
                studio.enable_effect(&s, kind.clone());
            }
        }
    };
    // A file the filter reads that failed to load (protocol 0.205): the filter passes
    // its input through, so its row says so and why.
    let file_failed = Memo::new(move |_| {
        settings.with(|s| {
            studio
                .filter_assets
                .with(|assets| failed_file(s, assets).map(str::to_owned))
        })
    });
    let failed_view = move || {
        file_failed.get().map(|error| {
            view! {
                <span class="badge filter-file-failed" title=error.clone() role="status">
                    "File failed"
                </span>
            }
        })
    };
    let reenable_label = format!("Re-enable {name}");
    let held_view = move || {
        held.get().then(|| {
            view! {
                <span
                    class="badge quarantined"
                    title="Bypassed: a GPU device loss was blamed on this effect"
                >
                    "quarantined"
                </span>
                <button
                    type="button"
                    class="filter-reenable"
                    aria-label=reenable_label.clone()
                    on:click=reenable.clone()
                    on:dblclick=|event| event.stop_propagation()
                >
                    "Re-enable"
                </button>
            }
        })
    };
    let send = move |edit: Edit| {
        if let Some(s) = session.get() {
            let edits = vec![edit];
            dialogs.sent(&edits);
            studio.apply(&s, edits);
        }
    };
    let toggle = {
        let owner = owner.clone();
        let filter_id = filter_id.clone();
        move |event: leptos::ev::MouseEvent| {
            event.stop_propagation();
            send(Edit::FilterSetEnabled {
                owner: owner.clone(),
                filter_id: filter_id.clone(),
                enabled: !enabled,
            });
        }
    };
    let remove = {
        let owner = owner.clone();
        let filter_id = filter_id.clone();
        move |event: leptos::ev::MouseEvent| {
            event.stop_propagation();
            send(Edit::FilterRemove {
                owner: owner.clone(),
                filter_id: filter_id.clone(),
            });
        }
    };
    let open_dialog = {
        let target = target.clone();
        move || dialogs.edit(target.owner.clone(), target.filter_id.clone())
    };
    let is_open = {
        let filter_id = filter_id.clone();
        move || in_place && expanded.with(|e| e.as_ref() == Some(&filter_id))
    };
    let on_click = {
        let filter_id = filter_id.clone();
        let open_dialog = open_dialog.clone();
        let target = target.clone();
        move |event: leptos::ev::MouseEvent| {
            // In the Filters window a click selects the row, whose settings show beside.
            if let Some(pick) = pick {
                pick.set(Some(filter_id.clone()));
                return;
            }
            if !in_place {
                return;
            }
            // A double-click's second click does nothing: its first already toggled
            // this row, and the panel may have scrolled another row under it (#984).
            if event.detail() > 1 {
                return;
            }
            dialogs
                .clicked
                .set_value(Some((target.clone(), event.time_stamp())));
            match how() {
                Opens::InPlace => expanded.update(|e| {
                    *e = if e.as_ref() == Some(&filter_id) {
                        None
                    } else {
                        Some(filter_id.clone())
                    };
                }),
                Opens::Dialog => open_dialog(),
                Opens::Nothing => {}
            }
        }
    };
    // In place, the panel opens the double-clicked row's settings, as the first click
    // can move it from under the pointer (#984); in a dialog the row opens its own.
    let on_dblclick = {
        let open_dialog = open_dialog.clone();
        move |event: leptos::ev::MouseEvent| {
            if !in_place {
                event.stop_propagation();
                if pick.is_none() {
                    open_dialog();
                }
            }
        }
    };
    let title = move || match (in_place, how()) {
        _ if pick.is_some() => "Click for its settings · drag to reorder",
        (true, Opens::InPlace) => "Click to adjust here · double-click for the Filters window",
        (true, Opens::Dialog) => "Click to open its settings",
        _ => "Double-click for its settings · drag to reorder",
    };
    let chosen = {
        let filter_id = filter_id.clone();
        move || pick.is_some_and(|p| p.with(|p| p.as_ref() == Some(&filter_id)))
    };
    let caret = {
        let is_open = is_open.clone();
        move || match (in_place, how()) {
            (true, Opens::InPlace) => Some(if is_open() { "▾" } else { "▸" }),
            (true, Opens::Dialog) => Some("⤢"),
            _ => None,
        }
    };
    let key = filter_id.to_string();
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
        move |event: leptos::ev::PointerEvent| reorder.down(&key, &event)
    };
    let eye = if enabled {
        format!("Turn off {name}")
    } else {
        format!("Turn on {name}")
    };
    let remove_label = format!("Remove {name}");
    let summary_view = move || match summary.get() {
        Summary::Empty => ().into_any(),
        Summary::Text(text) => view! { <span class="filter-summary">{text}</span> }.into_any(),
        Summary::Scene(scene) => {
            view! { <span class="filter-summary scene">{scene}</span> }.into_any()
        }
        Summary::NoScene => {
            view! { <span class="filter-summary no-scene">"no scene"</span> }.into_any()
        }
    };
    let editor = {
        let is_open = is_open.clone();
        let owner = owner.clone();
        let filter_id = filter_id.clone();
        move || {
            if !is_open() {
                return None;
            }
            let kind = descriptor.get()?;
            Some(view! {
                <Editor
                    kind=kind
                    owner=owner.clone()
                    filter_id=filter_id.clone()
                    settings=settings
                />
            })
        }
    };
    view! {
        <li
            class="filter"
            class:off=!enabled
            class:quarantined=move || held.get()
            class:open=is_open
            class:selected=chosen.clone()
            aria-current=move || chosen().then_some("true")
            class:drop-before=drop_side(Side::Before)
            class:drop-after=drop_side(Side::After)
            class:dragging=dragging
            data-tree-id=key
        >
            <div
                class="filter-row"
                title=title
                on:pointerdown=press
                on:click=on_click
                on:dblclick=on_dblclick
            >
                <button
                    type="button"
                    class="filter-eye"
                    aria-label=eye
                    aria-pressed=enabled.to_string()
                    on:click=toggle
                    on:dblclick=|event| event.stop_propagation()
                >
                    <Icon name=if enabled { "eye" } else { "eye-off" } size=14 />
                </button>
                {if pick.is_some() {
                    let chosen = chosen.clone();
                    // Picked from the keyboard too: Enter or Space presses the name, whose
                    // click reaches the row's.
                    view! {
                        <button
                            type="button"
                            class="filter-name filter-pick"
                            aria-pressed=move || chosen().to_string()
                        >
                            {name.clone()}
                        </button>
                    }
                    .into_any()
                } else {
                    view! { <span class="filter-name">{name.clone()}</span> }.into_any()
                }}
                {held_view}
                {failed_view}
                {summary_view}
                {move || caret().map(|c| view! { <span class="filter-caret" aria-hidden="true">{c}</span> })}
                <button
                    type="button"
                    class="hov filter-remove"
                    title="Remove"
                    aria-label=remove_label
                    on:click=remove
                    on:dblclick=|event| event.stop_propagation()
                >
                    "×"
                </button>
            </div>
            {editor}
        </li>
    }
}

/// Why a file `settings` names failed to load, from the engine's `filter.assets`
/// (protocol 0.205): `None` when every file it reads loaded, is loading or none is named.
pub(crate) fn failed_file<'a>(
    settings: &Settings,
    assets: &'a [jstream_control::protocol::FilterAsset],
) -> Option<&'a str> {
    settings.0.values().find_map(|value| {
        let Some(Reference::Asset { root, path }) = Reference::from_value(value) else {
            return None;
        };
        assets
            .iter()
            .find(|asset| asset.root == root && asset.path == path)
            .and_then(|asset| asset.error.as_deref())
    })
}

/// A filter's settings, sent one at a time as `filter.set_settings` patches, with each
/// refusal under its field, or in the problem bar once the row has closed.
#[component]
fn Editor(
    kind: KindDescriptor,
    owner: FilterOwner,
    filter_id: FilterId,
    settings: Signal<Settings>,
) -> impl IntoView {
    let session = expect_context::<SessionContext>();
    let studio = expect_context::<Studio>();
    let errors = RwSignal::new(HashMap::<String, String>::new());
    let source_id = own_source(&owner);
    let owner = StoredValue::new(owner);
    let filter_id = StoredValue::new(filter_id);
    let edit = move |param: String, value: Value| {
        let mut patch = Settings::new();
        patch.insert(param, value);
        Edit::FilterSetSettings {
            owner: owner.get_value(),
            filter_id: filter_id.get_value(),
            patch,
        }
    };
    // A live setting's drag follows on output, one undo step (ADR-0213).
    let drag = EditDrag::new();
    let commit = move |_: SourceId, param: String, value: Value| {
        if session.get().is_none() {
            return;
        }
        errors.update(|e| _ = e.remove(&param));
        let edit = edit(param.clone(), value);
        // Once the row has closed, the problem bar shows a refusal.
        drag.commit(vec![edit], move |result| {
            if let Err(error) = result
                && errors
                    .try_update(|e| _ = e.insert(param, error.to_string()))
                    .is_none()
            {
                studio.report(&error);
            }
        });
    };
    let live = live_field(drag, edit);
    let learn = LearnOwner::Filter(owner.get_value(), filter_id.get_value());
    view! {
        <div class="filter-editor">
            <Form kind=kind source_id=source_id settings=settings errors=errors commit=commit learn=learn live=live />
        </div>
    }
}

/// A filter form's `live` (ADR-0213): each value a drag shows goes out through `drag` as
/// the setting's `filter.set_settings`, and the drag's end ends a gesture its release
/// didn't commit.
fn live_field(
    drag: EditDrag,
    edit: impl Fn(String, Value) -> Edit + Send + Sync + 'static,
) -> Callback<LiveField> {
    Callback::new(move |(param, value): LiveField| match value {
        Some(value) => drag.show(vec![edit(param, value)]),
        None => drag.end(),
    })
}

/// The patch that puts a filter's settings back to `base`, what the dialog opened on:
/// each value `now` changed, and each parameter in `touched`, which the dialog sent and
/// whose edit may not have reached `now` yet. A parameter `base` lacks goes back to
/// `null`, its default.
pub fn restore_patch(now: &Settings, base: &Settings, touched: &HashSet<String>) -> Settings {
    let mut patch = draft_patch(now, base);
    for id in touched {
        patch.insert(id.clone(), base.get(id).cloned().unwrap_or(Value::Null));
    }
    patch
}

/// One tab of the Filters window's scope switcher: its label and the chains it shows.
pub type Scope = (&'static str, FilterOwner);

/// The undo or redo a key press asks for: Ctrl (or Cmd) with Z undoes, with Shift as
/// well, or with Y, redoes.
pub fn history_key(key: &str, command: bool, shift: bool) -> Option<HistoryOp> {
    match key {
        "z" | "Z" if command && shift => Some(HistoryOp::Redo),
        "z" | "Z" if command => Some(HistoryOp::Undo),
        "y" | "Y" if command => Some(HistoryOp::Redo),
        _ => None,
    }
}

/// Whether a key press lands in a field that keeps its own undo: text, a number or a
/// select, but not a range or a checkbox.
fn typing_in(event: &leptos::ev::KeyboardEvent) -> bool {
    use leptos::wasm_bindgen::JsCast;
    let Some(element) = event
        .target()
        .and_then(|t| t.dyn_into::<leptos::web_sys::Element>().ok())
    else {
        return false;
    };
    match element.tag_name().as_str() {
        "TEXTAREA" | "SELECT" => true,
        "INPUT" => !matches!(
            element.get_attribute("type").as_deref(),
            Some("range" | "checkbox" | "radio" | "button" | "color")
        ),
        _ => element.has_attribute("contenteditable"),
    }
}

/// Where `filter_id` sits in `owner`'s chains: its index and its chain's length.
pub fn chain_place(
    collection: &Collection,
    owner: &FilterOwner,
    filter_id: &FilterId,
) -> Option<(usize, usize)> {
    let chains = collection.chains(owner)?;
    [&chains.video, &chains.audio]
        .into_iter()
        .find_map(|chain| {
            chain
                .iter()
                .position(|f| f.filter_id == *filter_id)
                .map(|at| (at, chain.len()))
        })
}

/// The index a filter at `at` in a chain of `len` moves to `delta` places on, if it
/// stays in the chain.
pub fn stepped(at: usize, len: usize, delta: i64) -> Option<u32> {
    let to = i64::try_from(at).ok()?.checked_add(delta)?;
    let to = usize::try_from(to).ok().filter(|to| *to < len)?;
    u32::try_from(to).ok()
}

/// What the Filters window shows above a chain of `owner`'s: the source, when it has a
/// picture; the scene, for a scene's chain or an item's, which is drawn in its scene;
/// nothing for the program or an output.
pub fn shown_by(collection: &Collection, owner: &FilterOwner) -> Option<Shows> {
    match owner {
        FilterOwner::Source { source_id } => owner_chains(collection, owner)
            .0
            .then(|| Shows::Source(source_id.clone())),
        FilterOwner::Scene { scene_id } | FilterOwner::Keyframe { scene_id, .. } => {
            Some(Shows::Scene(scene_id.clone()))
        }
        FilterOwner::Item { item_id } => collection
            .item(item_id)
            .map(|(scene, _)| Shows::Scene(scene.scene_id.clone())),
        _ => None,
    }
}

/// The Filters window's scopes for `owner`, opened with `scene` shown and `item`
/// selected: the selected item's source ("Source"), its own effects ("This item", for a
/// picture) and the shown scene's chain ("Scene"), so each is one click from the others.
/// An owner that is none of those (an output, the program, or a source no selected item
/// places) is shown alone, under its own name.
pub fn window_scopes(
    collection: &Collection,
    owner: &FilterOwner,
    scene: Option<&SceneId>,
    item: Option<&ItemId>,
) -> Vec<Scope> {
    let mut scopes = Vec::new();
    if let Some((_, placed)) = item.and_then(|item| collection.item(item)) {
        if collection.source(&placed.source_id).is_some() {
            scopes.push((
                "Source",
                FilterOwner::Source {
                    source_id: placed.source_id.clone(),
                },
            ));
        }
        if let Some((effects, _)) = item.and_then(|item| effects_owner(collection, scene, item)) {
            scopes.push(("This item", effects));
        }
    }
    if let Some(scene) = scene {
        let chain = scene_owner(collection, scene);
        if collection.chains(&chain).is_some() {
            scopes.push(("Scene", chain));
        }
    }
    if !scopes.iter().any(|(_, o)| o == owner) {
        let label = match owner {
            FilterOwner::Source { .. } => "Source",
            FilterOwner::Scene { .. } => "Scene",
            FilterOwner::Item { .. } | FilterOwner::Keyframe { .. } => "This item",
            _ => "Output",
        };
        return vec![(label, owner.clone())];
    }
    scopes
}

/// Adds `target`'s filter, as `now` holds it, to what the Filters window opened with
/// (`opened`), at its place in `now`, unless the window already holds it: a filter added
/// just before the window opened, which the collection didn't hold yet.
pub fn adopt(opened: &mut Vec<(FilterOwner, FilterChains)>, target: &Target, now: &FilterChains) {
    let Some((which, index, filter)) = [FilterChain::Video, FilterChain::Audio]
        .into_iter()
        .find_map(|which| {
            let chain = now.chain(which);
            chain
                .iter()
                .position(|f| f.filter_id == target.filter_id)
                .map(|i| (which, i, chain[i].clone()))
        })
    else {
        return;
    };
    let pos = match opened.iter().position(|(o, _)| *o == target.owner) {
        Some(pos) => pos,
        None => {
            opened.push((target.owner.clone(), FilterChains::default()));
            opened.len() - 1
        }
    };
    let chains = &mut opened[pos].1;
    let held = [FilterChain::Video, FilterChain::Audio]
        .into_iter()
        .any(|w| {
            chains
                .chain(w)
                .iter()
                .any(|f| f.filter_id == target.filter_id)
        });
    if held {
        return;
    }
    let chain = match which {
        FilterChain::Video => &mut chains.video,
        FilterChain::Audio => &mut chains.audio,
    };
    chain.insert(index.min(chain.len()), filter);
}

/// Which of `owners` are an item's effects in a keyframe that follows the item's own
/// (ADR-0088): no override of `effects` for the item in that keyframe scene. Cancel in
/// the Filters window makes such a keyframe follow the item again if the window's
/// edits gave it its own ([`window_restore`]).
pub fn following_keyframes<'a>(
    collection: &Collection,
    owners: impl IntoIterator<Item = &'a FilterOwner>,
) -> Vec<FilterOwner> {
    owners
        .into_iter()
        .filter(|o| match o {
            FilterOwner::Keyframe { scene_id, item_id } => {
                collection.scene(scene_id).is_some_and(|scene| {
                    !scene
                        .overrides
                        .iter()
                        .any(|o| &o.item_id == item_id && o.effects.is_some())
                })
            }
            _ => false,
        })
        .cloned()
        .collect()
}

/// The Filters window adopted a filter added to `owner` just before it opened
/// ([`adopt`]): if `now` shows that keyframe with its own effects, that add gave them,
/// not the window, so `owner` no longer counts as following and Cancel keeps the add.
pub fn adopt_following(following: &mut Vec<FilterOwner>, now: &Collection, owner: &FilterOwner) {
    if following_keyframes(now, [owner]).is_empty() {
        following.retain(|o| o != owner);
    }
}

/// What a dialog that edits filters opened with (the Filters window, the Properties
/// dialogs): each owner's chains and the keyframes among them that followed their item's
/// own effects (ADR-0088), and from then on every filter edit it sends (its rows, its
/// pane and the Add filter dialog over it), so its Cancel can put each back
/// (`window_restore`). The log ends when the dialog's view is dropped.
#[derive(Clone, Copy)]
pub struct FilterUndo {
    opened: StoredValue<Vec<(FilterOwner, FilterChains)>>,
    following: StoredValue<Vec<FilterOwner>>,
}

impl FilterUndo {
    /// Starts logging, with `owners`' chains as they are now.
    pub fn begin(owners: &[FilterOwner]) -> FilterUndo {
        let studio = expect_context::<Studio>();
        let dialogs = expect_context::<FilterDialogs>();
        let opened: Vec<(FilterOwner, FilterChains)> = studio.collection.with_untracked(|c| {
            owners
                .iter()
                .filter_map(|o| {
                    let chains = c.as_ref()?.chains(o)?.into_owned();
                    Some((o.clone(), chains))
                })
                .collect()
        });
        let following: Vec<FilterOwner> = studio.collection.with_untracked(|c| {
            c.as_ref()
                .map(|c| following_keyframes(c, opened.iter().map(|(o, _)| o)))
                .unwrap_or_default()
        });
        let window = WINDOWS.fetch_add(1, Ordering::Relaxed);
        dialogs.log.set_value(Some((window, Vec::new())));
        on_cleanup(move || {
            dialogs.log.update_value(|log| {
                if log.as_ref().is_some_and(|(n, _)| *n == window) {
                    *log = None;
                }
            });
        });
        FilterUndo {
            opened: StoredValue::new(opened),
            following: StoredValue::new(following),
        }
    }

    /// The edits that put back every filter edit the dialog sent.
    pub fn restore(self) -> Vec<Edit> {
        let studio = expect_context::<Studio>();
        let dialogs = expect_context::<FilterDialogs>();
        let log = dialogs
            .log
            .with_value(|log| log.as_ref().map(|(_, l)| l.clone()).unwrap_or_default());
        let edits = self.opened.with_value(|opened| {
            self.following.with_value(|following| {
                window_restore(opened, &log, following, |owner, filter_id| {
                    untrack(|| {
                        filter_of(
                            studio,
                            &Target {
                                owner: owner.clone(),
                                filter_id: filter_id.clone(),
                            },
                        )
                    })
                    .map(|(_, f)| f)
                })
            })
        });
        // A custom shader's settings may have changed while the dialog was open.
        untrack(|| {
            fit_restore(
                edits,
                |kind| studio.descriptors.with(|d| d.get(kind).cloned()),
                |owner, filter_id| {
                    filter_of(
                        studio,
                        &Target {
                            owner: owner.clone(),
                            filter_id: filter_id.clone(),
                        },
                    )
                    .map(|(_, f)| f.kind)
                },
            )
        })
    }

    /// Whether a filter-editing dialog is open, so the Add filter dialog over it hands
    /// it the new filter.
    fn open(dialogs: &FilterDialogs) -> bool {
        dialogs.log.with_value(Option::is_some)
    }
}

/// Numbers each Filters window, so one closing never forgets a later one's log.
static WINDOWS: AtomicU64 = AtomicU64::new(0);

/// Whether `edit` changes a filter chain: what the Filters window notes for Cancel.
fn is_filter_edit(edit: &Edit) -> bool {
    matches!(
        edit,
        Edit::FilterAdd { .. }
            | Edit::FilterRemove { .. }
            | Edit::FilterSetEnabled { .. }
            | Edit::FilterSetSettings { .. }
            | Edit::FilterReorder { .. }
    )
}

/// `settings` fitted to `kind` as it is described now: a key the kind no longer
/// declares is dropped, and a value its parameter no longer takes goes back to `null`,
/// the default. A custom shader's kind can lose or retype a setting while the Filters
/// window is open (#1232), and the engine refuses the whole batch for one such key.
pub fn fit_settings(kind: &KindDescriptor, settings: &Settings) -> Settings {
    let mut out = Settings::new();
    for (id, value) in settings.iter() {
        let Some(param) = kind.param(id) else {
            continue;
        };
        let fits = value.is_null() || param.check(value).is_ok();
        out.insert(
            id.to_owned(),
            if fits { value.clone() } else { Value::Null },
        );
    }
    out
}

/// [`window_restore`]'s edits with each filter's settings fitted to its kind as
/// described now ([`fit_settings`]): `kind_of` gives the descriptor of a kind, when one
/// is known; a filter whose kind isn't described keeps its settings as they are. A
/// settings edit left empty is dropped.
pub fn fit_restore(
    edits: Vec<Edit>,
    kind_of: impl Fn(&str) -> Option<KindDescriptor>,
    filter_kind: impl Fn(&FilterOwner, &FilterId) -> Option<String>,
) -> Vec<Edit> {
    edits
        .into_iter()
        .filter_map(|edit| match edit {
            Edit::FilterSetSettings {
                owner,
                filter_id,
                patch,
            } => {
                let kind = filter_kind(&owner, &filter_id).and_then(|k| kind_of(&k));
                let patch = kind.map_or(patch.clone(), |kind| fit_settings(&kind, &patch));
                (!patch.is_empty()).then_some(Edit::FilterSetSettings {
                    owner,
                    filter_id,
                    patch,
                })
            }
            Edit::FilterAdd {
                owner,
                chain,
                filter_id,
                kind,
                settings,
                enabled,
                index,
            } => {
                let settings =
                    kind_of(&kind).map_or(settings.clone(), |d| fit_settings(&d, &settings));
                Some(Edit::FilterAdd {
                    owner,
                    chain,
                    filter_id,
                    kind,
                    settings,
                    enabled,
                    index,
                })
            }
            other => Some(other),
        })
        .collect()
}

/// The edits, one batch, that put back what the Filters window did: `opened` holds each
/// of its scopes' chains as the window opened, `log` the filter edits it sent in order,
/// and `now` reads a filter as the store shows it now.
///
/// It works from what the window sent, not from how the chains differ now, so an edit
/// still on its way back is put back too, and what another client changed meanwhile
/// stays (but for a setting of a filter the window also edited, which goes back to what
/// it opened with). In order: a filter the window added is removed; one it removed is
/// added again where it was, with its settings and switch then; a chain it reordered is
/// put back in its first order; then each setting it sent goes back
/// ([`restore_patch`]), and each switch it pressed.
///
/// A filter `now` doesn't find, which another client removed while the window was open,
/// is left out of the order and switch it puts back, so the rest still goes back (#1344);
/// its settings were already skipped.
///
/// `following` lists the keyframe owners whose keyframe followed the item's own effects
/// as the window opened (ADR-0088). The window's first edit there gave the keyframe its
/// own effects, so for such an owner it sent edits to, Cancel sends one
/// `item.clear_override` of `effects` instead, which follows the item again (#1028).
pub fn window_restore(
    opened: &[(FilterOwner, FilterChains)],
    log: &[Edit],
    following: &[FilterOwner],
    now: impl Fn(&FilterOwner, &FilterId) -> Option<FilterInfo>,
) -> Vec<Edit> {
    let mut edits = Vec::new();
    for (owner, chains) in opened {
        let mine = |e: &&Edit| match e {
            Edit::FilterAdd { owner: o, .. }
            | Edit::FilterRemove { owner: o, .. }
            | Edit::FilterSetEnabled { owner: o, .. }
            | Edit::FilterSetSettings { owner: o, .. }
            | Edit::FilterReorder { owner: o, .. } => o == owner,
            _ => false,
        };
        let log: Vec<&Edit> = log.iter().filter(mine).collect();
        if log.is_empty() {
            continue;
        }
        if let FilterOwner::Keyframe { scene_id, item_id } = owner
            && following.contains(owner)
        {
            edits.push(Edit::ItemClearOverride {
                scene_id: scene_id.clone(),
                item_id: item_id.clone(),
                field: OverrideField::Effects,
            });
            continue;
        }
        let first = |id: &FilterId| {
            [FilterChain::Video, FilterChain::Audio]
                .into_iter()
                .find_map(|which| {
                    let chain = chains.chain(which);
                    chain
                        .iter()
                        .position(|f| f.filter_id == *id)
                        .map(|i| (which, i, &chain[i]))
                })
        };
        let removed: HashSet<&FilterId> = log
            .iter()
            .filter_map(|e| match e {
                Edit::FilterRemove { filter_id, .. } => Some(filter_id),
                _ => None,
            })
            .collect();
        // Added by the window, and not removed again by it.
        for edit in &log {
            if let Edit::FilterAdd { filter_id, .. } = edit
                && first(filter_id).is_none()
                && !removed.contains(filter_id)
            {
                edits.push(Edit::FilterRemove {
                    owner: owner.clone(),
                    filter_id: filter_id.clone(),
                });
            }
        }
        // Removed by the window: back where it was, first position first.
        let mut back: Vec<_> = removed.iter().filter_map(|id| first(id)).collect();
        back.sort_by_key(|(which, i, _)| (which.as_str(), *i));
        for (which, i, f) in &back {
            edits.push(Edit::FilterAdd {
                owner: owner.clone(),
                chain: *which,
                filter_id: f.filter_id.clone(),
                kind: f.kind.clone(),
                settings: f.settings.clone(),
                enabled: Some(f.enabled),
                index: u32::try_from(*i).ok(),
            });
        }
        // A filter another client removed meanwhile is left out, or the engine would
        // refuse the whole batch over it (#1344): it is gone either way.
        let here = |id: &FilterId| removed.contains(id) || now(owner, id).is_some();
        if log.iter().any(|e| matches!(e, Edit::FilterReorder { .. })) {
            for which in [FilterChain::Video, FilterChain::Audio] {
                let kept = chains.chain(which).iter().filter(|f| here(&f.filter_id));
                for (i, f) in kept.enumerate() {
                    edits.push(Edit::FilterReorder {
                        owner: owner.clone(),
                        filter_id: f.filter_id.clone(),
                        index: u32::try_from(i).unwrap_or(u32::MAX),
                    });
                }
            }
        }
        for which in [FilterChain::Video, FilterChain::Audio] {
            for f in chains.chain(which) {
                if removed.contains(&f.filter_id) {
                    continue;
                }
                let touched: HashSet<String> = log
                    .iter()
                    .filter_map(|e| match e {
                        Edit::FilterSetSettings {
                            filter_id, patch, ..
                        } if *filter_id == f.filter_id => {
                            Some(patch.iter().map(|(k, _)| k.to_owned()))
                        }
                        _ => None,
                    })
                    .flatten()
                    .collect();
                if !touched.is_empty()
                    && let Some(now) = now(owner, &f.filter_id)
                {
                    let patch = restore_patch(&now.settings, &f.settings, &touched);
                    if !patch.is_empty() {
                        edits.push(Edit::FilterSetSettings {
                            owner: owner.clone(),
                            filter_id: f.filter_id.clone(),
                            patch,
                        });
                    }
                }
                let switched = log.iter().any(|e| {
                    matches!(e, Edit::FilterSetEnabled { filter_id, .. } if *filter_id == f.filter_id)
                });
                if switched && here(&f.filter_id) {
                    edits.push(Edit::FilterSetEnabled {
                        owner: owner.clone(),
                        filter_id: f.filter_id.clone(),
                        enabled: f.enabled,
                    });
                }
            }
        }
    }
    edits
}

/// The Filters window (spec-workspace.md 6.3, after OBS's): the scope switcher across the
/// top, the chain on the left over a bar of Add, Remove, Move up and Move down, and on
/// the right the chain owner's picture over the selected filter's settings, drawn while
/// it is open. It doesn't dim the canvas, so the picture stays in view. Changes apply at
/// once and are undoable steps: Ctrl+Z and Ctrl+Shift+Z undo and redo them from the
/// window, and Close, Escape and × only close it.
#[component]
pub fn FilterSettings() -> impl IntoView {
    let dialogs = expect_context::<FilterDialogs>();
    let close = move || dialogs.edit.set(None);
    move || {
        dialogs.edit.get().map(
            |(owner, filter_id)| view! { <WindowBody owner=owner first=filter_id close=close /> },
        )
    }
}

#[component]
fn WindowBody(
    owner: FilterOwner,
    first: Option<FilterId>,
    close: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let dialogs = expect_context::<FilterDialogs>();
    let scopes = {
        let owner = owner.clone();
        studio.collection.with_untracked(|c| {
            studio.selection.with_untracked(|s| {
                c.as_ref()
                    .map(|c| window_scopes(c, &owner, s.scene.as_ref(), s.item.as_ref()))
                    .unwrap_or_default()
            })
        })
    };
    let scope = RwSignal::new(owner.clone());
    let selected = RwSignal::new(first);
    // A just-added filter may not be in the collection yet: the window waits for it
    // until a state at or after the batch's revision lacks it.
    let added_at = RwSignal::new(dialogs.added_at.get_untracked());
    // A filter the Add filter dialog over the window just added: the window shows it.
    Effect::new(move |_| {
        if let Some((filter_id, rev)) = dialogs.landed.get() {
            dialogs.landed.set(None);
            added_at.set(Some(rev));
            selected.set(Some(filter_id));
        }
    });
    let chain_ids = Memo::new(move |_| {
        let owner = scope.get();
        studio.collection.with(|c| {
            c.as_ref()
                .and_then(|c| c.chains(&owner))
                .map(|ch| {
                    ch.video
                        .iter()
                        .chain(&ch.audio)
                        .map(|f| f.filter_id.clone())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    });
    // The selection follows the chain: the first filter when none is picked, or the one
    // picked is removed.
    Effect::new(move |_| {
        let ids = chain_ids.get();
        let rev = studio.collection.with(|c| c.as_ref().map(|c| c.rev));
        let waiting = added_at.get().is_some_and(|at| rev < Some(at));
        let here = selected.with(|s| s.as_ref().is_some_and(|id| ids.contains(id)));
        let next = ids.first().cloned();
        // Set only on a change, or an empty chain would wake this again and again.
        if !here && !waiting && selected.with_untracked(|s| *s != next) {
            selected.set(next);
        }
    });
    // Ctrl+Z and Ctrl+Shift+Z (or Ctrl+Y) undo and redo from the window, as on the
    // canvas, which a dialog keeps the keyboard from; a text field keeps its own.
    let history_keys = move |event: leptos::ev::KeyboardEvent| {
        let Some(op) = history_key(
            &event.key(),
            event.ctrl_key() || event.meta_key(),
            event.shift_key(),
        ) else {
            return;
        };
        if typing_in(&event) {
            return;
        }
        event.prevent_default();
        let Some(s) = session.get() else {
            return;
        };
        spawn_local(async move {
            if let Err(error) = crate::canvas::model::history(&*s.control, op).await
                && !crate::canvas::model::is_history_empty(&error)
            {
                studio.problem.try_set(Some(error.to_string()));
            }
        });
    };
    // The selected filter's chain and place in it, for the bar's Move up and Move down.
    let place = Memo::new(move |_| {
        let owner = scope.get();
        let filter_id = selected.get()?;
        studio
            .collection
            .with(|c| c.as_ref().and_then(|c| chain_place(c, &owner, &filter_id)))
    });
    let send = move |edits: Vec<Edit>| {
        if let Some(s) = session.get() {
            dialogs.sent(&edits);
            studio.apply(&s, edits);
        }
    };
    let step = move |delta: i64| {
        let (Some(filter_id), Some((at, len))) = (selected.get_untracked(), place.get_untracked())
        else {
            return;
        };
        if let Some(index) = stepped(at, len, delta) {
            send(vec![Edit::FilterReorder {
                owner: scope.get_untracked(),
                filter_id,
                index,
            }]);
        }
    };
    let can_add = move || {
        let owner = scope.get();
        studio.collection.with(|c| {
            c.as_ref().is_some_and(|c| {
                let (video, audio) = owner_chains(c, &owner);
                video || audio
            })
        })
    };
    // The bar under the list, as OBS's Filters window lays it out: Add and Remove, then
    // Move up and Move down, the tree panels' tool bar (`.tool-bar`).
    let tool = move |label: &'static str,
                     icon: &'static str,
                     gap: bool,
                     off: Signal<bool>,
                     run: Callback<()>| {
        view! {
            <button
                type="button"
                class="tool"
                class:gap=gap
                title=label
                aria-label=label
                disabled=move || off.get()
                on:click=move |_| run.run(())
            >
                <Icon name=icon size=15 />
            </button>
        }
    };
    let tools = view! {
        <div class="tool-bar filters-tools" role="toolbar" aria-label="Filter tools">
            {tool("Add filter…", "plus", false, Signal::derive(move || !can_add()), Callback::new(move |()| {
                dialogs.add(scope.get_untracked());
            }))}
            {tool("Remove filter", "trash", false, Signal::derive(move || place.with(Option::is_none)), Callback::new(move |()| {
                if let Some(filter_id) = selected.get_untracked() {
                    send(vec![Edit::FilterRemove {
                        owner: scope.get_untracked(),
                        filter_id,
                    }]);
                }
            }))}
            {tool(
                "Move up",
                "up",
                true,
                Signal::derive(move || place.get().is_none_or(|(at, len)| stepped(at, len, -1).is_none())),
                Callback::new(move |()| step(-1)),
            )}
            {tool(
                "Move down",
                "down",
                false,
                Signal::derive(move || place.get().is_none_or(|(at, len)| stepped(at, len, 1).is_none())),
                Callback::new(move |()| step(1)),
            )}
        </div>
    };
    // The scope owner's picture: a source, or the scene a scene's or an item's chain
    // draws in; an output's chains have none.
    let preview = move || {
        let owner = scope.get();
        let shows = studio
            .collection
            .with_untracked(|c| c.as_ref().and_then(|c| shown_by(c, &owner)))?;
        Some(view! { <div class="filters-preview"><SavedPreview shows=shows /></div> })
    };
    let name = studio.collection.with_untracked(|c| {
        c.as_ref()
            .map(|c| owner_name(c, &owner))
            .unwrap_or_default()
    });
    let tabs = (scopes.len() > 1).then(|| {
        scopes
            .iter()
            .cloned()
            .map(|(label, target)| {
                let on = {
                    let target = target.clone();
                    move || scope.with(|s| *s == target)
                };
                // How many filters the scope holds, beside its name.
                let count = {
                    let target = target.clone();
                    move || {
                        studio.collection.with(|c| {
                            c.as_ref()
                                .and_then(|c| c.chains(&target))
                                .map_or(0, |ch| ch.video.len() + ch.audio.len())
                        })
                    }
                };
                let pick = move |_| {
                    if scope.get_untracked() != target {
                        scope.set(target.clone());
                        selected.set(None);
                    }
                };
                view! {
                    <button
                        type="button"
                        role="tab"
                        class="filters-scope"
                        class:on=on.clone()
                        aria-selected=move || on().to_string()
                        on:click=pick
                    >
                        {label}
                        <span class="count">{count}</span>
                    </button>
                }
            })
            .collect_view()
    });
    let chains = move || {
        let owner = scope.get();
        let (video, audio) = studio.collection.with_untracked(|c| {
            c.as_ref()
                .map(|c| owner_chains(c, &owner))
                .unwrap_or_default()
        });
        view! { <Chains owner=owner video=video audio=audio pick=selected /> }
    };
    // The selected filter once the chain holds it: a just-added one may arrive later.
    let shown = Memo::new(move |_| {
        selected
            .get()
            .filter(|id| chain_ids.with(|ids| ids.contains(id)))
    });
    let pane = move || {
        let owner = scope.get();
        match shown.get() {
            Some(filter_id) => view! {
                <FilterPane target=Target { owner, filter_id } />
            }
            .into_any(),
            None => view! { <p class="placeholder">"No filter selected. Add one with + below the list."</p> }
                .into_any(),
        }
    };
    view! {
        <Modal label="Filters" class="filter-dialog filters-window" cancel=close undimmed=true>
            <div class="modal-header">
                <div class="props-head">
                    <Icon name="sliders" size=18 />
                    <div class="modal-titles">
                        <h2 class="modal-title">"Filters"</h2>
                        <span class="modal-sub">{name}</span>
                    </div>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>
                    "×"
                </button>
            </div>
            {tabs.map(|tabs| view! {
                <div class="filters-scopes">
                    <div class="segmented" role="tablist" aria-label="Filter scope">{tabs}</div>
                </div>
            })}
            <div class="filters-window-body" on:keydown=history_keys>
                <div class="filters-window-side">
                    <div class="filters-window-list">{chains}</div>
                    {tools}
                </div>
                <div class="filters-window-pane">{preview}{pane}</div>
            </div>
            <div class="modal-footer">
                <span class="modal-note">"Changes apply live · Ctrl+Z undoes"</span>
                <button type="button" class="secondary" data-primary on:click=move |_| close()>"Close"</button>
            </div>
        </Modal>
    }
}

/// The body of a Properties dialog (DL-02, DL-03, #1219): an optional `preview` on top,
/// then a Settings | Filters segmented control with the chains' filter count. Settings
/// shows `properties` (the dialog's own settings, kept mounted, so a draft keeps what is
/// typed); Filters shows the owner's chains, whose rows pick a filter, and Add filter on
/// the left, and the picked filter's settings on the right, as the Filters window shows
/// them. Filter changes apply at once; the dialog's [`FilterUndo`] puts them back on
/// Cancel. A filter added from here shows on Filters, picked; one picked and then
/// removed gives the pane back to the next, as in the window.
#[component]
pub fn PropertiesAndFilters(
    /// The chains' owner: the source, or the scene.
    owner: FilterOwner,
    /// Whether it has a video chain.
    video: bool,
    /// Whether it has an audio chain.
    audio: bool,
    /// The picked filter, shown while `filters` is on.
    selected: RwSignal<Option<FilterId>>,
    /// Whether the Filters segment is on, rather than Settings.
    filters: RwSignal<bool>,
    /// The note beside the filters' heading.
    #[prop(into)]
    note: String,
    /// The picture above both segments.
    #[prop(default = None)]
    preview: Option<ViewFn>,
    /// The Settings segment's pane.
    children: Children,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let dialogs = expect_context::<FilterDialogs>();
    // A filter the Add filter dialog just added: the dialog shows it once it arrives.
    let added_at = RwSignal::new(None::<Rev>);
    Effect::new(move |_| {
        if let Some((filter_id, rev)) = dialogs.landed.get() {
            dialogs.landed.set(None);
            added_at.set(Some(rev));
            selected.set(Some(filter_id));
            filters.set(true);
        }
    });
    let chain_ids = {
        let owner = owner.clone();
        Memo::new(move |_| {
            studio.collection.with(|c| {
                c.as_ref()
                    .and_then(|c| c.chains(&owner))
                    .map(|ch| {
                        ch.video
                            .iter()
                            .chain(&ch.audio)
                            .map(|f| f.filter_id.clone())
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            })
        })
    };
    // On Filters, a filter is always picked while the chains hold one: the first, or
    // the next one once the picked one is removed (here, or by another client). One
    // just added is waited for.
    Effect::new(move |_| {
        let ids = chain_ids.get();
        let rev = studio.collection.with(|c| c.as_ref().map(|c| c.rev));
        let waiting = added_at.get().is_some_and(|at| rev < Some(at));
        let gone = selected.with(|s| s.as_ref().is_none_or(|id| !ids.contains(id)));
        let next = ids.first().cloned();
        // Set only on a change: the effect reads `selected`, so setting it to what it
        // holds would run it again, forever.
        if gone && !waiting && filters.get() && selected.with_untracked(|s| *s != next) {
            selected.set(next);
        }
    });
    let shown = Memo::new(move |_| {
        selected
            .get()
            .filter(|id| chain_ids.with(|ids| ids.contains(id)))
    });
    let count = move || chain_ids.with(Vec::len);
    let add = {
        let owner = owner.clone();
        move |_| dialogs.add(owner.clone())
    };
    let pane = {
        let owner = owner.clone();
        move || {
            shown.get().map(|filter_id| {
                view! { <FilterPane target=Target { owner: owner.clone(), filter_id } /> }
            })
        }
    };
    // An empty chain says so in the list, beside Add filter.
    let waiting = move || selected.with(Option::is_some) && shown.with(Option::is_none);
    let segment = move |on_filters: bool, label: &'static str| {
        let on = move || filters.get() == on_filters;
        view! {
            <button
                type="button"
                role="tab"
                aria-selected=move || on().to_string()
                class:on=on
                on:click=move |_| filters.set(on_filters)
            >
                {label}
                {on_filters.then(|| view! { <span class="count">{count}</span> })}
            </button>
        }
    };
    view! {
        <div class="props-body">
            {preview.map(|preview| view! { <div class="props-top">{preview.run()}</div> })}
            <div class="props-segments">
                <div class="segmented" role="tablist" aria-label="Properties or filters">
                    {segment(false, "Settings")}
                    {segment(true, "Filters")}
                </div>
            </div>
            <div class="props-settings" role="tabpanel" aria-label="Settings" hidden=move || filters.get()>
                {children()}
            </div>
            <div class="props-filters filters-window-body" role="tabpanel" aria-label="Filters" hidden=move || !filters.get()>
                <div class="filters-window-list props-list">
                    <div class="props-side-head">
                        <span class="props-side-title">"Filters"</span>
                        <span class="props-side-note">{note}</span>
                    </div>
                    <Chains owner=owner video=video audio=audio pick=selected />
                    {(video || audio).then(|| view! {
                        <button type="button" class="filters-add props-add-filter" on:click=add>
                            "+ Add filter…"
                        </button>
                    })}
                </div>
                <div class="filters-window-pane props-pane">
                    {pane}
                    {move || waiting().then(|| view! { <p class="placeholder">"Loading…"</p> })}
                </div>
            </div>
        </div>
    }
}

/// The Filters window's right pane: the selected filter's name, switch, hint and
/// settings, with Remove and Defaults.
#[component]
fn FilterPane(target: Target) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let dialogs = expect_context::<FilterDialogs>();
    let Some((chain, filter)) = untrack(|| filter_of(studio, &target)) else {
        return view! { <p class="placeholder">"Loading…"</p> }.into_any();
    };
    let problem = RwSignal::new(None::<String>);
    let errors = RwSignal::new(HashMap::<String, String>::new());
    let kind_id = filter.kind.clone();
    if let Some(s) = session.get() {
        let kind_id = kind_id.clone();
        spawn_local(async move {
            if let Err(error) = studio.descriptor(&s, &kind_id).await {
                problem.try_set(Some(error.to_string()));
            }
        });
    }
    let descriptor = {
        let kind_id = kind_id.clone();
        Memo::new(move |_| studio.descriptors.with(|d| d.get(&kind_id).cloned()))
    };
    let current = {
        let target = target.clone();
        Signal::derive(move || filter_of(studio, &target).map(|(_, f)| f))
    };
    let settings = Signal::derive(move || {
        current.with(|f| f.as_ref().map(|f| f.settings.clone()).unwrap_or_default())
    });
    let enabled = Signal::derive(move || current.with(|f| f.as_ref().is_some_and(|f| f.enabled)));
    let name = studio
        .kinds
        .with_untracked(|k| filter_name(k.as_deref().unwrap_or_default(), &kind_id));
    let hint = filter_type(&kind_id, chain, None).hint;
    let owner_name = studio.collection.with_untracked(|c| {
        c.as_ref()
            .map(|c| owner_name(c, &target.owner))
            .unwrap_or_default()
    });
    let sub = match chain {
        FilterChain::Video
            if matches!(
                target.owner,
                FilterOwner::Item { .. } | FilterOwner::Keyframe { .. }
            ) =>
        {
            format!("Item filter on “{owner_name}”")
        }
        FilterChain::Video => format!("Video filter on “{owner_name}”"),
        FilterChain::Audio => format!("Audio filter on “{owner_name}”"),
    };
    let send = move |edits: Vec<Edit>| {
        let Some(s) = session.get() else {
            return;
        };
        dialogs.sent(&edits);
        spawn_local(async move {
            if let Err(error) = apply(&s, edits, None).await
                && problem.try_set(Some(error.to_string())).is_some()
            {
                studio.report(&error);
            }
        });
    };
    // A custom shader's editor (#1232): its pack, read with `pack.read` when it opens.
    let shader_pack = StoredValue::new(custom_shader::pack_of(&kind_id).map(str::to_owned));
    let shader = RwSignal::new(None::<custom_shader::Opened>);
    let open_shader = move || {
        let (Some(pack), Some(s)) = (shader_pack.get_value(), session.get()) else {
            return;
        };
        spawn_local(async move {
            let read = Query::PackRead {
                pack: pack.clone(),
                path: None,
            };
            let opened = match query(&s, read).await {
                Ok(QueryResult::PackRead { files }) => custom_shader::open(&pack, &files),
                Ok(other) => Err(format!("The engine answered `{}`.", other.name())),
                Err(error) => Err(error.to_string()),
            };
            match opened {
                Ok(opened) => _ = shader.try_set(Some(opened)),
                Err(error) => _ = problem.try_set(Some(error)),
            }
        });
    };
    if dialogs.shader.get_untracked().as_ref() == Some(&target.filter_id) {
        dialogs.shader.set(None);
        open_shader();
    }
    let shader_button = shader_pack.get_value().map(|_| {
        view! {
            <button type="button" class="secondary" on:click=move |_| open_shader()>
                "Edit shader…"
            </button>
        }
    });
    // Save as pack… wrote pack `new`: this filter moves to its kind, as a new filter in
    // its place, which the window then shows with the editor open on it.
    let save_as = {
        let target = target.clone();
        move |new: String, renames: Vec<(String, String)>| {
            let Some(s) = session.get() else {
                return;
            };
            let found = studio.collection.with_untracked(|c| {
                let chains = c.as_ref()?.chains(&target.owner)?;
                let filters = chains.chain(chain);
                let index = filters
                    .iter()
                    .position(|f| f.filter_id == target.filter_id)?;
                Some((index, filters[index].clone()))
            });
            let Some((index, filter)) = found else {
                return;
            };
            let owner = target.owner.clone();
            spawn_local(async move {
                let kind = match studio.descriptor(&s, &custom_shader::kind_of(&new)).await {
                    Ok(kind) => kind,
                    Err(error) => {
                        if problem.try_set(Some(error.to_string())).is_some() {
                            studio.report(&error);
                        }
                        return;
                    }
                };
                let new_id = FilterId::new(studio.fresh_id(&s, "filter"));
                let edits = move_to_kind(
                    &owner,
                    chain,
                    index,
                    &filter,
                    new_id.clone(),
                    &kind,
                    &renames,
                );
                dialogs.sent(&edits);
                match apply(&s, edits, None).await {
                    Ok(rev) => {
                        dialogs.shader.set(Some(new_id.clone()));
                        dialogs.landed.set(Some((new_id, rev)));
                    }
                    Err(error) => {
                        if problem.try_set(Some(error.to_string())).is_some() {
                            studio.report(&error);
                        }
                    }
                }
            });
        }
    };
    let save_as = StoredValue::new(save_as);
    let save_as = move |new: String, renames: Vec<(String, String)>| {
        save_as.with_value(|f| f(new, renames));
    };
    let shader_editor = move || {
        let opened = shader.get()?;
        let pack = shader_pack.get_value()?;
        Some(view! {
            <ShaderEditor pack=pack opened=opened close=move || shader.set(None) save_as=save_as />
        })
    };
    let target = StoredValue::new(target);
    let switch = move |_| {
        send(vec![Edit::FilterSetEnabled {
            owner: target.with_value(|t| t.owner.clone()),
            filter_id: target.with_value(|t| t.filter_id.clone()),
            enabled: !enabled.get_untracked(),
        }]);
    };
    let edit = move |param: String, value: Value| {
        let mut patch = Settings::new();
        patch.insert(param, value);
        Edit::FilterSetSettings {
            owner: target.with_value(|t| t.owner.clone()),
            filter_id: target.with_value(|t| t.filter_id.clone()),
            patch,
        }
    };
    // A live setting's drag follows on output, one undo step (ADR-0213).
    let drag = EditDrag::new();
    let live = live_field(drag, edit);
    let commit = move |_: SourceId, param: String, value: Value| {
        errors.update(|e| _ = e.remove(&param));
        let edit = edit(param.clone(), value);
        if session.get().is_none() {
            return;
        }
        dialogs.sent(std::slice::from_ref(&edit));
        drag.commit(vec![edit], move |result| {
            if let Err(error) = result
                && errors
                    .try_update(|e| _ = e.insert(param, error.to_string()))
                    .is_none()
            {
                studio.report(&error);
            }
        });
    };
    // Defaults: every setting back to its default, but the scene a scene-input filter
    // uses.
    let defaults = move |_| {
        let Some(kind) = descriptor.get_untracked() else {
            return;
        };
        errors.set(HashMap::new());
        let mut patch = Settings::new();
        settings.with_untracked(|now| {
            for p in kind.params.iter().filter(|p| p.ty != ParamType::Scene) {
                let touched = target.with_value(|t| dialogs.sent_param(t, &p.id));
                if *value_of(p, now) != p.default || touched {
                    patch.insert(p.id.clone(), Value::Null);
                }
            }
        });
        if !patch.is_empty() {
            send(vec![Edit::FilterSetSettings {
                owner: target.with_value(|t| t.owner.clone()),
                filter_id: target.with_value(|t| t.filter_id.clone()),
                patch,
            }]);
        }
    };
    // A preset: its settings, and every other one back to its default.
    let kind_presets = StoredValue::new(presets(&kind_id));
    let choose_preset = move |name: String| {
        let Some(kind) = descriptor.get_untracked() else {
            return;
        };
        let Some(preset) = kind_presets.with_value(|p| p.iter().find(|p| p.name == name).cloned())
        else {
            return;
        };
        errors.set(HashMap::new());
        send(vec![Edit::FilterSetSettings {
            owner: target.with_value(|t| t.owner.clone()),
            filter_id: target.with_value(|t| t.filter_id.clone()),
            patch: preset_patch(&kind, &preset),
        }]);
    };
    // Always shows "Choose…": a preset is an action, not a state the filter is in.
    let unpicked = RwSignal::new(());
    let preset_picker = kind_presets.with_value(|p| !p.is_empty()).then(|| {
        view! {
            <label class="select-field filter-preset">
                <span class="field-label">"Preset"</span>
                <select
                    aria-label="Apply a preset"
                    prop:value=move || {
                        unpicked.track();
                        ""
                    }
                    on:change=move |event| {
                        let name = event_target_value(&event);
                        if !name.is_empty() {
                            choose_preset(name);
                        }
                        unpicked.set(());
                    }
                >
                    <option value="">"Choose…"</option>
                    {kind_presets.with_value(|p| p.iter().map(|p| {
                        view! { <option value=p.name>{p.name}</option> }
                    }).collect_view())}
                </select>
            </label>
        }
    });
    let remove = move |_| {
        send(vec![Edit::FilterRemove {
            owner: target.with_value(|t| t.owner.clone()),
            filter_id: target.with_value(|t| t.filter_id.clone()),
        }]);
    };
    let form = {
        let source_id = own_source(&target.with_value(|t| t.owner.clone()));
        move || match descriptor.get() {
            None if problem.with(Option::is_some) => ().into_any(),
            None => view! { <p class="placeholder">"Loading…"</p> }.into_any(),
            Some(kind) if kind.params.is_empty() => {
                view! { <p class="muted">"This filter has no settings."</p> }.into_any()
            }
            Some(kind) => {
                let learn =
                    target.with_value(|t| LearnOwner::Filter(t.owner.clone(), t.filter_id.clone()));
                view! {
                    <Form kind=kind source_id=source_id.clone() settings=settings errors=errors commit=commit learn=learn live=live />
                }
                .into_any()
            }
        }
    };
    // A follow camera's zoom keys (ADR-0112, ADR-0120): bound at once, as everywhere,
    // to its scene's live zoom.
    let zoom_keys = (kind_id == FOLLOW_POINTER_KIND)
        .then(|| {
            let FilterOwner::Item { item_id } = target.with_value(|t| t.owner.clone()) else {
                return None;
            };
            let scene_id = studio.collection.with_untracked(|c| {
                c.as_ref()
                    .and_then(|c| c.item(&item_id).map(|(scene, _)| scene.scene_id.clone()))
            })?;
            // ADR-0112 §4: while neither default chord is bound, offer to bind both.
            let offer = {
                let scene_id = scene_id.clone();
                Memo::new(move |_| {
                    studio.collection.with(|c| {
                        c.as_ref()
                            .and_then(|c| crate::hotkeys::default_zoom_edits(c, &scene_id))
                    })
                })
            };
            let bind_defaults = move |_| {
                if let (Some(edits), Some(s)) = (offer.get_untracked(), session.get()) {
                    studio.apply(&s, edits);
                }
            };
            let zoom = move |steps: i32| Action::SceneZoomCamera {
                scene_id: scene_id.clone(),
                steps,
            };
            Some(view! {
                <div class="filter-keys">
                    <crate::panels::inspector::HotkeyRow label="Zoom in" action=zoom(1) />
                    <crate::panels::inspector::HotkeyRow label="Zoom out" action=zoom(-1) />
                    {move || offer.with(Option::is_some).then(|| view! {
                        <p class="note zoom-offer">
                            "Zoom with Ctrl and the mouse wheel? "
                            <button type="button" on:click=bind_defaults>
                                "Bind Ctrl+WheelUp and Ctrl+WheelDown"
                            </button>
                        </p>
                    })}
                </div>
            })
        })
        .flatten();
    // The ⋯ menu: Defaults and Remove, as OBS's filter context menu holds them. Escape
    // closes it, not the dialog; leaving it closes it too.
    let more = RwSignal::new(false);
    let more_keys = move |event: leptos::ev::KeyboardEvent| {
        if event.key() == "Escape" && more.get_untracked() {
            event.prevent_default();
            event.stop_propagation();
            more.set(false);
        }
    };
    let more_blur = move |event: leptos::ev::FocusEvent| {
        use leptos::wasm_bindgen::JsCast;
        let inside = event
            .related_target()
            .and_then(|t| t.dyn_into::<leptos::web_sys::Node>().ok())
            .zip(
                event
                    .current_target()
                    .and_then(|t| t.dyn_into::<leptos::web_sys::Node>().ok()),
            )
            .is_some_and(|(to, menu)| menu.contains(Some(&to)));
        if !inside {
            more.set(false);
        }
    };
    let label = format!("{name} settings");
    view! {
        <div class="filter-pane" role="group" aria-label=label>
            <div class="filter-pane-head">
                <span class="filter-pane-title" title=sub>{name}</span>
                <button
                    type="button"
                    role="switch"
                    class="switch"
                    class:on=move || enabled.get()
                    aria-label="Filter on"
                    aria-checked=move || enabled.get().to_string()
                    on:click=switch
                >
                    <span class="switch-knob"></span>
                </button>
                <div class="filter-more" on:keydown=more_keys on:focusout=more_blur>
                    <button
                        type="button"
                        class="filter-more-button"
                        aria-label="More for this filter"
                        title="More"
                        aria-haspopup="menu"
                        aria-expanded=move || more.get().to_string()
                        on:click=move |_| more.update(|m| *m = !*m)
                    >
                        "⋯"
                    </button>
                    <Show when=move || more.get()>
                        <div class="filter-more-menu" role="menu" aria-label="Filter">
                            <button type="button" role="menuitem" on:click=move |e| { more.set(false); defaults(e); }>
                                "Defaults"
                            </button>
                            <button type="button" role="menuitem" class="danger" on:click=move |e| { more.set(false); remove(e); }>
                                "Remove"
                            </button>
                        </div>
                    </Show>
                </div>
            </div>
            <div class="filter-dialog-body">
                {(!hint.is_empty()).then(|| view! { <p class="filter-hint">{hint}</p> })}
                {shader_button}
                {preset_picker}
                {form}
                {zoom_keys}
                {move || problem.get().map(|e| view! { <p class="problem">{e}</p> })}
            </div>
            {shader_editor}
        </div>
    }
    .into_any()
}

/// The icon a catalogue group shows on its rows and the picker's tile (C15).
pub fn group_icon(chain: FilterChain, group: &str) -> &'static str {
    match (chain, group) {
        (FilterChain::Video, "Color and keying") => "palette",
        (FilterChain::Video, "Detail") => "sparkle",
        (FilterChain::Video, "Style") => "star",
        (FilterChain::Video, "Motion and timing") => "play",
        (FilterChain::Video, "Uses another scene") => "layers",
        (_, "Effect packs") => "cube",
        (FilterChain::Audio, "Levels and dynamics") => "bars",
        (FilterChain::Audio, "Cleanup") => "wave",
        (FilterChain::Audio, "Tone") => "music",
        (FilterChain::Audio, "Timing") => "clock",
        (FilterChain::Audio, "Mastering") => "speaker",
        (FilterChain::Audio, "Plugins") => "wrench",
        _ => "funnel",
    }
}

/// The Add filter dialog (spec-workspace.md 6.4), drawn while it is open.
#[component]
pub fn AddFilter() -> impl IntoView {
    let dialogs = expect_context::<FilterDialogs>();
    let studio = expect_context::<Studio>();
    let close = move || dialogs.add.set(None);
    move || {
        dialogs.add.get().and_then(|owner| {
            let present = studio
                .collection
                .with_untracked(|c| c.as_ref().and_then(|c| c.chains(&owner)).is_some());
            match present {
                true => Some(view! { <AddBody owner=owner close=close /> }),
                false => {
                    request_animation_frame(close);
                    None
                }
            }
        })
    }
}

#[component]
fn AddBody(owner: FilterOwner, close: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let dialogs = expect_context::<FilterDialogs>();
    let (video, audio, name, follows) = studio.collection.with_untracked(|c| {
        c.as_ref()
            .map_or((false, false, String::new(), false), |c| {
                let (video, audio) = owner_chains(c, &owner);
                (video, audio, owner_name(c, &owner), takes_follow(c, &owner))
            })
    });
    let types = Memo::new(move |_| {
        let mut types = studio.kinds.with(|k| {
            with_custom(
                catalogue(k.as_deref().unwrap_or_default(), video, audio),
                video,
            )
        });
        if !follows {
            types.retain(|t| t.kind != FOLLOW_POINTER_KIND);
        }
        types
    });
    let search = RwSignal::new(String::new());
    let settings = use_context::<SettingsDialog>();
    let shown = Memo::new(move |_| {
        let search = search.get();
        types.with(|t| {
            t.iter()
                .filter(|t| type_matches(t, &search))
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    // The type picked: the first one listed until the user picks another.
    let picked = RwSignal::new(None::<String>);
    let current = Memo::new(move |_| {
        let picked = picked.get();
        shown.with(|list| {
            picked
                .and_then(|p| list.iter().find(|t| t.kind == p).cloned())
                .or_else(|| list.first().cloned())
        })
    });
    let scene = RwSignal::new(None::<SceneId>);
    let problem = RwSignal::new(None::<String>);
    // Read the picked kind's descriptor, for its settings and its scene input.
    Effect::new(move |_| {
        let (Some(t), Some(s)) = (current.get(), session.get()) else {
            return;
        };
        if t.kind == NEW_SHADER {
            return;
        }
        spawn_local(async move {
            let _ = studio.descriptor(&s, &t.kind).await;
        });
    });
    let descriptor = Memo::new(move |_| {
        let kind = current.with(|t| t.as_ref().map(|t| t.kind.clone()))?;
        studio.descriptors.with(|d| d.get(&kind).cloned())
    });
    let scene_param = Memo::new(move |_| {
        descriptor.with(|d| {
            d.as_ref()
                .and_then(|d| d.params.iter().find(|p| p.ty == ParamType::Scene))
                .map(|p| p.id.clone())
        })
    });
    // A master or output filter can't hold a scene, source or bus reference yet
    // (ADR-0080); it may name a file.
    let stage = matches!(owner, FilterOwner::Master | FilterOwner::Output { .. });
    let referring =
        Memo::new(move |_| stage && descriptor.with(|d| d.as_ref().is_some_and(refers)));
    // An output's first video filter costs a pass, and for a stream or a recording a
    // session, of its own (ADR-0080 §3): the sessions in use, and whether the output
    // runs, from `output.status`.
    let cost = RwSignal::new(None::<String>);
    if let FilterOwner::Output { output_id } = &owner {
        let (first, encodes) = studio.collection.with_untracked(|c| {
            let Some(c) = c.as_ref() else {
                return (false, false);
            };
            let first = c
                .chains(&owner)
                .is_some_and(|f| f.chain(FilterChain::Video).is_empty());
            let encodes = c
                .output(output_id)
                .is_some_and(|o| !matches!(o.kind, OutputKind::VirtualCam));
            (first, encodes)
        });
        if let (true, Some(s)) = (first, session.get()) {
            let output_id = output_id.clone();
            spawn_local(async move {
                if let Ok(QueryResult::OutputStatus {
                    state,
                    encoder_sessions,
                    ..
                }) = query(&s, Query::OutputStatus { output_id }).await
                {
                    let running = !matches!(state, OutputState::Stopped | OutputState::Failed);
                    let text = first_video_cost(encodes, encoder_sessions, running);
                    _ = cost.try_set(Some(text));
                }
            });
        }
    }
    let foot = owner_foot(&owner);
    let sub = add_sub(&owner, &name);
    let none = match &owner {
        FilterOwner::Source { .. } => "The engine lists no filters for this source.",
        FilterOwner::Scene { .. } => "The engine lists no filters for this scene.",
        FilterOwner::Item { .. } | FilterOwner::Keyframe { .. } => {
            "The engine lists no filters for this item."
        }
        _ => "The engine lists no filters for this output.",
    };
    let owner = StoredValue::new(owner);
    // Whether the owner's `chain` holds all the filters it can.
    let full = move |chain: FilterChain| {
        studio.collection.with(|c| {
            c.as_ref()
                .and_then(|c| owner.with_value(|o| c.chains(o).map(Cow::into_owned)))
                .is_some_and(|f| f.chain(chain).len() >= MAX_CHAIN_FILTERS)
        })
    };
    let blocked = {
        move || match current.get() {
            None => true,
            Some(t) => {
                full(t.chain)
                    || referring.get()
                    || (scene_param.get().is_some() && scene.get().is_none())
            }
        }
    };
    let add = {
        StoredValue::new(move |t: FilterType| {
            let Some(s) = session.get() else {
                return;
            };
            let filter_id = FilterId::new(studio.fresh_id(&s, "filter"));
            let mut settings = Settings::new();
            if let (Some(param), Some(scene_id)) =
                (scene_param.get_untracked(), scene.get_untracked())
            {
                settings.insert(param, Reference::Scene { scene_id }.to_value());
            }
            // A new custom shader opens the window and its editor.
            let custom = t.kind == NEW_SHADER;
            // Not described yet: the dialog, which loads the form itself.
            let many = custom
                || descriptor
                    .with_untracked(|d| d.as_ref().is_none_or(|d| opens(d) == Opens::Dialog));
            spawn_local(async move {
                let (kind, pack) = if custom {
                    match custom_shader::write_new(studio, &s, custom_shader::Mode::Filter).await {
                        Ok(pack) => (custom_shader::kind_of(&pack), Some(pack)),
                        Err(error) => {
                            _ = problem.try_set(Some(error));
                            return;
                        }
                    }
                } else {
                    (t.kind, None)
                };
                let edit = Edit::FilterAdd {
                    owner: owner.get_value(),
                    chain: t.chain,
                    filter_id: filter_id.clone(),
                    kind,
                    settings,
                    enabled: None,
                    index: None,
                };
                let added = edit.clone();
                match apply(&s, vec![edit], None).await {
                    Ok(rev) => {
                        close();
                        if custom {
                            dialogs.shader.set(Some(filter_id.clone()));
                        }
                        if FilterUndo::open(&dialogs) {
                            // Over the Filters window or a Properties dialog: it shows
                            // the new filter, keeping what it changed before for Cancel.
                            dialogs.sent(&[added]);
                            dialogs.landed.set(Some((filter_id, rev)));
                        } else if many {
                            dialogs.edit_added(owner.get_value(), filter_id, rev);
                        } else {
                            dialogs.fresh.set(Some(filter_id));
                        }
                    }
                    Err(error) => {
                        // The new shader's pack would be left with no filter.
                        if let Some(pack) = pack {
                            studio.act(&s, Action::PackDelete { pack });
                        }
                        _ = problem.try_set(Some(error.to_string()));
                    }
                }
            });
        })
    };
    let ok = {
        move |_| {
            if blocked() {
                return;
            }
            if let Some(t) = current.get_untracked() {
                add.with_value(|add| add(t));
            }
        }
    };

    let list = move || {
        let list = shown.get();
        if list.is_empty() {
            let text = if types.with(Vec::is_empty) {
                none
            } else {
                "No filters match."
            };
            return view! { <p class="add-filter-none">{text}</p> }.into_any();
        }
        let mut out = Vec::new();
        let mut last: Option<(FilterChain, &'static str)> = None;
        // The chain heads only when the list holds both chains (C15): otherwise each
        // group's eyebrow is enough.
        let both = list.iter().any(|t| t.chain == FilterChain::Video)
            && list.iter().any(|t| t.chain == FilterChain::Audio);
        // An audio chain with no CLAP plugin to offer still shows Plugins, saying where
        // to look, unless a search narrowed the list.
        let mut clap_hint = search.with(String::is_empty)
            && list.iter().any(|t| t.chain == FilterChain::Audio)
            && !list
                .iter()
                .any(|t| t.chain == FilterChain::Audio && t.group == PLUGINS_GROUP);
        for t in list {
            let in_audio = last.is_some_and(|(c, _)| c == FilterChain::Audio);
            if clap_hint && in_audio && (t.chain != FilterChain::Audio || t.group == "Other") {
                out.push(no_clap_plugins(settings));
                clap_hint = false;
            }
            if both && last.map(|(c, _)| c) != Some(t.chain) {
                let (title, icon) = match t.chain {
                    FilterChain::Video => ("Video", "monitor"),
                    FilterChain::Audio => ("Audio", "speaker"),
                };
                out.push(
                    view! { <div class="add-filter-chain"><Icon name=icon size=14 />{title}</div> }
                        .into_any(),
                );
            }
            if last != Some((t.chain, t.group)) {
                out.push(view! { <div class="add-filter-group">{t.group}</div> }.into_any());
            }
            last = Some((t.chain, t.group));
            let kind = t.kind.clone();
            let on = {
                let kind = kind.clone();
                move || current.with(|c| c.as_ref().is_some_and(|c| c.kind == kind))
            };
            let pick = {
                let kind = kind.clone();
                move |_| {
                    picked.set(Some(kind.clone()));
                    scene.set(None);
                    problem.set(None);
                }
            };
            // A double-click adds a type that needs no scene at once.
            let quick = {
                let t = t.clone();
                move |_| {
                    if scene_param.get_untracked().is_none()
                        && !referring.get_untracked()
                        && !full(t.chain)
                    {
                        add.with_value(|add| add(t.clone()));
                    }
                }
            };
            out.push(
                view! {
                    <button
                        type="button"
                        role="option"
                        class="menuitem add-filter-type"
                        class:on=on.clone()
                        aria-selected=move || on().to_string()
                        on:click=pick
                        on:dblclick=quick
                    >
                        <Icon name=group_icon(t.chain, t.group) size=14 />
                        <span class="add-type-name">{t.name.clone()}</span>
                    </button>
                }
                .into_any(),
            );
        }
        if clap_hint && last.is_some_and(|(c, _)| c == FilterChain::Audio) {
            out.push(no_clap_plugins(settings));
        }
        out.collect_view().into_any()
    };

    let editing = studio.selection.with_untracked(|s| s.scene.clone());
    let detail = move || {
        let t = current.get()?;
        let chain_name = match t.chain {
            FilterChain::Video => "Video",
            FilterChain::Audio => "Audio",
        };
        // Its settings' names, as chips.
        let settings = descriptor.with(|d| {
            d.as_ref()
                .map(|d| d.params.iter().map(|p| p.label.clone()).collect::<Vec<_>>())
        });
        let choices = studio.collection.with(|c| {
            c.as_ref()
                .map(|c| owner.with_value(|o| owner_scene_choices(c, o, editing.as_ref())))
                .unwrap_or_default()
        });
        let refer_note = referring.get().then(|| {
            view! {
                <p class="add-note">
                    "A filter on an output can’t use a scene, a source or a bus yet."
                </p>
            }
        });
        let cost_note = (t.chain == FilterChain::Video)
            .then(|| cost.get())
            .flatten()
            .map(|text| view! { <p class="add-note add-filter-cost">{text}</p> });
        let scene_select = scene_param.get().filter(|_| !referring.get()).map(|_| {
            let options = choices
                .into_iter()
                .map(|(id, name)| view! { <option value=id.to_string()>{name}</option> })
                .collect_view();
            view! {
                <label class="field add-filter-scene">
                    <span class="label">"Uses the scene"</span>
                    <select
                        prop:value=move || scene.get().map(|s| s.to_string()).unwrap_or_default()
                        on:change=move |event| {
                            let v = event_target_value(&event);
                            scene.set((!v.is_empty()).then(|| SceneId::new(v)));
                        }
                    >
                        <option value="">"Choose a scene…"</option>
                        {options}
                    </select>
                </label>
            }
        });
        let full_note = full(t.chain).then(|| {
            view! {
                <p class="add-note">
                    {format!("This chain is full: {MAX_CHAIN_FILTERS} filters at most.")}
                </p>
            }
        });
        Some(view! {
            <div class="picker-head">
                <span class="picker-tile"><Icon name=group_icon(t.chain, t.group) size=22 /></span>
                <div class="picker-titles">
                    <span class="picker-title add-filter-title">{t.name.clone()}</span>
                    <span class="picker-meta add-filter-kind">{format!("{chain_name} · {}", t.group)}</span>
                </div>
            </div>
            {(!t.hint.is_empty()).then(|| view! { <p class="picker-desc add-filter-hint">{t.hint}</p> })}
            {scene_select}
            {settings.map(|s| {
                let chips = if s.is_empty() {
                    view! { <span class="picker-none">"None"</span> }.into_any()
                } else {
                    s.into_iter()
                        .map(|label| view! { <li class="chip">{label}</li> })
                        .collect_view()
                        .into_any()
                };
                view! {
                    <div class="add-filter-settings">
                        <span class="eyebrow">"Settings"</span>
                        <ul class="chips" aria-label="Settings">{chips}</ul>
                    </div>
                }
            })}
            {full_note}
            {refer_note}
            {cost_note}
        })
    };

    view! {
        <Modal label="Add filter" class="add-filter" cancel=close>
            <div class="modal-header">
                <div class="modal-titles">
                    <h2 class="modal-title">"Add filter"</h2>
                    <span class="modal-sub filter-pane-sub">{sub}</span>
                </div>
                <button type="button" class="modal-close" aria-label="Close" on:click=move |_| close()>
                    "×"
                </button>
            </div>
            <div class="add-body">
                <div class="add-filter-left">
                    <label class="tree-search add-filter-search">
                        <Icon name="search" size=14 />
                        <input type="text" aria-label="Search filters" placeholder="Search filters" bind:value=search />
                    </label>
                    <div class="add-types" role="listbox" aria-label="Filter type">{list}</div>
                </div>
                <div class="add-detail">
                    {detail}
                    {move || problem.get().map(|e| view! { <p class="problem">{e}</p> })}
                    <p class="callout add-filter-foot"><Icon name="info" size=14 />{foot}</p>
                </div>
            </div>
            <div class="modal-footer">
                <button type="button" class="secondary" on:click=move |_| close()>"Cancel"</button>
                <button type="button" class="primary" data-primary disabled=blocked on:click=ok>
                    "Add filter"
                </button>
            </div>
        </Modal>
    }
}

#[cfg(test)]
mod tests {

    /// A filter whose file failed to load finds the engine's reason by the file it names;
    /// one whose file loaded, or that names none, has none (protocol 0.205).
    #[test]
    fn a_filter_finds_why_its_file_failed() {
        use jstream_control::protocol::{AssetLoad, AssetRoot, FilterAsset};
        let lut = |path: &str| {
            let mut settings = Settings::new();
            settings.insert(
                "lut",
                Reference::Asset {
                    root: AssetRoot::Collection,
                    path: path.into(),
                }
                .to_value(),
            );
            settings
        };
        let assets = [
            FilterAsset {
                root: AssetRoot::Collection,
                path: "bad.cube".into(),
                state: AssetLoad::Failed,
                error: Some("`bad.cube` is not a LUT JStream can read".into()),
            },
            FilterAsset {
                root: AssetRoot::Collection,
                path: "good.cube".into(),
                state: AssetLoad::Loaded,
                error: None,
            },
        ];
        assert_eq!(
            super::failed_file(&lut("bad.cube"), &assets),
            Some("`bad.cube` is not a LUT JStream can read")
        );
        assert_eq!(super::failed_file(&lut("good.cube"), &assets), None);
        assert_eq!(super::failed_file(&lut("other.cube"), &assets), None);
        assert_eq!(super::failed_file(&Settings::new(), &assets), None);
    }

    /// Save as pack… moves a filter to the new kind in its place, with its settings
    /// and off when it was off (#1295).
    #[test]
    fn a_filter_moves_to_a_kind_in_its_place() {
        let owner = FilterOwner::Source {
            source_id: SourceId::new("cam"),
        };
        let mut settings = Settings::new();
        settings.insert("amount", json!(0.25));
        settings.insert("tint", json!("#ff0000ff"));
        settings.insert("gone", json!(3));
        let filter = FilterInfo {
            filter_id: FilterId::new("f1"),
            kind: "custom-1/shader".into(),
            enabled: false,
            settings,
        };
        // The new kind renamed `amount` and retyped `tint`, and has no `gone`.
        let mut kind = descriptor(vec![
            param(
                "mix_amount",
                "Amount",
                float(0.0, 1.0, None, None),
                json!(0.5),
            ),
            param("tint", "Tint", float(0.0, 1.0, None, None), json!(0.5)),
        ]);
        kind.kind_id = "warm/shader".into();
        let renames = [("amount".to_owned(), "mix_amount".to_owned())];
        let edits = move_to_kind(
            &owner,
            FilterChain::Video,
            2,
            &filter,
            FilterId::new("f9"),
            &kind,
            &renames,
        );
        let mut fitted = Settings::new();
        fitted.insert("mix_amount", json!(0.25));
        fitted.insert("tint", Value::Null);
        assert_eq!(
            edits,
            vec![
                Edit::FilterRemove {
                    owner: owner.clone(),
                    filter_id: FilterId::new("f1"),
                },
                Edit::FilterAdd {
                    owner,
                    chain: FilterChain::Video,
                    filter_id: FilterId::new("f9"),
                    kind: "warm/shader".into(),
                    settings: fitted,
                    enabled: Some(false),
                    index: Some(2),
                },
            ]
        );
    }

    use super::*;
    use jstream_control::protocol::{ParamDescriptor, SceneInfo};
    use serde_json::json;

    fn kind_summary(id: &str, name: &str, category: KindCategory) -> KindSummary {
        KindSummary {
            kind_id: id.into(),
            category,
            name: name.into(),
            version: 1,
            quarantined: false,
        }
    }

    /// Each catalogue group has its own icon, and an unknown one the funnel (C15).
    #[test]
    fn each_group_has_an_icon() {
        for group in VIDEO_GROUPS {
            assert!(!group_icon(FilterChain::Video, group).is_empty());
        }
        assert_eq!(
            group_icon(FilterChain::Video, "Color and keying"),
            "palette"
        );
        assert_eq!(group_icon(FilterChain::Audio, "Plugins"), "wrench");
        assert_eq!(group_icon(FilterChain::Audio, "Effect packs"), "cube");
        assert_eq!(group_icon(FilterChain::Video, "Other"), "funnel");
        assert_eq!(
            group_icon(FilterChain::Video, "Levels and dynamics"),
            "funnel"
        );
        let icons: HashSet<_> = AUDIO_GROUPS
            .iter()
            .map(|g| group_icon(FilterChain::Audio, g))
            .collect();
        assert_eq!(icons.len(), AUDIO_GROUPS.len(), "Other is the only funnel");
    }

    /// Only a kind `kind.list` marks quarantined shows the badge and its Re-enable; a
    /// kind it doesn't list isn't quarantined.
    #[test]
    fn a_quarantined_kind_is_marked() {
        let mut held = kind_summary("fx/blur", "Blur", KindCategory::VideoFilter);
        held.quarantined = true;
        let kinds = [
            held,
            kind_summary("fx/glow", "Glow", KindCategory::VideoFilter),
        ];
        assert!(quarantined(&kinds, "fx/blur"));
        assert!(!quarantined(&kinds, "fx/glow"));
        assert!(!quarantined(&kinds, "fx/gone"));
        assert!(!quarantined(&[], "fx/blur"));
    }

    fn param(id: &str, label: &str, ty: ParamType, default: Value) -> ParamDescriptor {
        ParamDescriptor {
            warning: None,
            id: id.into(),
            ty,
            default,
            label: label.into(),
            description: None,
            group: None,
            advanced: false,
            visible_if: None,
            live: true,
        }
    }

    fn float(min: f64, max: f64, step: Option<f64>, unit: Option<&str>) -> ParamType {
        ParamType::Float {
            min: Some(min),
            max: Some(max),
            step,
            unit: unit.map(str::to_owned),
        }
    }

    fn descriptor(params: Vec<ParamDescriptor>) -> KindDescriptor {
        KindDescriptor {
            kind_id: "f".into(),
            category: KindCategory::VideoFilter,
            name: "F".into(),
            version: 1,
            video: true,
            audio: false,
            max_outset_px: None,
            params,
        }
    }

    /// Add filter offers a new custom shader to any owner with a video chain, last in
    /// Effect packs (#1232).
    #[test]
    fn a_custom_shader_is_offered_last_in_effect_packs() {
        use KindCategory::{AudioFilter, VideoFilter};
        let kinds = vec![
            kind_summary("gain", "Gain", AudioFilter),
            kind_summary("sharpen", "Sharpen", VideoFilter),
            kind_summary("crt/scanlines", "Scanlines", VideoFilter),
            kind_summary("odd", "Odd one", VideoFilter),
        ];
        let all = with_custom(catalogue(&kinds, true, true), true);
        let shape: Vec<(&str, &str)> = all.iter().map(|t| (t.group, t.name.as_str())).collect();
        assert_eq!(
            shape,
            vec![
                ("Detail", "Sharpen"),
                ("Effect packs", "Scanlines"),
                ("Effect packs", "Custom shader"),
                ("Other", "Odd one"),
                ("Levels and dynamics", "Gain"),
            ]
        );
        assert_eq!(all[2].kind, NEW_SHADER);
        assert!(with_custom(Vec::new(), true).is_empty());
        let only_video = with_custom(catalogue(&kinds[1..2], true, false), true);
        assert_eq!(only_video.last().map(|t| t.kind.as_str()), Some(NEW_SHADER));
        let audio = with_custom(catalogue(&kinds, false, true), false);
        assert!(audio.iter().all(|t| t.kind != NEW_SHADER));
        assert!(type_matches(&all[2], "wgsl"));
    }

    /// A custom shader opens the Filters window, where its editor is, whatever its
    /// number of settings.
    #[test]
    fn a_custom_shader_opens_the_window() {
        let mut kind = descriptor(vec![]);
        kind.kind_id = "custom-1/shader".into();
        assert_eq!(opens(&kind), Opens::Dialog);
    }

    #[test]
    fn the_catalogue_follows_the_prototypes_groups_video_first() {
        use KindCategory::{AudioFilter, Source, VideoFilter};
        let kinds = vec![
            kind_summary("gain", "Gain", AudioFilter),
            kind_summary("delay", "Delay", AudioFilter),
            kind_summary("scroll", "Scroll", VideoFilter),
            kind_summary("sharpen", "Sharpen", VideoFilter),
            kind_summary("color_correction", "Color correction", VideoFilter),
            kind_summary("crt/scanlines", "Scanlines", VideoFilter),
            kind_summary("odd", "Odd one", VideoFilter),
            kind_summary("color", "Color", Source),
        ];
        let all = catalogue(&kinds, true, true);
        let shape: Vec<(&str, &str)> = all.iter().map(|t| (t.group, t.name.as_str())).collect();
        assert_eq!(
            shape,
            vec![
                ("Color and keying", "Color correction"),
                ("Detail", "Sharpen"),
                ("Motion and timing", "Scroll"),
                ("Effect packs", "Scanlines"),
                ("Other", "Odd one"),
                ("Levels and dynamics", "Gain"),
                ("Timing", "Audio delay"),
            ]
        );
        // Only the chains the source has.
        assert!(
            catalogue(&kinds, false, true)
                .iter()
                .all(|t| t.chain == FilterChain::Audio)
        );
        assert!(
            catalogue(&kinds, true, false)
                .iter()
                .all(|t| t.chain == FilterChain::Video)
        );
        // The prototype's name, else the engine's, else the kind ID.
        assert_eq!(filter_name(&kinds, "delay"), "Audio delay");
        assert_eq!(filter_name(&kinds, "odd"), "Odd one");
        assert_eq!(filter_name(&[], "sharpen"), "Sharpen");
        assert_eq!(filter_name(&[], "mystery"), "mystery");
        assert_eq!(
            filter_name(&kinds, "color"),
            "color",
            "a source kind isn't a filter"
        );
    }

    /// A CLAP plugin's kind is offered under Plugins, by the plugin's name, after
    /// the built-in audio kinds, for any owner with an audio chain (FL-08).
    #[test]
    fn clap_plugins_are_offered_under_plugins() {
        use KindCategory::AudioFilter;
        let kinds = vec![
            kind_summary("clap/com.tdr.nova", "TDR Nova", AudioFilter),
            kind_summary("gain", "Gain", AudioFilter),
            kind_summary(
                "clap/org.airwindows.consolidated",
                "Airwindows",
                AudioFilter,
            ),
        ];
        let all = catalogue(&kinds, false, true);
        let shape: Vec<(&str, &str, &str)> = all
            .iter()
            .map(|t| (t.group, t.name.as_str(), t.hint))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("Levels and dynamics", "Gain", "Turn it up or down"),
                ("Plugins", "Airwindows", "A CLAP audio effect"),
                ("Plugins", "TDR Nova", "A CLAP audio effect"),
            ]
        );
        assert!(type_matches(&all[2], "clap"), "found by its hint");
        assert!(type_matches(&all[2], "plugins"), "and by its group");
        assert_eq!(filter_name(&kinds, "clap/com.tdr.nova"), "TDR Nova");
    }

    #[test]
    fn the_search_matches_name_hint_and_group() {
        let t = filter_type("chroma_key", FilterChain::Video, None);
        assert!(type_matches(&t, ""));
        assert!(type_matches(&t, "CHROMA"));
        assert!(type_matches(&t, "green"));
        assert!(type_matches(&t, "keying"));
        assert!(!type_matches(&t, "blur"));
    }

    #[test]
    fn few_settings_open_in_place_and_more_in_the_dialog() {
        let p = |id: &str| param(id, id, ParamType::Bool, json!(false));
        assert_eq!(opens(&descriptor(vec![])), Opens::Nothing);
        assert_eq!(opens(&descriptor(vec![p("a")])), Opens::InPlace);
        assert_eq!(
            opens(&descriptor(vec![p("a"), p("b"), p("c")])),
            Opens::InPlace
        );
        assert_eq!(
            opens(&descriptor(vec![p("a"), p("b"), p("c"), p("d")])),
            Opens::Dialog
        );
    }

    #[test]
    fn numbers_show_their_steps_decimals_a_true_minus_and_their_unit() {
        assert_eq!(number_text(&json!(0.2), Some(0.05), false, None), "0.20");
        assert_eq!(
            number_text(&json!(-6), Some(0.5), false, Some("dB")),
            "−6.0 dB"
        );
        assert_eq!(number_text(&json!(40), Some(1.0), false, Some("%")), "40%");
        assert_eq!(number_text(&json!(-0.0), Some(0.5), false, None), "0.0");
        assert_eq!(
            number_text(&json!(1.25), None, false, Some("ms")),
            "1.25 ms"
        );
        assert_eq!(number_text(&json!(1.5), None, false, None), "1.5");
        assert_eq!(number_text(&json!(24), None, true, Some("px")), "24 px");
        assert_eq!(number_text(&json!(-180), None, true, Some("°")), "−180°");
    }

    #[test]
    fn a_summary_shows_one_value_changed_values_or_defaults() {
        let gain = descriptor(vec![param(
            "gain_db",
            "Gain",
            float(-96.0, 24.0, Some(0.5), Some("dB")),
            json!(0.0),
        )]);
        let mut s = Settings::new();
        assert_eq!(summary(&gain, &s, |_| None), Summary::Text("0.0 dB".into()));
        s.insert("gain_db", json!(-6.0));
        assert_eq!(
            summary(&gain, &s, |_| None),
            Summary::Text("−6.0 dB".into())
        );

        let shadow = descriptor(vec![
            param(
                "x",
                "Offset X",
                float(-200.0, 200.0, Some(1.0), Some("px")),
                json!(6.0),
            ),
            param(
                "y",
                "Offset Y",
                float(-200.0, 200.0, Some(1.0), Some("px")),
                json!(8.0),
            ),
            param(
                "blur",
                "Blur",
                float(0.0, 200.0, Some(1.0), Some("px")),
                json!(16.0),
            ),
            param(
                "color",
                "Color",
                ParamType::Color { alpha: false },
                json!("#0f1115"),
            ),
        ]);
        let mut s = Settings::new();
        assert_eq!(
            summary(&shadow, &s, |_| None),
            Summary::Text("defaults".into())
        );
        s.insert("color", json!("#ffffff"));
        assert_eq!(
            summary(&shadow, &s, |_| None),
            Summary::Text("defaults".into()),
            "only numbers are summarised"
        );
        s.insert("y", json!(-4.0));
        s.insert("blur", json!(30.0));
        s.insert("x", json!(6.0));
        assert_eq!(
            summary(&shadow, &s, |_| None),
            Summary::Text("Offset Y −4 px · Blur 30 px".into())
        );
        assert_eq!(summary(&descriptor(vec![]), &s, |_| None), Summary::Empty);
    }

    #[test]
    fn a_scene_input_filter_summarises_its_scene() {
        let mask = descriptor(vec![
            param("scene", "Scene", ParamType::Scene, Value::Null),
            param("invert", "Invert", ParamType::Bool, json!(false)),
        ]);
        let mut s = Settings::new();
        assert_eq!(summary(&mask, &s, |_| None), Summary::NoScene);
        s.insert(
            "scene",
            Reference::Scene {
                scene_id: SceneId::new("cam"),
            }
            .to_value(),
        );
        let name = |id: &SceneId| (id.as_str() == "cam").then(|| "Cam shape".to_owned());
        assert_eq!(summary(&mask, &s, name), Summary::Scene("Cam shape".into()));
        assert_eq!(summary(&mask, &s, |_| None), Summary::Scene("cam".into()));
    }

    #[test]
    fn a_source_has_the_chains_its_kind_makes() {
        let source = |kind: SourceKind, audio: bool| SourceInfo {
            source_id: SourceId::new("s"),
            name: "S".into(),
            kind,
            settings: Settings::new(),
            duplicated_from: None,
            audio: audio.then_some(jstream_control::protocol::SourceAudio {
                enabled: true,
                follow: jstream_control::protocol::AudioFollow::Always,
                gain_db: jstream_control::protocol::Finite32::ZERO,
                muted: false,
            }),
            filters: Default::default(),
            meta: Default::default(),
        };
        let builtin = |k: &str| SourceKind::Builtin { kind: k.into() };
        assert_eq!(chains_of(&source(builtin("color"), false)), (true, false));
        assert_eq!(chains_of(&source(builtin("media"), true)), (true, true));
        assert_eq!(
            chains_of(&source(builtin("audio_input"), true)),
            (false, true)
        );
        let nested = SourceKind::Scene {
            scene_id: SceneId::new("x"),
        };
        assert_eq!(chains_of(&source(nested, true)), (true, false));
    }

    #[test]
    fn scene_inputs_offer_scenes_that_dont_show_the_source() {
        use jstream_control::protocol::{
            Crop, Finite32, ItemInfo, ItemTransform, PlacementForm, SceneRole,
        };
        let item = |source: &str| ItemInfo {
            motion: Default::default(),
            item_id: format!("i-{source}").as_str().into(),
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
        let scene = |id: &str, items: Vec<ItemInfo>| SceneInfo {
            overrides: Vec::new(),
            filters: Default::default(),
            variant_of: None,
            scene_id: id.into(),
            name: id.to_uppercase(),
            role: SceneRole::Scene,
            folder: None,
            meta: Default::default(),
            options: Default::default(),
            camera_anchor: None,
            camera_motion: Vec::new(),
            ptz_shots: Vec::new(),
            camera_follow: None,
            timelines: Vec::new(),
            items,
            transition_in: None,
            transition_out: None,
            camera: None,
        };
        let collection = Collection {
            scenes: vec![
                scene("main", vec![item("cam")]),
                scene("shape", vec![]),
                scene("other", vec![item("cam")]),
                scene("logo", vec![item("logo")]),
            ],
            ..Collection::default()
        };
        let choices: Vec<String> = scene_choices(
            &collection,
            Some(&SceneId::new("logo")),
            &SourceId::new("cam"),
        )
        .into_iter()
        .map(|(_, name)| name)
        .collect();
        assert_eq!(choices, ["SHAPE"]);
    }

    /// A scene's chain (FL-06): a keyframe shows its parent's, and a scene input on it
    /// leaves out the scene and every scene whose picture holds it.
    #[test]
    fn a_scene_shows_its_own_chain_and_its_inputs_leave_out_what_holds_it() {
        use jstream_control::protocol::{
            Crop, Finite32, ItemInfo, ItemTransform, PlacementForm, SceneRole,
        };
        let item = |source: &str| ItemInfo {
            motion: Default::default(),
            item_id: format!("i-{source}").as_str().into(),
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
        let scene = |id: &str, items: Vec<ItemInfo>, variant_of: Option<&str>| SceneInfo {
            overrides: Vec::new(),
            filters: Default::default(),
            variant_of: variant_of.map(SceneId::new),
            scene_id: id.into(),
            name: id.to_uppercase(),
            role: SceneRole::Scene,
            folder: None,
            meta: Default::default(),
            options: Default::default(),
            camera_anchor: None,
            camera_motion: Vec::new(),
            ptz_shots: Vec::new(),
            camera_follow: None,
            timelines: Vec::new(),
            items,
            transition_in: None,
            transition_out: None,
            camera: None,
        };
        let nested = |id: &str, scene_id: &str| SourceInfo {
            source_id: SourceId::new(id),
            name: id.into(),
            kind: SourceKind::Scene {
                scene_id: SceneId::new(scene_id),
            },
            settings: Settings::new(),
            duplicated_from: None,
            audio: None,
            filters: Default::default(),
            meta: Default::default(),
        };
        // `outer` nests `middle`, which nests `cam`; `cam-close` is a keyframe of `cam`.
        let collection = Collection {
            scenes: vec![
                scene("cam", vec![item("webcam")], None),
                scene("cam-close", vec![], Some("cam")),
                scene("middle", vec![item("n-cam")], None),
                scene("outer", vec![item("n-middle")], None),
                scene("shape", vec![], None),
            ],
            sources: vec![nested("n-cam", "cam"), nested("n-middle", "middle")],
            ..Collection::default()
        };
        let cam = scene_owner(&collection, &SceneId::new("cam"));
        assert_eq!(
            scene_owner(&collection, &SceneId::new("cam-close")),
            cam,
            "a keyframe shows its parent's chain"
        );
        assert_eq!(owner_chains(&collection, &cam), (true, false));
        assert_eq!(owner_name(&collection, &cam), "CAM");
        assert_eq!(
            owner_note(&collection, &cam),
            "Scene filters apply to the whole scene, top to bottom."
        );
        assert!(collection.chains(&cam).is_some());

        let names = |owner: &FilterOwner| -> Vec<String> {
            owner_scene_choices(&collection, owner, None)
                .into_iter()
                .map(|(_, name)| name)
                .collect()
        };
        assert_eq!(names(&cam), ["SHAPE"]);
        let middle = scene_owner(&collection, &SceneId::new("middle"));
        assert_eq!(names(&middle), ["CAM", "CAM-CLOSE", "SHAPE"]);
        // A source's choices are still [`scene_choices`]'.
        let webcam = FilterOwner::Source {
            source_id: SourceId::new("webcam"),
        };
        assert_eq!(
            owner_scene_choices(&collection, &webcam, None),
            scene_choices(&collection, None, &SourceId::new("webcam"))
        );
    }

    /// An item's effects (FL-09, ADR-0065): its video chain, named by its source, with
    /// scene inputs that leave out every scene whose picture holds the item's scene.
    #[test]
    fn an_item_shows_its_effects_and_its_inputs_leave_out_what_holds_its_scene() {
        use jstream_control::protocol::{
            Crop, Finite32, ItemInfo, ItemTransform, PlacementForm, SceneRole,
        };
        let item = |source: &str, effects: Vec<FilterInfo>| ItemInfo {
            motion: Default::default(),
            item_id: format!("i-{source}").as_str().into(),
            source_id: source.into(),
            placement: PlacementForm::Legacy,
            transform: ItemTransform::IDENTITY,
            geometry: None,
            crop: Crop::NONE,
            visible: true,
            effects,
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: jstream_control::protocol::ItemTransition::default(),
            locked: false,
            effects_space: jstream_protocol::EffectsSpace::Box,
        };
        let scene = |id: &str, items: Vec<ItemInfo>| SceneInfo {
            overrides: Vec::new(),
            filters: Default::default(),
            variant_of: None,
            scene_id: id.into(),
            name: id.to_uppercase(),
            role: SceneRole::Scene,
            folder: None,
            meta: Default::default(),
            options: Default::default(),
            camera_anchor: None,
            camera_motion: Vec::new(),
            ptz_shots: Vec::new(),
            camera_follow: None,
            timelines: Vec::new(),
            items,
            transition_in: None,
            transition_out: None,
            camera: None,
        };
        let source = |id: &str, kind: SourceKind| SourceInfo {
            source_id: SourceId::new(id),
            name: format!("{id} source"),
            kind,
            settings: Settings::new(),
            duplicated_from: None,
            audio: None,
            filters: Default::default(),
            meta: Default::default(),
        };
        let vignette = FilterInfo {
            filter_id: FilterId::new("v"),
            kind: "vignette".into(),
            enabled: true,
            settings: Settings::new(),
        };
        // `outer` nests `middle`, which places the webcam with a vignette on it.
        let collection = Collection {
            scenes: vec![
                scene(
                    "middle",
                    vec![item("webcam", vec![vignette.clone()]), item("mic", vec![])],
                ),
                scene("outer", vec![item("n-middle", vec![])]),
                scene("shape", vec![]),
            ],
            sources: vec![
                source(
                    "webcam",
                    SourceKind::Builtin {
                        kind: "color".into(),
                    },
                ),
                source(
                    "mic",
                    SourceKind::Builtin {
                        kind: "audio_input".into(),
                    },
                ),
                source(
                    "n-middle",
                    SourceKind::Scene {
                        scene_id: SceneId::new("middle"),
                    },
                ),
            ],
            ..Collection::default()
        };
        let owner = |id: &str| FilterOwner::Item {
            item_id: ItemId::new(id),
        };
        let cam = owner("i-webcam");
        let chains = collection.chains(&cam).expect("the item's effects");
        assert_eq!(chains.video, [vignette]);
        assert!(chains.audio.is_empty());
        assert_eq!(owner_chains(&collection, &cam), (true, false));
        assert_eq!(owner_name(&collection, &cam), "webcam source");
        assert_eq!(
            owner_note(&collection, &cam),
            "Only this item, after its crop, top to bottom."
        );
        assert_eq!(
            owner_foot(&cam),
            "Applies to this item only, after its crop."
        );
        assert_eq!(
            add_sub(&cam, "webcam source"),
            "For this item of “webcam source”"
        );
        let names: Vec<String> = owner_scene_choices(&collection, &cam, None)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names, ["SHAPE"], "middle is its scene, outer nests it");
        // An audio-only item has no picture, so no effects to show.
        assert_eq!(owner_chains(&collection, &owner("i-mic")), (false, false));
        // An item that's gone has none.
        assert!(collection.chains(&owner("gone")).is_none());
        assert_eq!(owner_chains(&collection, &owner("gone")), (false, false));
        assert!(owner_scene_choices(&collection, &owner("gone"), None).is_empty());
        // Its chain reads as item filters (C14).
        assert_eq!(
            chain_head(true, FilterChain::Video),
            ("Video", "monitor", "No item filters.")
        );
        assert_eq!(chain_head(false, FilterChain::Video).0, "Video");
        assert_eq!(count_text(1), "1 filter");
        assert_eq!(count_text(3), "3 filters");
        assert_eq!(count_text(0), "0 filters");

        // The Filters window's scopes: the item's source, its effects and the scene, so
        // each is one click away, whichever of them it opened on.
        let webcam = FilterOwner::Source {
            source_id: SourceId::new("webcam"),
        };
        let middle = SceneId::new("middle");
        let scene_chain = FilterOwner::Scene {
            scene_id: middle.clone(),
        };
        let item_id = ItemId::new("i-webcam");
        let scopes = window_scopes(&collection, &webcam, Some(&middle), Some(&item_id));
        assert_eq!(
            scopes,
            [
                ("Source", webcam.clone()),
                ("This item", cam.clone()),
                ("Scene", scene_chain.clone()),
            ]
        );
        assert_eq!(
            window_scopes(&collection, &scene_chain, Some(&middle), Some(&item_id)),
            scopes
        );
        // An audio-only item has no effects tab.
        let mic = ItemId::new("i-mic");
        let mic_source = FilterOwner::Source {
            source_id: SourceId::new("mic"),
        };
        assert_eq!(
            window_scopes(&collection, &mic_source, Some(&middle), Some(&mic)),
            [
                ("Source", mic_source.clone()),
                ("Scene", scene_chain.clone())
            ]
        );
        // With no item selected, a scene's chain stands with the scene alone; an owner
        // that is none of the tabs (the program output) is shown alone.
        assert_eq!(
            window_scopes(&collection, &scene_chain, Some(&middle), None),
            [("Scene", scene_chain.clone())]
        );
        assert_eq!(
            window_scopes(
                &collection,
                &FilterOwner::Master,
                Some(&middle),
                Some(&item_id)
            ),
            [("Output", FilterOwner::Master)]
        );
        // What the window shows above each: the webcam source itself, the scene for the
        // scene's chain and for the item's effects, nothing for an audio-only source or
        // the program.
        assert_eq!(
            shown_by(&collection, &webcam),
            Some(Shows::Source(SourceId::new("webcam")))
        );
        assert_eq!(
            shown_by(&collection, &scene_chain),
            Some(Shows::Scene(middle.clone()))
        );
        assert_eq!(
            shown_by(&collection, &cam),
            Some(Shows::Scene(middle.clone()))
        );
        assert_eq!(shown_by(&collection, &mic_source), None);
        assert_eq!(shown_by(&collection, &FilterOwner::Master), None);
    }

    /// An item's effects in a keyframe scene (FL-09, ADR-0088): the keyframe's owner, which
    /// reads the item's own effects until the keyframe overrides them, and whose scene
    /// inputs leave out every scene whose picture holds the keyframe.
    #[test]
    fn a_keyframe_shows_an_items_effects_as_it_overrides_them() {
        use jstream_control::protocol::{
            Crop, Finite32, ItemInfo, ItemOverride, ItemTransform, PlacementForm, SceneRole,
        };
        let vignette = FilterInfo {
            filter_id: FilterId::new("v"),
            kind: "vignette".into(),
            enabled: true,
            settings: Settings::new(),
        };
        let item = ItemInfo {
            motion: Default::default(),
            item_id: "i-cam".into(),
            source_id: "cam".into(),
            placement: PlacementForm::Legacy,
            transform: ItemTransform::IDENTITY,
            geometry: None,
            crop: Crop::NONE,
            visible: true,
            effects: vec![vignette.clone()],
            opacity: Finite32::ONE,
            blend: Default::default(),
            transition: jstream_control::protocol::ItemTransition::default(),
            locked: false,
            effects_space: jstream_protocol::EffectsSpace::Box,
        };
        let scene = |id: &str, variant_of: Option<&str>, overrides: Vec<ItemOverride>| {
            let items = match variant_of {
                None if id == "main" => vec![item.clone()],
                None => Vec::new(),
                Some(_) => crate::store::shown_items(std::slice::from_ref(&item), &overrides),
            };
            SceneInfo {
                overrides,
                filters: Default::default(),
                variant_of: variant_of.map(SceneId::new),
                scene_id: id.into(),
                name: id.to_uppercase(),
                role: SceneRole::Scene,
                folder: None,
                meta: Default::default(),
                options: Default::default(),
                camera_anchor: None,
                camera_motion: Vec::new(),
                ptz_shots: Vec::new(),
                camera_follow: None,
                timelines: Vec::new(),
                items,
                transition_in: None,
                transition_out: None,
                camera: None,
            }
        };
        let own = |effects: Option<Vec<FilterInfo>>| ItemOverride {
            motion: Default::default(),
            timing: None,
            item_id: "i-cam".into(),
            geometry: None,
            transform: None,
            crop: None,
            visible: None,
            opacity: None,
            effects,
        };
        let collection = Collection {
            scenes: vec![
                scene("main", None, Vec::new()),
                scene("follows", Some("main"), Vec::new()),
                scene("bare", Some("main"), vec![own(Some(Vec::new()))]),
                scene("other", None, Vec::new()),
            ],
            sources: vec![SourceInfo {
                source_id: SourceId::new("cam"),
                name: "Camera".into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
                audio: None,
                filters: Default::default(),
                meta: Default::default(),
            }],
            ..Collection::default()
        };
        let keyframe = |scene: &str| FilterOwner::Keyframe {
            scene_id: SceneId::new(scene),
            item_id: ItemId::new("i-cam"),
        };
        let cam = ItemId::new("i-cam");
        // In its own scene, or with no scene, the item's own effects.
        let item_owner = FilterOwner::Item {
            item_id: cam.clone(),
        };
        assert_eq!(
            effects_owner(&collection, Some(&SceneId::new("main")), &cam),
            Some((item_owner.clone(), None))
        );
        assert_eq!(
            effects_owner(&collection, None, &cam),
            Some((item_owner, None))
        );
        // A keyframe that follows the item reads its own effects.
        assert_eq!(
            effects_owner(&collection, Some(&SceneId::new("follows")), &cam),
            Some((keyframe("follows"), Some(false)))
        );
        let chains = collection
            .chains(&keyframe("follows"))
            .expect("its effects");
        assert_eq!(chains.video, std::slice::from_ref(&vignette));
        // What the Filters window's Cancel counts as following (#1028): only a keyframe
        // with no effects override. Once an add made before the window gives the
        // keyframe its own (here `bare`), the window adopting it stops counting it.
        let owners = [
            keyframe("follows"),
            keyframe("bare"),
            FilterOwner::Item {
                item_id: cam.clone(),
            },
        ];
        assert_eq!(
            following_keyframes(&collection, &owners),
            [keyframe("follows")]
        );
        assert!(following_keyframes(&collection, [&keyframe("bare")]).is_empty());
        // The window opened on an add to `follows` the store didn't hold yet, so listed
        // it as following. Adopting the add on a state that still follows keeps it
        // listed; on one where the add gave the keyframe its own effects, it drops it,
        // and Cancel then puts the chain back filter by filter, keeping the add.
        let mut following = vec![keyframe("follows")];
        adopt_following(&mut following, &collection, &keyframe("follows"));
        assert_eq!(following, [keyframe("follows")]);
        let fresh = FilterInfo {
            filter_id: FilterId::new("new"),
            ..vignette.clone()
        };
        let mut added = collection.clone();
        added.scenes[1] = scene(
            "follows",
            Some("main"),
            vec![own(Some(vec![vignette.clone(), fresh.clone()]))],
        );
        adopt_following(&mut following, &added, &keyframe("follows"));
        assert!(following.is_empty());
        let mut amount = Settings::new();
        amount.insert("amount", json!(0.9));
        let log = [Edit::FilterSetSettings {
            owner: keyframe("follows"),
            filter_id: FilterId::new("new"),
            patch: amount,
        }];
        let opened = [(
            keyframe("follows"),
            FilterChains {
                video: vec![vignette.clone(), fresh.clone()],
                ..FilterChains::default()
            },
        )];
        let edits = window_restore(&opened, &log, &following, |_, _| Some(fresh.clone()));
        assert!(
            !edits.iter().any(|e| matches!(
                e,
                Edit::ItemClearOverride { .. } | Edit::FilterRemove { .. }
            )),
            "{edits:?}"
        );
        // One that overrides them with none reads none.
        assert_eq!(
            effects_owner(&collection, Some(&SceneId::new("bare")), &cam),
            Some((keyframe("bare"), Some(true)))
        );
        let chains = collection.chains(&keyframe("bare")).expect("its effects");
        assert!(chains.video.is_empty());
        // A scene that isn't a keyframe, or one that doesn't show the item, has none.
        assert!(collection.chains(&keyframe("main")).is_none());
        assert!(collection.chains(&keyframe("other")).is_none());
        let owner = keyframe("follows");
        assert_eq!(owner_chains(&collection, &owner), (true, false));
        assert_eq!(owner_name(&collection, &owner), "Camera");
        assert_eq!(
            owner_note(&collection, &owner),
            "Only this item in this keyframe, after its crop, top to bottom."
        );
        assert_eq!(
            owner_foot(&owner),
            "Applies to this item in this keyframe only."
        );
        assert_eq!(
            add_sub(&owner, "Camera"),
            "For this item of “Camera” in this keyframe"
        );
        // Its scene inputs leave out only what holds the keyframe: itself.
        let mut names: Vec<String> = owner_scene_choices(&collection, &owner, None)
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        names.sort();
        let mut want: Vec<String> = collection
            .listed_scenes()
            .filter(|s| s.scene_id != SceneId::new("follows"))
            .map(|s| s.name.clone())
            .collect();
        want.sort();
        assert_eq!(names, want);
        assert!(names.contains(&"MAIN".to_string()), "{names:?}");
    }

    /// The vignette is a Style filter with the prototype's kind of hint (#862).
    #[test]
    fn the_vignette_is_offered_under_style() {
        let kinds = [kind_summary(
            "vignette",
            "Vignette",
            KindCategory::VideoFilter,
        )];
        let all = catalogue(&kinds, true, false);
        assert_eq!(
            all,
            [FilterType {
                kind: "vignette".into(),
                chain: FilterChain::Video,
                group: "Style",
                name: "Vignette".into(),
                hint: "Darken or tint the edges",
            }]
        );
    }

    #[test]
    fn the_program_output_and_outputs_show_their_chains() {
        use jstream_control::protocol::{OutputId, OutputInfo, RecordContainer};
        let output = |id: &str, kind: OutputKind| OutputInfo {
            output_id: id.into(),
            kind,
            encoder_profile: None,
            filters: Default::default(),
            video_mix: None,
            audio_buses: vec![jstream_protocol::BusId::master()],
        };
        let collection = Collection {
            outputs: vec![
                output(
                    "rec",
                    OutputKind::Record {
                        path: "/tmp/a.mp4".into(),
                        container: RecordContainer::Mp4,
                        folder: false,
                    },
                ),
                output("cam", OutputKind::VirtualCam),
            ],
            ..Collection::default()
        };
        let out = |id: &str| FilterOwner::Output {
            output_id: OutputId::new(id),
        };
        let master = FilterOwner::Master;
        assert_eq!(owner_chains(&collection, &master), (true, true));
        assert_eq!(owner_name(&collection, &master), "Program output");
        assert_eq!(
            owner_note(&collection, &master),
            "Master chain: applies to everything leaving JStream."
        );
        assert_eq!(owner_chains(&collection, &out("rec")), (true, true));
        assert_eq!(owner_name(&collection, &out("rec")), "rec");
        assert_eq!(
            owner_note(&collection, &out("rec")),
            "Only this output, after the program filters."
        );
        // The virtual camera has no sound, so a video chain only.
        assert_eq!(owner_chains(&collection, &out("cam")), (true, false));
        assert_eq!(
            owner_note(&collection, &out("cam")),
            "Only this output, after the program filters. No sound."
        );
        assert_eq!(owner_chains(&collection, &out("gone")), (false, false));
        assert!(collection.chains(&out("gone")).is_none());
        assert!(collection.chains(&master).is_some());
        assert_eq!(own_source(&master), SourceId::new(""));
    }

    /// A kind whose settings name a scene, a source or a bus refers; the Add filter
    /// dialog keeps it off the master's and outputs' chains (ADR-0080). One that names
    /// only a file (Apply LUT) doesn't.
    #[test]
    fn a_kind_with_a_reference_setting_refers() {
        let kind = |params| KindDescriptor {
            kind_id: "k".into(),
            category: KindCategory::VideoFilter,
            name: "K".into(),
            version: 1,
            video: true,
            audio: false,
            params,
            max_outset_px: None,
        };
        assert!(!refers(&kind(vec![param(
            "amount",
            "Amount",
            float(0.0, 1.0, None, None),
            json!(0.5)
        )])));
        assert!(refers(&kind(vec![param(
            "scene",
            "Scene",
            ParamType::Scene,
            Value::Null
        )])));
        assert!(refers(&kind(vec![param(
            "audio",
            "Audio",
            ParamType::Bus,
            Value::Null
        )])));
        assert!(!refers(&kind(vec![param(
            "lut",
            "LUT file",
            ParamType::Asset {
                accept: vec!["cube".into(), "png".into()],
            },
            Value::Null
        )])));
    }

    /// A double-click opens the row its first click landed on, within the window (#984).
    #[test]
    fn a_double_click_opens_the_row_its_first_click_landed_on() {
        let gain = Target {
            owner: FilterOwner::Master,
            filter_id: FilterId::new("gain"),
        };
        let clicked = Some((gain.clone(), 1000.0));
        // Wherever the second click landed, the first click's row opens.
        assert_eq!(double_click_target(clicked.as_ref(), 1250.0), Some(&gain));
        assert_eq!(double_click_target(clicked.as_ref(), 1800.0), Some(&gain));
        // Too late, before it, or with no click on a row: nothing opens.
        assert_eq!(double_click_target(clicked.as_ref(), 1801.0), None);
        assert_eq!(double_click_target(clicked.as_ref(), 999.0), None);
        assert_eq!(double_click_target(None, 1000.0), None);
    }

    /// The cost of an output's first video filter names the sessions in use, and says
    /// when it takes effect for a running output (ADR-0080 §3).
    #[test]
    fn the_first_video_filter_states_its_cost() {
        assert_eq!(
            first_video_cost(true, 1, false),
            "A video filter gives this output its own GPU pass and encoder session, even \
             while the filter is off. Encoder sessions in use now: 1."
        );
        assert!(first_video_cost(true, 0, false).ends_with("in use now: 0."));
        assert!(first_video_cost(true, 2, true).ends_with("the next time this output starts."));
        // A virtual camera opens no encoder session, so its filter costs a pass only.
        let camera = first_video_cost(false, 2, false);
        assert!(camera.contains("its own GPU pass") && camera.contains("no encoder session"));
        assert!(!camera.contains("in use now"));
    }

    /// Cancel in the Filters window on an item's effects in a keyframe that followed the
    /// item's own as it opened (#1028, ADR-0088): the window's first edit gave the
    /// keyframe its own effects, so Cancel clears that override rather than putting its
    /// filters back. A keyframe that had its own effects already is put back as any
    /// chain is, and a following one the window didn't edit is left alone.
    #[test]
    fn window_restore_makes_a_keyframe_follow_the_item_again() {
        let keyframe = |scene: &str| FilterOwner::Keyframe {
            scene_id: SceneId::new(scene),
            item_id: ItemId::new("itm_cam"),
        };
        let filter = FilterInfo {
            filter_id: FilterId::new("a"),
            kind: "sharpen".into(),
            enabled: true,
            settings: Settings::new(),
        };
        let chains = FilterChains {
            video: vec![filter.clone()],
            ..FilterChains::default()
        };
        let opened = vec![
            (keyframe("scn_follows"), chains.clone()),
            (keyframe("scn_own"), chains.clone()),
            (keyframe("scn_untouched"), chains),
        ];
        let following = [keyframe("scn_follows"), keyframe("scn_untouched")];
        let switch = |owner: FilterOwner| Edit::FilterSetEnabled {
            owner,
            filter_id: FilterId::new("a"),
            enabled: false,
        };
        let log = vec![switch(keyframe("scn_follows")), switch(keyframe("scn_own"))];
        let edits = window_restore(&opened, &log, &following, |_, _| Some(filter.clone()));
        assert_eq!(
            edits,
            vec![
                Edit::ItemClearOverride {
                    scene_id: SceneId::new("scn_follows"),
                    item_id: ItemId::new("itm_cam"),
                    field: OverrideField::Effects,
                },
                Edit::FilterSetEnabled {
                    owner: keyframe("scn_own"),
                    filter_id: FilterId::new("a"),
                    enabled: true,
                },
            ]
        );
    }

    /// Cancel in the Filters window puts back what the window sent, from its rows as from
    /// its pane: an eye on a filter it never showed, a removal (back where it was), a
    /// reorder, a filter it added, and a setting still on its way back. An owner it left
    /// alone, and a switch another client pressed, are not touched.
    #[test]
    fn window_restore_puts_back_what_the_window_sent() {
        let source = FilterOwner::Source {
            source_id: SourceId::new("src_bg"),
        };
        let scene = FilterOwner::Scene {
            scene_id: SceneId::new("scn_main"),
        };
        let filter = |id: &str, enabled: bool, amount: f64| FilterInfo {
            filter_id: FilterId::new(id),
            kind: "sharpen".into(),
            enabled,
            settings: [("amount", json!(amount))].into_iter().collect(),
        };
        let opened = vec![
            (
                source.clone(),
                FilterChains {
                    video: vec![
                        filter("a", true, 0.1),
                        filter("b", true, 0.2),
                        filter("c", false, 0.3),
                    ],
                    ..FilterChains::default()
                },
            ),
            (
                scene.clone(),
                FilterChains {
                    video: vec![filter("s", true, 0.5)],
                    ..FilterChains::default()
                },
            ),
        ];
        let id = |s: &str| FilterId::new(s);
        let mut amount = Settings::new();
        amount.insert("amount", json!(0.9));
        let log = vec![
            Edit::FilterSetEnabled {
                owner: source.clone(),
                filter_id: id("c"),
                enabled: true,
            },
            Edit::FilterReorder {
                owner: source.clone(),
                filter_id: id("a"),
                index: 2,
            },
            Edit::FilterRemove {
                owner: source.clone(),
                filter_id: id("b"),
            },
            Edit::FilterAdd {
                owner: source.clone(),
                chain: FilterChain::Video,
                filter_id: id("new"),
                kind: "blur".into(),
                settings: Settings::new(),
                enabled: None,
                index: None,
            },
            Edit::FilterSetSettings {
                owner: source.clone(),
                filter_id: id("a"),
                patch: amount,
            },
        ];
        // The store hasn't caught up with the setting yet; another client turned `a` off.
        let now = |_: &FilterOwner, f: &FilterId| match f.as_str() {
            "a" => Some(filter("a", false, 0.1)),
            "c" => Some(filter("c", true, 0.3)),
            _ => None,
        };
        let edits = window_restore(&opened, &log, &[], now);
        let mut back = Settings::new();
        back.insert("amount", json!(0.1));
        let reorder = |f: &str, index| Edit::FilterReorder {
            owner: source.clone(),
            filter_id: id(f),
            index,
        };
        assert_eq!(
            edits,
            vec![
                Edit::FilterRemove {
                    owner: source.clone(),
                    filter_id: id("new")
                },
                Edit::FilterAdd {
                    owner: source.clone(),
                    chain: FilterChain::Video,
                    filter_id: id("b"),
                    kind: "sharpen".into(),
                    settings: filter("b", true, 0.2).settings,
                    enabled: Some(true),
                    index: Some(1),
                },
                reorder("a", 0),
                reorder("b", 1),
                reorder("c", 2),
                Edit::FilterSetSettings {
                    owner: source.clone(),
                    filter_id: id("a"),
                    patch: back
                },
                Edit::FilterSetEnabled {
                    owner: source.clone(),
                    filter_id: id("c"),
                    enabled: false
                },
            ]
        );
        // A filter added and removed again by the window leaves nothing to do.
        let log = vec![
            Edit::FilterAdd {
                owner: scene.clone(),
                chain: FilterChain::Video,
                filter_id: id("tmp"),
                kind: "blur".into(),
                settings: Settings::new(),
                enabled: None,
                index: None,
            },
            Edit::FilterRemove {
                owner: scene,
                filter_id: id("tmp"),
            },
        ];
        assert!(window_restore(&opened, &log, &[], |_, _| None).is_empty());

        // Another client removed `c`, whose switch the window pressed, and `a`, which it
        // reordered: the rest still goes back, in an order without them (#1344).
        let log = vec![
            Edit::FilterSetEnabled {
                owner: source.clone(),
                filter_id: id("c"),
                enabled: true,
            },
            Edit::FilterReorder {
                owner: source.clone(),
                filter_id: id("a"),
                index: 2,
            },
            Edit::FilterSetSettings {
                owner: source.clone(),
                filter_id: id("a"),
                patch: [("amount", json!(0.9))].into_iter().collect(),
            },
        ];
        let now = |_: &FilterOwner, f: &FilterId| (*f == id("b")).then(|| filter("b", true, 0.2));
        assert_eq!(
            window_restore(&opened, &log, &[], now),
            vec![reorder("b", 0)]
        );
    }

    /// Cancel after the shader editor renamed or retyped a setting the window had sent
    /// drops the setting the kind no longer has and resets one whose type changed, so
    /// the engine takes the rest of the batch (#1289 review B1).
    #[test]
    fn cancel_fits_settings_to_a_kind_that_changed() {
        let owner = FilterOwner::Source {
            source_id: SourceId::new("src_bg"),
        };
        let mut kind = descriptor(vec![
            param(
                "strength",
                "Strength",
                float(0.0, 1.0, None, None),
                json!(0.5),
            ),
            param(
                "steps",
                "Steps",
                ParamType::Int {
                    min: Some(0),
                    max: Some(8),
                    step: None,
                    unit: None,
                },
                json!(2),
            ),
        ]);
        kind.kind_id = "custom-1/shader".into();
        let patch: Settings = [
            ("amount", json!(0.5)),
            ("strength", json!(0.25)),
            ("steps", json!(0.75)),
        ]
        .into_iter()
        .collect();
        let edits = vec![
            Edit::FilterSetSettings {
                owner: owner.clone(),
                filter_id: FilterId::new("f"),
                patch,
            },
            Edit::FilterSetSettings {
                owner: owner.clone(),
                filter_id: FilterId::new("g"),
                patch: [("amount", json!(1.0))].into_iter().collect(),
            },
            Edit::FilterSetEnabled {
                owner: owner.clone(),
                filter_id: FilterId::new("f"),
                enabled: true,
            },
        ];
        let described = kind.clone();
        let fitted = fit_restore(
            edits,
            |k| (k == "custom-1/shader").then(|| described.clone()),
            |_, _| Some("custom-1/shader".into()),
        );
        let want: Settings = [("strength", json!(0.25)), ("steps", Value::Null)]
            .into_iter()
            .collect();
        assert_eq!(
            fitted,
            vec![
                Edit::FilterSetSettings {
                    owner: owner.clone(),
                    filter_id: FilterId::new("f"),
                    patch: want,
                },
                Edit::FilterSetEnabled {
                    owner,
                    filter_id: FilterId::new("f"),
                    enabled: true,
                },
            ],
            "`amount` is gone, `steps` is an int now, and g's patch is left empty"
        );
        // A kind that isn't described keeps its settings as sent.
        let kept = fit_restore(
            vec![Edit::FilterSetSettings {
                owner: FilterOwner::Master,
                filter_id: FilterId::new("h"),
                patch: [("x", json!(1))].into_iter().collect(),
            }],
            |_| None,
            |_, _| Some("other".into()),
        );
        assert_eq!(kept.len(), 1);
    }

    /// A filter added just before the window opened joins what it opened with, where the
    /// chain holds it, once; so Cancel puts its settings and switch back as added.
    #[test]
    fn a_filter_added_before_the_window_joins_what_it_opened_with() {
        let owner = FilterOwner::Source {
            source_id: SourceId::new("src_bg"),
        };
        let filter = |id: &str| FilterInfo {
            filter_id: FilterId::new(id),
            kind: "blur".into(),
            enabled: true,
            settings: Settings::new(),
        };
        let mut opened = vec![(
            owner.clone(),
            FilterChains {
                video: vec![filter("a")],
                ..FilterChains::default()
            },
        )];
        let now = FilterChains {
            video: vec![filter("a"), filter("new")],
            ..FilterChains::default()
        };
        let target = Target {
            owner: owner.clone(),
            filter_id: FilterId::new("new"),
        };
        adopt(&mut opened, &target, &now);
        adopt(&mut opened, &target, &now);
        let ids: Vec<_> = opened[0]
            .1
            .video
            .iter()
            .map(|f| f.filter_id.as_str().to_owned())
            .collect();
        assert_eq!(ids, ["a", "new"]);
        let mut patch = Settings::new();
        patch.insert("radius", json!(20));
        let log = vec![
            Edit::FilterSetSettings {
                owner: owner.clone(),
                filter_id: FilterId::new("new"),
                patch,
            },
            Edit::FilterSetEnabled {
                owner: owner.clone(),
                filter_id: FilterId::new("new"),
                enabled: false,
            },
        ];
        let edits = window_restore(&opened, &log, &[], |_, _| Some(filter("new")));
        let mut back = Settings::new();
        back.insert("radius", Value::Null);
        assert_eq!(
            edits,
            vec![
                Edit::FilterSetSettings {
                    owner: owner.clone(),
                    filter_id: FilterId::new("new"),
                    patch: back
                },
                Edit::FilterSetEnabled {
                    owner,
                    filter_id: FilterId::new("new"),
                    enabled: true
                },
            ]
        );
    }

    #[test]
    fn restore_covers_edits_still_in_flight() {
        let settings = |pairs: &[(&str, Value)]| -> Settings {
            pairs.iter().map(|(id, v)| (*id, v.clone())).collect()
        };
        let base = settings(&[("amount", json!(0.2)), ("scene", json!("s"))]);
        // The store already shows `amount`; `radius` was sent and hasn't come back.
        let now = settings(&[("amount", json!(0.5)), ("scene", json!("s"))]);
        let touched: HashSet<String> = ["amount".into(), "radius".into()].into();
        let patch = restore_patch(&now, &base, &touched);
        assert_eq!(
            patch,
            settings(&[("amount", json!(0.2)), ("radius", Value::Null)])
        );
        // Nothing sent and nothing changed: nothing to put back.
        assert!(restore_patch(&base, &base, &HashSet::new()).is_empty());
    }

    #[test]
    fn the_window_undoes_on_ctrl_z_and_steps_a_filter_within_its_chain() {
        assert_eq!(history_key("z", true, false), Some(HistoryOp::Undo));
        assert_eq!(history_key("Z", true, true), Some(HistoryOp::Redo));
        assert_eq!(history_key("y", true, false), Some(HistoryOp::Redo));
        assert_eq!(history_key("z", false, false), None, "a plain z is typing");
        assert_eq!(history_key("x", true, false), None);
        // Move up and Move down stay inside the chain.
        assert_eq!(stepped(0, 3, -1), None);
        assert_eq!(stepped(0, 3, 1), Some(1));
        assert_eq!(stepped(2, 3, 1), None);
        assert_eq!(stepped(2, 3, -1), Some(1));
        assert_eq!(stepped(0, 1, 1), None);
    }
}
