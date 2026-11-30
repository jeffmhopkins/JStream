//! The Settings dialog's 3D rendering page (`settings.rs`, ADR-0170 decision 1): one
//! switch per costly 3D effect, capping what every scene may draw. It reads the switches
//! from `studio.get` each time the page opens and sets each one with
//! `studio.set_rendering`; the engine keeps them on its machine, whatever collection is
//! open. Since 0.165 it also has the reflection probes' switch and the face size they
//! capture at, at most (ADR-0170 decision 3), and since 0.172 the screen-space
//! reflections' switch and the steps their rays take (decision 4), and since 0.178 how
//! many pixels 3D models are drawn with (ADR-0197), and since 0.196 the samples their
//! edges are anti-aliased with (ADR-0242), and since 0.207 the limits a 3D model loaded
//! from a file is held to ([`Limit`]), and since 0.211 whether its textures are
//! compressed ([`compress_textures`], ADR-0269). An engine older than
//! the version that added one reports it as on (screen-space reflections as off,
//! ADR-0185), at the largest size or the fewest steps (models as Automatic, where it
//! draws them in full), and changing it does nothing there. An engine older than 0.147 reports no switches,
//! and the page says it has none.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#header

use crate::app::SessionContext;
use crate::dialog::Info;
use jstream_control::Control;
use jstream_protocol::{
    Action, Call, CallResult, MODEL_ANTIALIASING, MODEL_MEMORY_MIB, MODEL_RESOLUTION_RANGE,
    MODEL_TEXTURE_COUNTS, MODEL_TEXTURE_SIDES, MODEL_TRIANGLES, PROBE_RESOLUTIONS,
    PostAntialiasing, Query, QueryResult, RenderFeatures, RenderFeaturesChange, SCREEN_SPACE_STEPS,
    TEMPORAL_HISTORY,
};
use leptos::prelude::*;
use leptos::task::spawn_local;

/// One switch on the page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Switch {
    /// Shadow maps.
    Shadows,
    /// The ambient occlusion filter.
    AmbientOcclusion,
    /// The volumetric fog filter.
    VolumetricFog,
    /// The floor reflection filter.
    FloorReflections,
    /// Reflection probes.
    ReflectionProbes,
    /// Screen-space reflections.
    ScreenSpaceReflections,
}

impl Switch {
    /// Every switch, in the order the page lists them.
    pub const ALL: [Switch; 6] = [
        Switch::Shadows,
        Switch::AmbientOcclusion,
        Switch::VolumetricFog,
        Switch::FloorReflections,
        Switch::ReflectionProbes,
        Switch::ScreenSpaceReflections,
    ];

    /// What the switch reads.
    pub fn label(self) -> &'static str {
        match self {
            Switch::Shadows => "Shadows",
            Switch::AmbientOcclusion => "Ambient occlusion",
            Switch::VolumetricFog => "Volumetric fog",
            Switch::FloorReflections => "Floor reflections",
            Switch::ReflectionProbes => "Reflection probes",
            Switch::ScreenSpaceReflections => "Screen-space reflections",
        }
    }

    /// The one line under it.
    pub fn help(self) -> &'static str {
        match self {
            Switch::Shadows => "Lights set to cast shadows draw them.",
            Switch::AmbientOcclusion => "The Ambient occlusion filter darkens creases.",
            Switch::VolumetricFog => "The Volumetric fog filter draws light shafts.",
            Switch::FloorReflections => "The Floor reflection filter mirrors its scene.",
            Switch::ReflectionProbes => {
                "Surfaces in a reflection probe's box reflect what it sees."
            }
            Switch::ScreenSpaceReflections => {
                "Surfaces in a scene with reflections reflect what is on screen."
            }
        }
    }

    /// What its (i) says: what turning it off saves.
    pub fn info(self) -> &'static str {
        match self {
            Switch::Shadows => {
                "Each light that casts shadows draws a shadow map. Off, no light casts a shadow in any scene."
            }
            Switch::AmbientOcclusion => "Off, the filter changes nothing in any scene.",
            Switch::VolumetricFog => "Off, the filter changes nothing in any scene.",
            Switch::FloorReflections => {
                "It draws its scene a second time. Off, it changes nothing in any scene, and the scene is drawn once."
            }
            Switch::ReflectionProbes => {
                "Each capture draws its scene six times, as often as the probe refreshes. Off, no probe captures, and surfaces reflect only the environment."
            }
            Switch::ScreenSpaceReflections => {
                "Each frame draws its scene's models once more and traces a ray per pixel, which can cost a modest GPU its frame rate. Off until turned on, surfaces reflect only their probes and the environment."
            }
        }
    }

    /// The id of its toggle, for its label.
    pub fn id(self) -> &'static str {
        match self {
            Switch::Shadows => "setting-rendering-shadows",
            Switch::AmbientOcclusion => "setting-rendering-ambient-occlusion",
            Switch::VolumetricFog => "setting-rendering-volumetric-fog",
            Switch::FloorReflections => "setting-rendering-floor-reflections",
            Switch::ReflectionProbes => "setting-rendering-reflection-probes",
            Switch::ScreenSpaceReflections => "setting-rendering-screen-space-reflections",
        }
    }

    /// Whether the switch is on in `features`.
    pub fn get(self, features: &RenderFeatures) -> bool {
        match self {
            Switch::Shadows => features.shadows,
            Switch::AmbientOcclusion => features.ambient_occlusion,
            Switch::VolumetricFog => features.volumetric_fog,
            Switch::FloorReflections => features.floor_reflections,
            Switch::ReflectionProbes => features.reflection_probes,
            Switch::ScreenSpaceReflections => features.screen_space_reflections,
        }
    }

    /// The change that sets this switch to `on` and leaves the rest.
    pub fn change(self, on: bool) -> RenderFeaturesChange {
        let mut change = RenderFeaturesChange::default();
        match self {
            Switch::Shadows => change.shadows = Some(on),
            Switch::AmbientOcclusion => change.ambient_occlusion = Some(on),
            Switch::VolumetricFog => change.volumetric_fog = Some(on),
            Switch::FloorReflections => change.floor_reflections = Some(on),
            Switch::ReflectionProbes => change.reflection_probes = Some(on),
            Switch::ScreenSpaceReflections => change.screen_space_reflections = Some(on),
        }
        change
    }
}

/// The change that caps the probes' face size at `size` and leaves the switches.
pub fn probe_cap(size: u32) -> RenderFeaturesChange {
    RenderFeaturesChange {
        max_probe_resolution: Some(size),
        ..RenderFeaturesChange::default()
    }
}

/// The change that sets the steps a screen-space reflection's ray takes and leaves the
/// switches.
pub fn reflection_steps(steps: u32) -> RenderFeaturesChange {
    RenderFeaturesChange {
        screen_space_steps: Some(steps),
        ..RenderFeaturesChange::default()
    }
}

/// The change that sets how many pixels 3D models are drawn with (0 lets the engine
/// choose) and leaves the switches.
pub fn model_resolution(percent: u32) -> RenderFeaturesChange {
    RenderFeaturesChange {
        model_resolution: Some(percent),
        ..RenderFeaturesChange::default()
    }
}

/// The change that sets the smallest size the engine may lower 3D models to while it
/// chooses, and leaves the switches.
pub fn min_model_resolution(percent: u32) -> RenderFeaturesChange {
    RenderFeaturesChange {
        min_model_resolution: Some(percent),
        ..RenderFeaturesChange::default()
    }
}

/// The change that sets the samples a pixel of a 3D model is drawn with and leaves the
/// switches (ADR-0242).
pub fn model_antialiasing(samples: u32) -> RenderFeaturesChange {
    RenderFeaturesChange {
        model_antialiasing: Some(samples),
        ..RenderFeaturesChange::default()
    }
}

/// One of the limits a 3D model loaded from a file is held to (since 0.207).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    /// Its GPU memory, in MiB.
    Memory,
    /// Its triangles.
    Triangles,
    /// Its textures.
    Textures,
    /// The longest side its textures keep.
    TextureSize,
}

impl Limit {
    /// Every limit, in the order the page lists them.
    pub const ALL: [Self; 4] = [
        Self::Memory,
        Self::Triangles,
        Self::Textures,
        Self::TextureSize,
    ];

    /// What the page calls it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Memory => "Model memory",
            Self::Triangles => "Model triangles",
            Self::Textures => "Model textures",
            Self::TextureSize => "Model texture size",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Self::Memory => "setting-rendering-model-max-memory",
            Self::Triangles => "setting-rendering-model-max-triangles",
            Self::Textures => "setting-rendering-model-max-textures",
            Self::TextureSize => "setting-rendering-model-max-texture-side",
        }
    }

    fn info(self) -> &'static str {
        match self {
            Self::Memory => {
                "The most GPU memory a 3D model loaded from a file may take: its shape and its textures with their mips. A model file may be this large too. A model whose textures take it past the limit loads with its largest textures halved until it fits; one that can't fit doesn't load, and its source says so. A higher limit keeps textures sharper and lets larger models in, at the cost of memory."
            }
            Self::Triangles => {
                "The most triangles a 3D model loaded from a file may have. A model with more doesn't load, and its source says so."
            }
            Self::Textures => {
                "The most textures a 3D model loaded from a file may have. A model with more doesn't load, and its source says so."
            }
            Self::TextureSize => {
                "The longest side, in pixels, a 3D model's textures keep: a longer one is halved until it fits, so a model never fails over its textures' size. A source's own texture size may keep them smaller."
            }
        }
    }

    fn help(self) -> &'static str {
        match self {
            Self::Memory => "Larger models load, using more memory.",
            Self::Triangles => "More detailed models load.",
            Self::Textures => "Models with more textures load.",
            Self::TextureSize => "Sharper textures, using more memory.",
        }
    }

    /// The values it may be set to.
    pub fn choices(self) -> &'static [u32] {
        match self {
            Self::Memory => &MODEL_MEMORY_MIB,
            Self::Triangles => &MODEL_TRIANGLES,
            Self::Textures => &MODEL_TEXTURE_COUNTS,
            Self::TextureSize => &MODEL_TEXTURE_SIDES,
        }
    }

    /// Its value in `features`.
    pub fn get(self, features: &RenderFeatures) -> u32 {
        match self {
            Self::Memory => features.model_max_mib,
            Self::Triangles => features.model_max_triangles,
            Self::Textures => features.model_max_textures,
            Self::TextureSize => features.model_max_texture_side,
        }
    }

    /// The change that sets it to `value` and leaves everything else.
    pub fn change(self, value: u32) -> RenderFeaturesChange {
        let value = Some(value);
        let mut change = RenderFeaturesChange::default();
        match self {
            Self::Memory => change.model_max_mib = value,
            Self::Triangles => change.model_max_triangles = value,
            Self::Textures => change.model_max_textures = value,
            Self::TextureSize => change.model_max_texture_side = value,
        }
        change
    }

    /// What its option for `value` reads.
    pub fn choice_label(self, value: u32) -> String {
        match self {
            Self::Memory if value.is_multiple_of(1024) => format!("{} GB", value / 1024),
            Self::Memory => format!("{value} MB"),
            Self::Triangles if value.is_multiple_of(1_000_000) => {
                format!("{} million", value / 1_000_000)
            }
            Self::Triangles => format!("{} thousand", value / 1000),
            Self::Textures => value.to_string(),
            Self::TextureSize => format!("{value} px"),
        }
    }
}

/// The change that turns compressing a 3D model's textures as it loads on or off (since
/// 0.211, ADR-0269) and leaves the rest.
pub fn compress_textures(on: bool) -> RenderFeaturesChange {
    RenderFeaturesChange {
        model_compress_textures: Some(on),
        ..RenderFeaturesChange::default()
    }
}

/// The change that turns holding the textures made from frames compact on or off (since
/// 0.212, ADR-0270) and leaves the rest.
pub fn compact_textures(on: bool) -> RenderFeaturesChange {
    RenderFeaturesChange {
        compact_textures: Some(on),
        ..RenderFeaturesChange::default()
    }
}

/// The change that sets the post-process anti-aliasing 3D models are smoothed with and
/// leaves the switches (ADR-0265).
pub fn model_post_antialiasing(post: PostAntialiasing) -> RenderFeaturesChange {
    RenderFeaturesChange {
        model_post_antialiasing: Some(post),
        ..RenderFeaturesChange::default()
    }
}

/// The post-process passes the option offers, with their values and labels.
const POST_PASSES: [(PostAntialiasing, &str, &str); 3] = [
    (PostAntialiasing::Off, "off", "Off"),
    (PostAntialiasing::Fxaa, "fxaa", "FXAA"),
    (PostAntialiasing::Temporal, "temporal", "Temporal (TAA)"),
];

/// The change that sets how much of the frames before the temporal pass keeps and leaves
/// the switches (ADR-0266).
pub fn model_temporal_history(percent: u32) -> RenderFeaturesChange {
    RenderFeaturesChange {
        model_temporal_history: Some(percent),
        ..RenderFeaturesChange::default()
    }
}

/// What the temporal history option reads for `percent`.
fn history_label(percent: u32) -> String {
    let name = match percent {
        70 => "Least ghosting",
        80 => "Responsive",
        90 => "Balanced",
        _ => "Smoothest",
    };
    format!("{name} ({percent}%)")
}

/// What the anti-aliasing option reads for `samples`.
fn antialiasing_label(samples: u32) -> String {
    if samples <= 1 {
        "Off".to_owned()
    } else {
        format!("{samples}x multisampling")
    }
}

/// A percentage typed into one of the page's model resolution fields, held to
/// [`MODEL_RESOLUTION_RANGE`], or `None` for text that is no whole number.
fn typed_percent(text: &str) -> Option<u32> {
    let typed = text.trim().parse::<f64>().ok().filter(|v| v.is_finite())?;
    let low = f64::from(*MODEL_RESOLUTION_RANGE.start());
    let high = f64::from(*MODEL_RESOLUTION_RANGE.end());
    Some(typed.round().clamp(low, high) as u32)
}

/// What the steps option reads.
fn steps_label(steps: u32) -> &'static str {
    match SCREEN_SPACE_STEPS.iter().position(|&n| n == steps) {
        Some(0) => "Low",
        Some(1) => "Medium",
        _ => "High",
    }
}

/// The engine's 3D rendering switches (`studio.get`), or `None` from an engine too old
/// to report them.
///
/// # Errors
/// The call's failure, as text.
pub async fn read(control: &dyn Control) -> Result<Option<RenderFeatures>, String> {
    let call = Call::Query {
        query: Query::StudioGet,
    };
    match control.call(call).await {
        Ok(response) => match response.result {
            CallResult::Query {
                result: QueryResult::StudioGet { rendering, .. },
            } => Ok(rendering),
            _ => Err("the engine answered `studio.get` with something else".into()),
        },
        Err(error) => Err(error.to_string()),
    }
}

/// Sets the switches `change` names (`studio.set_rendering`).
///
/// # Errors
/// The call's failure, as text.
pub async fn set(control: &dyn Control, change: RenderFeaturesChange) -> Result<(), String> {
    let call = Call::Action {
        action: Action::StudioSetRendering { change },
    };
    control
        .call(call)
        .await
        .map(drop)
        .map_err(|error| error.to_string())
}

/// The 3D rendering page: its switches, once the engine has reported them.
#[component]
pub fn RenderingSettings() -> impl IntoView {
    let session = use_context::<SessionContext>().and_then(|context| context.get());
    let features = RwSignal::new(None::<RenderFeatures>);
    let loaded = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    if let Some(session) = &session {
        let control = session.control.clone();
        spawn_local(async move {
            match read(&*control).await {
                Ok(read) => {
                    features.try_set(read);
                }
                Err(message) => {
                    error.try_set(Some(message));
                }
            }
            loaded.try_set(true);
        });
    }
    let control = StoredValue::new_local(session.map(|session| session.control));
    let toggle = move |switch: Switch, on: bool| {
        if features.get_untracked().is_none() {
            return;
        }
        let change = switch.change(on);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                // Put back only this switch, so a failure doesn't undo another one
                // changed while this call was out.
                let back = switch.change(!on);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let cap = move |size: u32| {
        let Some(was) = features.get_untracked().map(|now| now.max_probe_resolution) else {
            return;
        };
        let change = probe_cap(size);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = probe_cap(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let steps = move |chosen: u32| {
        let Some(was) = features.get_untracked().map(|now| now.screen_space_steps) else {
            return;
        };
        let change = reflection_steps(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = reflection_steps(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let models = move |chosen: u32| {
        let Some(was) = features.get_untracked().map(|now| now.model_resolution) else {
            return;
        };
        let change = model_resolution(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = model_resolution(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let floor = move |chosen: u32| {
        let Some(was) = features.get_untracked().map(|now| now.min_model_resolution) else {
            return;
        };
        let change = min_model_resolution(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = min_model_resolution(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let post = move |chosen: PostAntialiasing| {
        let Some(was) = features
            .get_untracked()
            .map(|now| now.model_post_antialiasing)
        else {
            return;
        };
        let change = model_post_antialiasing(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = model_post_antialiasing(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let history = move |chosen: u32| {
        let Some(was) = features
            .get_untracked()
            .map(|now| now.model_temporal_history)
        else {
            return;
        };
        let change = model_temporal_history(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = model_temporal_history(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let smoothing = move |chosen: u32| {
        let Some(was) = features.get_untracked().map(|now| now.model_antialiasing) else {
            return;
        };
        let change = model_antialiasing(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = model_antialiasing(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let compress = move |on: bool| {
        if features.get_untracked().is_none() {
            return;
        }
        let change = compress_textures(on);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = compress_textures(!on);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let compact = move |on: bool| {
        if features.get_untracked().is_none() {
            return;
        }
        let change = compact_textures(on);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = compact_textures(!on);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    let limit = move |limit: Limit, chosen: u32| {
        let Some(was) = features.get_untracked().map(|now| limit.get(&now)) else {
            return;
        };
        let change = limit.change(chosen);
        features.update(|now| *now = now.map(|now| now.with(&change)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = set(&*control, change).await {
                let back = limit.change(was);
                features.try_update(|now| *now = now.map(|now| now.with(&back)));
                error.try_set(Some(message));
            }
        });
    };
    view! {
        <Show when=move || features.get().is_some()>
            <section class="prop-section">
                <h4 class="eyebrow">"Effects"</h4>
                <div class="prop-grid">
                    {Switch::ALL.into_iter().map(|switch| view! {
                        <div class="prop-row rendering-switch" data-switch=switch.label()>
                            <label class="prop-label check" for=switch.id()>{switch.label()}</label>
                            <div class="prop-control">
                                <input
                                    type="checkbox"
                                    class="toggle"
                                    id=switch.id()
                                    aria-label=switch.label()
                                    prop:checked=move || features.get().is_some_and(|now| switch.get(&now))
                                    on:change=move |event| toggle(switch, event_target_checked(&event))
                                />
                                <Info text=switch.info() />
                                <p class="help">{switch.help()}</p>
                            </div>
                        </div>
                    }).collect_view()}
                    <div class="prop-row rendering-probe-cap">
                        <label class="prop-label" for="setting-rendering-probe-resolution">
                            "Probe resolution"
                            <Info text="The most pixels a side each of a probe's six views is captured at. A probe set larger captures at this; lower draws faster and blurs its reflections." />
                        </label>
                        <div class="prop-control">
                            <select
                                id="setting-rendering-probe-resolution"
                                aria-label="Probe resolution"
                                prop:value=move || features.get().map(|now| now.max_probe_resolution.to_string()).unwrap_or_default()
                                on:change=move |event| {
                                    if let Ok(chosen) = event_target_value(&event).parse::<u32>() {
                                        cap(chosen);
                                    }
                                }
                            >
                                {PROBE_RESOLUTIONS.into_iter().map(|size| view! {
                                    <option value=size.to_string()>{format!("Up to {size} px")}</option>
                                }).collect_view()}
                            </select>
                            <p class="help">"The sharpest a reflection probe captures."</p>
                        </div>
                    </div>
                    <div class="prop-row rendering-reflection-steps">
                        <label class="prop-label" for="setting-rendering-reflection-steps">
                            "Reflection quality"
                            <Info text="How many steps a screen-space reflection's ray takes across the screen. More finds thinner things and fewer gaps; fewer draws faster." />
                        </label>
                        <div class="prop-control">
                            <select
                                id="setting-rendering-reflection-steps"
                                aria-label="Reflection quality"
                                prop:value=move || features.get().map(|now| now.screen_space_steps.to_string()).unwrap_or_default()
                                on:change=move |event| {
                                    if let Ok(chosen) = event_target_value(&event).parse::<u32>() {
                                        steps(chosen);
                                    }
                                }
                            >
                                {SCREEN_SPACE_STEPS.into_iter().map(|count| view! {
                                    <option value=count.to_string()>{format!("{} ({count} steps)", steps_label(count))}</option>
                                }).collect_view()}
                            </select>
                            <p class="help">"How closely a screen-space reflection looks."</p>
                        </div>
                    </div>
                    <div class="prop-row rendering-model-antialiasing">
                        <label class="prop-label" for="setting-rendering-model-antialiasing">
                            "3D anti-aliasing"
                            <Info text="How many samples each pixel of a 3D model is drawn with. More smooths its slanted and thin edges, before any glow is added, at more GPU time; Off draws them stepped. A GPU that can't draw the count set draws the most it can below it." />
                        </label>
                        <div class="prop-control">
                            <select
                                id="setting-rendering-model-antialiasing"
                                aria-label="3D anti-aliasing"
                                prop:value=move || features.get().map(|now| now.model_antialiasing.to_string()).unwrap_or_default()
                                on:change=move |event| {
                                    if let Ok(chosen) = event_target_value(&event).parse::<u32>() {
                                        smoothing(chosen);
                                    }
                                }
                            >
                                {MODEL_ANTIALIASING.into_iter().map(|samples| view! {
                                    <option value=samples.to_string()>{antialiasing_label(samples)}</option>
                                }).collect_view()}
                            </select>
                            <p class="help">"Smooths the edges of 3D models."</p>
                        </div>
                    </div>
                    <div class="prop-row rendering-model-post-antialiasing">
                        <label class="prop-label" for="setting-rendering-model-post-antialiasing">
                            "3D edge smoothing"
                            <Info text="A pass over 3D models once they are drawn. FXAA finds stepped edges and blends across them, about a millisecond at 1080p, and pairs well with fewer samples above; it also softens fine texture a little. Temporal (TAA) draws the scene's models with one sample that moves a little each frame and blends the frames together: the smoothest edges for the least GPU time, a little soft, with a faint trace behind fast motion. It smooths a scene's models drawn together over its sky; a model drawn on its own (a scene's only model) and a floor's mirror are drawn with at least 4 samples instead." />
                        </label>
                        <div class="prop-control">
                            <select
                                id="setting-rendering-model-post-antialiasing"
                                aria-label="3D edge smoothing"
                                prop:value=move || features.get().and_then(|now| POST_PASSES.iter().find(|pass| pass.0 == now.model_post_antialiasing).map(|pass| pass.1)).unwrap_or_default()
                                on:change=move |event| {
                                    let chosen = event_target_value(&event);
                                    if let Some(pass) = POST_PASSES.iter().find(|pass| pass.1 == chosen) {
                                        post(pass.0);
                                    }
                                }
                            >
                                {POST_PASSES.into_iter().map(|(_, value, label)| view! {
                                    <option value=value>{label}</option>
                                }).collect_view()}
                            </select>
                            <p class="help">"Smooths 3D edges after they are drawn."</p>
                        </div>
                    </div>
                    <div class="prop-row rendering-model-temporal-history">
                        <label class="prop-label" for="setting-rendering-model-temporal-history">
                            "Temporal history"
                            <Info text="How much of each frame Temporal (TAA) takes from the frames before. More is smoother and steadier; less leaves less of a trace behind fast motion. What stands still keeps at least 98%, so it doesn't shimmer. Only used while 3D edge smoothing is Temporal." />
                        </label>
                        <div class="prop-control">
                            <select
                                id="setting-rendering-model-temporal-history"
                                aria-label="Temporal history"
                                prop:disabled=move || features.get().is_none_or(|now| now.model_post_antialiasing != PostAntialiasing::Temporal)
                                prop:value=move || features.get().map(|now| now.model_temporal_history.to_string()).unwrap_or_default()
                                on:change=move |event| {
                                    if let Ok(chosen) = event_target_value(&event).parse::<u32>() {
                                        history(chosen);
                                    }
                                }
                            >
                                {TEMPORAL_HISTORY.into_iter().map(|percent| view! {
                                    <option value=percent.to_string()>{history_label(percent)}</option>
                                }).collect_view()}
                            </select>
                            <p class="help">"Steadiness against ghosting."</p>
                        </div>
                    </div>
                    <div class="prop-row rendering-model-resolution">
                        <label class="prop-label" for="setting-rendering-model-resolution">
                            "3D model resolution"
                            <Info text="How many pixels 3D models are drawn with, across and down. Automatic draws them in full and with fewer only while the GPU can't keep up, so the outputs keep their frames; Fixed always draws them at the percentage set, from 50 to 100. Everything else keeps its pixels." />
                        </label>
                        <div class="prop-control">
                            <select
                                id="setting-rendering-model-resolution"
                                aria-label="3D model resolution"
                                prop:value=move || features.get().map(|now| if now.model_resolution == 0 { "auto" } else { "fixed" }).unwrap_or_default()
                                on:change=move |event| {
                                    // Fixed starts in full; the field beside it sets the size.
                                    models(if event_target_value(&event) == "auto" { 0 } else { 100 });
                                }
                            >
                                <option value="auto">"Automatic"</option>
                                <option value="fixed">"Fixed"</option>
                            </select>
                            <Show when=move || features.get().is_some_and(|now| now.model_resolution != 0)>
                                <label class="action-amount">
                                    <input
                                        type="number"
                                        id="setting-rendering-model-resolution-percent"
                                        aria-label="Fixed 3D model resolution, in percent"
                                        min=MODEL_RESOLUTION_RANGE.start().to_string()
                                        max=MODEL_RESOLUTION_RANGE.end().to_string()
                                        step="1"
                                        prop:value=move || features.get().map(|now| now.model_resolution.to_string()).unwrap_or_default()
                                        on:change=move |event| {
                                            if let Some(chosen) = typed_percent(&event_target_value(&event)) {
                                                models(chosen);
                                            }
                                        }
                                    />
                                    " %"
                                </label>
                            </Show>
                            <p class="help">"Fewer pixels draw faster and look softer."</p>
                        </div>
                    </div>
                    <div class="prop-row rendering-min-model-resolution">
                        <label class="prop-label" for="setting-rendering-min-model-resolution">
                            "Lowest automatic resolution"
                            <Info text="The smallest size Automatic may draw 3D models at while the GPU can't keep up, from 50 (no limit) to 100 (always whole). A percentage between two of Automatic's sizes is its last step down. A fixed resolution is drawn as set." />
                        </label>
                        <div class="prop-control">
                            <label class="action-amount">
                                <input
                                    type="number"
                                    id="setting-rendering-min-model-resolution"
                                    aria-label="Lowest automatic resolution, in percent"
                                    min=MODEL_RESOLUTION_RANGE.start().to_string()
                                    max=MODEL_RESOLUTION_RANGE.end().to_string()
                                    step="1"
                                    prop:disabled=move || features.get().is_some_and(|now| now.model_resolution != 0)
                                    prop:value=move || features.get().map(|now| now.min_model_resolution.to_string()).unwrap_or_default()
                                    on:change=move |event| {
                                        if let Some(chosen) = typed_percent(&event_target_value(&event)) {
                                            floor(chosen);
                                        }
                                    }
                                />
                                " %"
                            </label>
                            <p class="help">"Automatic never goes below this."</p>
                        </div>
                    </div>
                </div>
            </section>
            <section class="prop-section rendering-texture-memory">
                <h4 class="eyebrow">"Texture memory"</h4>
                <div class="prop-grid">
                    <div class="prop-row rendering-compact-textures">
                        <label class="prop-label check" for="setting-rendering-compact-textures">"Compact textures"</label>
                        <div class="prop-control">
                            <input
                                type="checkbox"
                                class="toggle"
                                id="setting-rendering-compact-textures"
                                aria-label="Compact textures"
                                prop:checked=move || features.get().is_some_and(|now| now.compact_textures)
                                on:change=move |event| compact(event_target_checked(&event))
                            />
                            <Info text="Pictures, video frames and the mipmaps of anything placed in 3D, drawn small or shown on a model are held in 8-bit colour rather than half floats, and a sky's nebulae are baked into a smaller format, each in half the GPU memory. Off, a mipmap of a scene keeps light brighter than white. Pictures already loaded change as they next load." />
                            <p class="help">"Half the GPU memory for pictures, mipmaps and the sky."</p>
                        </div>
                    </div>
                </div>
            </section>
            <section class="prop-section rendering-model-limits">
                <h4 class="eyebrow">"3D model limits"</h4>
                <div class="prop-grid">
                    <div class="prop-row rendering-compress-textures">
                        <label class="prop-label check" for="setting-rendering-compress-textures">"Compress model textures"</label>
                        <div class="prop-control">
                            <input
                                type="checkbox"
                                class="toggle"
                                id="setting-rendering-compress-textures"
                                aria-label="Compress model textures"
                                prop:checked=move || features.get().is_some_and(|now| now.model_compress_textures)
                                on:change=move |event| compress(event_target_checked(&event))
                            />
                            <Info text="A 3D model's textures are block compressed as its file loads, to a quarter or an eighth of the memory, which is what Model memory counts. Off, they keep every pixel as the file has it, at up to eight times the memory, and a large model may load with its textures halved to fit." />
                            <p class="help">"Models take much less GPU memory, a little softer up close."</p>
                        </div>
                    </div>
                    {Limit::ALL.into_iter().map(|kind| view! {
                        <div class="prop-row rendering-model-limit" data-limit=kind.label()>
                            <label class="prop-label" for=kind.id()>
                                {kind.label()}
                                <Info text=kind.info() />
                            </label>
                            <div class="prop-control">
                                <select
                                    id=kind.id()
                                    aria-label=kind.label()
                                    prop:value=move || features.get().map(|now| kind.get(&now).to_string()).unwrap_or_default()
                                    on:change=move |event| {
                                        if let Ok(chosen) = event_target_value(&event).parse::<u32>() {
                                            limit(kind, chosen);
                                        }
                                    }
                                >
                                    {kind.choices().iter().map(|&value| view! {
                                        <option value=value.to_string()>{kind.choice_label(value)}</option>
                                    }).collect_view()}
                                </select>
                                <p class="help">{kind.help()}</p>
                            </div>
                        </div>
                    }).collect_view()}
                </div>
            </section>
        </Show>
        <Show when=move || loaded.get() && features.get().is_none() && error.get().is_none()>
            <p class="placeholder">"This engine has no 3D rendering switches."</p>
        </Show>
        {move || error.get().map(|message| view! {
            <p class="settings-error" role="alert">{format!("3D rendering: {message}")}</p>
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::{Switch, read, set};
    use jstream_control::protocol::{Hello, PROTOCOL_VERSION, RenderFeatures};
    use jstream_control::{Control, MockEngine};
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    /// Polls a future that is ready at once, as the mock's are.
    fn now<F: Future>(future: F) -> F::Output {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("the mock's futures are ready at once"),
        }
    }

    #[test]
    fn a_switch_is_read_and_set_alone() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        assert_eq!(
            now(read(&control)),
            Ok(Some(RenderFeatures::DEFAULT)),
            "the defaults"
        );
        now(set(&control, Switch::Shadows.change(false))).expect("set");
        now(set(&control, Switch::VolumetricFog.change(false))).expect("set");
        let read = now(read(&control)).expect("read").expect("reported");
        assert_eq!(
            read,
            RenderFeatures {
                shadows: false,
                volumetric_fog: false,
                ..RenderFeatures::DEFAULT
            },
            "each change keeps the other switches"
        );
        for switch in Switch::ALL {
            let on = switch.get(&RenderFeatures::ALL.with(&switch.change(false)));
            assert!(!on, "{switch:?} turns itself off");
        }
    }

    #[test]
    fn the_model_antialiasing_is_one_of_the_counts() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        assert_eq!(
            RenderFeatures::DEFAULT.model_antialiasing,
            4,
            "4x by default"
        );
        now(set(&control, super::model_antialiasing(1))).expect("set");
        let read = now(read(&control)).expect("read").expect("reported");
        assert_eq!(read.model_antialiasing, 1);
        assert!(read.shadows, "the switches are kept");
        assert!(now(set(&control, super::model_antialiasing(3))).is_err());
        assert_eq!(super::antialiasing_label(1), "Off");
        assert_eq!(super::antialiasing_label(4), "4x multisampling");
    }

    #[test]
    fn the_probe_cap_is_one_of_the_sizes() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        now(set(&control, super::probe_cap(128))).expect("set");
        let read = now(read(&control)).expect("read").expect("reported");
        assert_eq!(read.max_probe_resolution, 128);
        assert!(read.reflection_probes, "the switches are kept");
        assert!(now(set(&control, super::probe_cap(300))).is_err());
    }

    #[test]
    fn the_reflection_steps_are_one_of_the_counts() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        now(set(&control, super::reflection_steps(64))).expect("set");
        let read = now(read(&control)).expect("read").expect("reported");
        assert_eq!(read.screen_space_steps, 64);
        assert!(
            !read.screen_space_reflections,
            "the switch is kept, off by default"
        );
        assert!(now(set(&control, super::reflection_steps(20))).is_err());
        assert_eq!(super::steps_label(16), "Low");
        assert_eq!(super::steps_label(64), "High");
    }

    #[test]
    fn the_model_resolution_is_the_engines_choice_or_a_percentage() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let read_now = || now(read(&control)).expect("read").expect("reported");
        assert_eq!(read_now().model_resolution, 0, "the engine chooses");
        now(set(&control, super::model_resolution(75))).expect("set");
        assert_eq!(read_now().model_resolution, 75);
        now(set(&control, super::model_resolution(92))).expect("any whole percentage");
        assert_eq!(read_now().model_resolution, 92);
        assert!(now(set(&control, super::model_resolution(40))).is_err());
    }

    #[test]
    fn the_smallest_model_resolution_is_a_percentage() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let read_now = || now(read(&control)).expect("read").expect("reported");
        assert_eq!(read_now().min_model_resolution, 50, "no limit");
        now(set(&control, super::min_model_resolution(90))).expect("set");
        assert_eq!(read_now().min_model_resolution, 90);
        assert!(now(set(&control, super::min_model_resolution(40))).is_err());
    }

    #[test]
    fn a_typed_percentage_is_held_to_the_range() {
        assert_eq!(super::typed_percent("90"), Some(90));
        assert_eq!(super::typed_percent(" 87.6 "), Some(88));
        assert_eq!(super::typed_percent("20"), Some(50));
        assert_eq!(super::typed_percent("140"), Some(100));
        assert_eq!(super::typed_percent("abc"), None);
        assert_eq!(super::typed_percent(""), None);
    }

    /// The 3D model limits read as the engine's defaults, each one is set to any of its
    /// choices, and a value outside them is refused and leaves it as it was.
    #[test]
    fn a_model_limit_is_set_to_one_of_its_choices() {
        use super::Limit;
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let read_now = || {
            now(read(&control))
                .expect("read")
                .expect("an engine with switches")
        };
        let defaults = RenderFeatures::DEFAULT;
        for limit in Limit::ALL {
            assert_eq!(limit.get(&read_now()), limit.get(&defaults), "{limit:?}");
            assert!(limit.choices().contains(&limit.get(&defaults)), "{limit:?}");
            let last = *limit.choices().last().expect("choices");
            now(set(&control, limit.change(last))).expect("set");
            assert_eq!(limit.get(&read_now()), last, "{limit:?}");
            assert!(now(set(&control, limit.change(3))).is_err(), "{limit:?}");
            assert_eq!(limit.get(&read_now()), last, "{limit:?} unchanged");
        }
        assert_eq!(Limit::Memory.choice_label(512), "512 MB");
        assert_eq!(Limit::Memory.choice_label(2048), "2 GB");
        assert_eq!(Limit::Triangles.choice_label(500_000), "500 thousand");
        assert_eq!(Limit::Triangles.choice_label(2_000_000), "2 million");
    }

    /// Compressing a model's textures reads as on, the engine's default, and turns off
    /// and on again.
    #[test]
    fn compressing_model_textures_turns_off_and_on() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let compressed = || {
            now(read(&control))
                .expect("read")
                .expect("an engine with switches")
                .model_compress_textures
        };
        assert!(compressed());
        now(set(&control, super::compress_textures(false))).expect("set");
        assert!(!compressed());
        now(set(&control, super::compress_textures(true))).expect("set");
        assert!(compressed());
    }

    /// Compact textures read as on, the engine's default, and turn off and on again.
    #[test]
    fn compact_textures_turn_off_and_on() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let compact = || {
            now(read(&control))
                .expect("read")
                .expect("an engine with switches")
                .compact_textures
        };
        assert!(compact());
        now(set(&control, super::compact_textures(false))).expect("set");
        assert!(!compact());
        now(set(&control, super::compact_textures(true))).expect("set");
        assert!(compact());
    }
}
