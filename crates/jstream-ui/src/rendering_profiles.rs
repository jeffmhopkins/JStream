//! Profiles for the 3D rendering page (`rendering.rs`): named sets of its settings that
//! one choice applies at once. Low, Medium and High are built in and can't be changed;
//! the person saves their own beside them, and renames or deletes those. The profiles,
//! and which one was last chosen, are UI settings: the server keeps them under
//! [`PROFILES_KEY`] for every client (ADR-0084), and a session with no server in front
//! keeps them in the browser. Applying one is a single `studio.set_rendering`; the engine
//! knows nothing of profiles.
//!
//! A profile holds a [`RenderFeaturesChange`]: the settings it names, and none it leaves
//! out. A saved profile names every setting the page has. The built-in ones leave out the
//! texture memory and 3D model limits, which decide whether a model loads at all rather
//! than how it looks, so choosing Low never stops a model from loading. A profile is
//! shown as modified while a setting it names differs from the engine's.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/UI-FEATURES.md#header

use crate::app::SessionContext;
use crate::dialog::Info;
use crate::rendering;
use crate::ui_settings::{self, Kept};
use jstream_protocol::{
    MODEL_ANTIALIASING, PROBE_RESOLUTIONS, PostAntialiasing, RenderFeatures, RenderFeaturesChange,
    SCREEN_SPACE_STEPS,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

/// The UI settings key the profiles are kept under.
pub const PROFILES_KEY: &str = "rendering.profiles";

/// The longest a profile's name may be, in characters.
pub const MAX_NAME: usize = 40;

/// The version of the value kept under [`PROFILES_KEY`] this UI writes and reads.
const VERSION: u64 = 1;

/// One profile.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    /// What the dropdown lists it as.
    pub name: String,
    /// The settings choosing it applies.
    pub settings: RenderFeaturesChange,
    /// Whether it is built in, and so can't be saved over, renamed or deleted.
    pub built_in: bool,
}

impl Profile {
    /// Whether every setting it names is as `features` has it.
    pub fn matches(&self, features: &RenderFeatures) -> bool {
        features.with(&self.settings) == *features
    }
}

/// The built-in profiles, from cheapest to sharpest. Medium is what the engine draws
/// until it is changed ([`RenderFeatures::DEFAULT`]), so a new install shows Medium.
pub fn built_ins() -> [Profile; 3] {
    let quality = |features: RenderFeatures| RenderFeaturesChange {
        shadows: Some(features.shadows),
        ambient_occlusion: Some(features.ambient_occlusion),
        volumetric_fog: Some(features.volumetric_fog),
        floor_reflections: Some(features.floor_reflections),
        reflection_probes: Some(features.reflection_probes),
        max_probe_resolution: Some(features.max_probe_resolution),
        screen_space_reflections: Some(features.screen_space_reflections),
        screen_space_steps: Some(features.screen_space_steps),
        model_resolution: Some(features.model_resolution),
        min_model_resolution: Some(features.min_model_resolution),
        model_antialiasing: Some(features.model_antialiasing),
        model_post_antialiasing: Some(features.model_post_antialiasing),
        model_temporal_history: Some(features.model_temporal_history),
        ..RenderFeaturesChange::default()
    };
    let medium = RenderFeatures::DEFAULT;
    // The costly passes off, the fewest pixels and samples, and FXAA to smooth the
    // edges multisampling no longer does.
    let low = RenderFeatures {
        ambient_occlusion: false,
        volumetric_fog: false,
        floor_reflections: false,
        reflection_probes: false,
        max_probe_resolution: PROBE_RESOLUTIONS[0],
        screen_space_reflections: false,
        screen_space_steps: SCREEN_SPACE_STEPS[0],
        model_resolution: 0,
        min_model_resolution: 50,
        model_antialiasing: MODEL_ANTIALIASING[0],
        model_post_antialiasing: PostAntialiasing::Fxaa,
        ..medium
    };
    // Every effect, screen-space reflections at the most steps, and 3D models always
    // drawn whole with the most samples.
    let high = RenderFeatures {
        screen_space_reflections: true,
        screen_space_steps: SCREEN_SPACE_STEPS[SCREEN_SPACE_STEPS.len() - 1],
        model_resolution: 100,
        min_model_resolution: 100,
        model_antialiasing: MODEL_ANTIALIASING[MODEL_ANTIALIASING.len() - 1],
        ..RenderFeatures::ALL
    };
    [("Low", low), ("Medium", medium), ("High", high)].map(|(name, features)| Profile {
        name: name.to_owned(),
        settings: quality(features),
        built_in: true,
    })
}

/// Every setting `features` has, as a profile saves them.
pub fn capture(features: &RenderFeatures) -> RenderFeaturesChange {
    RenderFeaturesChange {
        shadows: Some(features.shadows),
        ambient_occlusion: Some(features.ambient_occlusion),
        volumetric_fog: Some(features.volumetric_fog),
        floor_reflections: Some(features.floor_reflections),
        reflection_probes: Some(features.reflection_probes),
        max_probe_resolution: Some(features.max_probe_resolution),
        screen_space_reflections: Some(features.screen_space_reflections),
        screen_space_steps: Some(features.screen_space_steps),
        model_resolution: Some(features.model_resolution),
        min_model_resolution: Some(features.min_model_resolution),
        model_antialiasing: Some(features.model_antialiasing),
        model_max_mib: Some(features.model_max_mib),
        model_max_triangles: Some(features.model_max_triangles),
        model_max_textures: Some(features.model_max_textures),
        model_max_texture_side: Some(features.model_max_texture_side),
        model_compress_textures: Some(features.model_compress_textures),
        model_post_antialiasing: Some(features.model_post_antialiasing),
        model_temporal_history: Some(features.model_temporal_history),
        compact_textures: Some(features.compact_textures),
    }
}

/// Why a name, save, rename or delete was refused, as the page says it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The name is empty once trimmed.
    Empty,
    /// The name is longer than [`MAX_NAME`].
    TooLong,
    /// Another profile has the name, ignoring case.
    Taken(String),
    /// The profile is built in.
    BuiltIn(String),
    /// No profile has the name.
    Missing(String),
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Empty => write!(f, "A profile needs a name."),
            Self::TooLong => write!(f, "A profile's name is at most {MAX_NAME} characters."),
            Self::Taken(name) => write!(f, "There is a profile called “{name}” already."),
            Self::BuiltIn(name) => write!(
                f,
                "“{name}” is built in and can't be changed. Save as a new profile instead."
            ),
            Self::Missing(name) => write!(f, "There is no profile called “{name}”."),
        }
    }
}

/// The built-in profiles and the person's own, with the one last chosen.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profiles {
    /// The person's own profiles, in the order they were made.
    pub saved: Vec<Profile>,
    /// The name of the profile last chosen or saved, if any.
    pub selected: Option<String>,
}

impl Profiles {
    /// Every profile, the built-in ones first.
    pub fn all(&self) -> Vec<Profile> {
        built_ins()
            .into_iter()
            .chain(self.saved.iter().cloned())
            .collect()
    }

    /// The profile called `name`.
    pub fn find(&self, name: &str) -> Option<Profile> {
        self.all().into_iter().find(|profile| profile.name == name)
    }

    /// The profile the dropdown shows for `features`: the one last chosen while it
    /// exists, or else the first that matches them, or none.
    pub fn shown(&self, features: &RenderFeatures) -> Option<Profile> {
        self.selected
            .as_deref()
            .and_then(|name| self.find(name))
            .or_else(|| {
                self.all()
                    .into_iter()
                    .find(|profile| profile.matches(features))
            })
    }

    /// `typed` trimmed, if it may name a new profile or a renamed `except`.
    fn check_name(&self, typed: &str, except: Option<&str>) -> Result<String, Refusal> {
        let name = typed.trim();
        if name.is_empty() {
            return Err(Refusal::Empty);
        }
        if name.chars().count() > MAX_NAME {
            return Err(Refusal::TooLong);
        }
        let lower = name.to_lowercase();
        if let Some(other) = self
            .all()
            .into_iter()
            .filter(|profile| Some(profile.name.as_str()) != except)
            .find(|profile| profile.name.to_lowercase() == lower)
        {
            return Err(Refusal::Taken(other.name));
        }
        Ok(name.to_owned())
    }

    /// The person's own profile called `name`, refusing a built-in or missing one.
    fn own(&mut self, name: &str) -> Result<&mut Profile, Refusal> {
        if built_ins().iter().any(|profile| profile.name == name) {
            return Err(Refusal::BuiltIn(name.to_owned()));
        }
        self.saved
            .iter_mut()
            .find(|profile| profile.name == name)
            .ok_or_else(|| Refusal::Missing(name.to_owned()))
    }

    /// A name no profile has yet: "My profile 1", "My profile 2" and so on.
    pub fn next_name(&self) -> String {
        (1..)
            .map(|n| format!("My profile {n}"))
            .find(|name| self.check_name(name, None).is_ok())
            .unwrap_or_default()
    }

    /// Saves `features` as a new profile called `typed`, and chooses it.
    ///
    /// # Errors
    /// The name is empty, too long or taken.
    pub fn save_new(&mut self, typed: &str, features: &RenderFeatures) -> Result<(), Refusal> {
        let name = self.check_name(typed, None)?;
        self.saved.push(Profile {
            name: name.clone(),
            settings: capture(features),
            built_in: false,
        });
        self.selected = Some(name);
        Ok(())
    }

    /// Saves `features` over the person's own profile `name`, and chooses it.
    ///
    /// # Errors
    /// The profile is built in or missing.
    pub fn save(&mut self, name: &str, features: &RenderFeatures) -> Result<(), Refusal> {
        self.own(name)?.settings = capture(features);
        self.selected = Some(name.to_owned());
        Ok(())
    }

    /// Renames the person's own profile `name` to `typed`.
    ///
    /// # Errors
    /// The profile is built in or missing, or the new name is empty, too long or taken.
    pub fn rename(&mut self, name: &str, typed: &str) -> Result<(), Refusal> {
        let new = self.check_name(typed, Some(name))?;
        self.own(name)?.name = new.clone();
        if self.selected.as_deref() == Some(name) {
            self.selected = Some(new);
        }
        Ok(())
    }

    /// Deletes the person's own profile `name`. The settings stay as they are.
    ///
    /// # Errors
    /// The profile is built in or missing.
    pub fn delete(&mut self, name: &str) -> Result<(), Refusal> {
        self.own(name)?;
        self.saved.retain(|profile| profile.name != name);
        if self.selected.as_deref() == Some(name) {
            self.selected = None;
        }
        Ok(())
    }

    /// The value kept under [`PROFILES_KEY`].
    pub fn to_value(&self) -> Value {
        let saved: Vec<Value> = self
            .saved
            .iter()
            .map(|profile| {
                json!({
                    "name": profile.name,
                    "settings": serde_json::to_value(profile.settings).unwrap_or(Value::Null),
                })
            })
            .collect();
        json!({ "version": VERSION, "profiles": saved })
    }

    /// The profiles in a kept value, or `None` for one this UI can't read, such as a
    /// newer version's. A profile that is unreadable, unnamed, named twice or named as
    /// a built-in one is skipped. Which profile is chosen isn't kept with them: each
    /// client keeps its own ([`Profiles::choose`]), and a `selected` an earlier build
    /// kept there is ignored.
    pub fn from_value(value: &Value) -> Option<Self> {
        if value.get("version")?.as_u64()? != VERSION {
            return None;
        }
        let mut profiles = Self::default();
        for entry in value.get("profiles")?.as_array()? {
            let Some(name) = entry.get("name").and_then(Value::as_str) else {
                continue;
            };
            let Some(settings) = entry
                .get("settings")
                .and_then(|settings| serde_json::from_value(settings.clone()).ok())
            else {
                continue;
            };
            if let Ok(name) = profiles.check_name(name, None) {
                profiles.saved.push(Profile {
                    name,
                    settings,
                    built_in: false,
                });
            }
        }
        Some(profiles)
    }

    /// Chooses `name`, if a profile has it; else chooses none.
    pub fn choose(&mut self, name: Option<String>) {
        self.selected = name.filter(|name| self.find(name).is_some());
    }

    /// The profiles kept as `kept` (`None` when nothing is), with `edit` made and
    /// `selected`, this client's choice, carried over. Every edit is made on what is
    /// kept now, read just before it is written, rather than on the copy the page read
    /// when it opened, so a profile another client saved, renamed or deleted since
    /// isn't undone.
    ///
    /// # Errors
    /// [`Rebase::Unreadable`] for a kept value this UI can't read, or
    /// [`Rebase::Refused`] with the refusal and the kept profiles when the edit no
    /// longer applies to them, for example a name another client has taken since.
    pub fn rebase(
        kept: Option<&Value>,
        selected: Option<String>,
        edit: &Edit,
    ) -> Result<Self, Rebase> {
        let mut profiles = match kept {
            Some(value) => Self::from_value(value).ok_or(Rebase::Unreadable)?,
            None => Self::default(),
        };
        profiles.choose(selected);
        let done = match edit {
            Edit::SaveNew(name, features) => profiles.save_new(name, features),
            Edit::Save(name, features) => profiles.save(name, features),
            Edit::Rename(name, typed) => profiles.rename(name, typed),
            Edit::Delete(name) => profiles.delete(name),
        };
        match done {
            Ok(()) => Ok(profiles),
            Err(refusal) => Err(Rebase::Refused(refusal, profiles)),
        }
    }
}

/// An edit of the person's own profiles, made on the kept ones with [`Profiles::rebase`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    /// Save these settings as a new profile of the typed name.
    SaveNew(String, RenderFeatures),
    /// Save these settings over the profile of this name.
    Save(String, RenderFeatures),
    /// Rename the profile of the first name to the typed second.
    Rename(String, String),
    /// Delete the profile of this name.
    Delete(String),
}

/// Why [`Profiles::rebase`] made no edit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rebase {
    /// What is kept is a value this UI can't read, such as a newer version's.
    Unreadable,
    /// The edit was refused on the kept profiles, which come with it.
    Refused(Refusal, Profiles),
}

/// Where a session with no server in front keeps the profiles: the browser's storage.
const BROWSER_KEY: &str = "jstream.rendering-profiles";

/// Where this browser keeps the name of the profile it last chose: each client has its
/// own, so choosing one on another client doesn't change what this one shows.
const CHOSEN_KEY: &str = "jstream.rendering-profile";

/// The profile this browser last chose, if storage holds one.
fn kept_choice() -> Option<String> {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| storage.get_item(CHOSEN_KEY).ok().flatten())
}

/// Keeps `name` as the profile this browser last chose, or forgets it, when the browser
/// has storage.
fn keep_choice(name: Option<&str>) {
    if let Ok(Some(storage)) = window().local_storage() {
        let _ = match name {
            Some(name) => storage.set_item(CHOSEN_KEY, name),
            None => storage.remove_item(CHOSEN_KEY),
        };
    }
}

/// Where the profiles are kept for this session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Keeper {
    /// The server, under [`PROFILES_KEY`].
    Server,
    /// The browser, under [`BROWSER_KEY`].
    Browser,
    /// Nowhere: what is kept is a newer UI's, and this one leaves it alone.
    Nowhere,
}

/// The profiles the browser keeps, if any.
fn browser_kept() -> Option<Value> {
    window()
        .local_storage()
        .ok()
        .flatten()
        .and_then(|storage| storage.get_item(BROWSER_KEY).ok().flatten())
        .and_then(|text| serde_json::from_str(&text).ok())
}

/// What the profile row is asking for a name for.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Naming {
    /// A new profile with the settings as they are.
    New,
    /// The person's own profile of this name.
    Rename(String),
}

/// The 3D rendering page's profile row: a dropdown of the profiles that applies the one
/// chosen, marked Modified while a setting differs from it, with Save, Revert, Save as
/// new…, Rename… and Delete. `features` are the page's settings, kept current by its
/// other rows; a failure is put in `error`.
#[component]
pub fn ProfileRow(
    /// The page's settings, as the engine last reported or was sent them.
    features: RwSignal<Option<RenderFeatures>>,
    /// The page's error line.
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let session = use_context::<SessionContext>().and_then(|context| context.get());
    let control = StoredValue::new_local(session.map(|session| session.control));
    let profiles = RwSignal::new(Profiles::default());
    let keeper = RwSignal::new(Keeper::Nowhere);
    let naming = RwSignal::new(None::<Naming>);
    let typed = RwSignal::new(String::new());
    let refusal = RwSignal::new(None::<String>);
    let deleting = RwSignal::new(None::<String>);

    if let Some(control) = control.get_value() {
        spawn_local(async move {
            let kept = ui_settings::get(&*control, PROFILES_KEY).await;
            let (read, kept_by) = match kept {
                Ok(Kept::Value(value)) => match Profiles::from_value(&value) {
                    Some(read) => (read, Keeper::Server),
                    None => (Profiles::default(), Keeper::Nowhere),
                },
                Ok(Kept::Nothing) => (Profiles::default(), Keeper::Server),
                Ok(Kept::Unserved) => match browser_kept() {
                    Some(value) => match Profiles::from_value(&value) {
                        Some(read) => (read, Keeper::Browser),
                        None => (Profiles::default(), Keeper::Nowhere),
                    },
                    None => (Profiles::default(), Keeper::Browser),
                },
                Err(message) => {
                    error.try_set(Some(message));
                    (Profiles::default(), Keeper::Nowhere)
                }
            };
            let mut read = read;
            read.choose(kept_choice());
            profiles.try_set(read);
            keeper.try_set(kept_by);
        });
    }

    // Makes `edit` on the profiles as they are kept now, read again just before the
    // write, so another client's change since the page opened is kept too. A refusal
    // goes to `refused`; either way the page then shows the kept profiles.
    let commit = move |edit: Edit, refused: RwSignal<Option<String>>, done: Box<dyn FnOnce()>| {
        let selected = profiles.with_untracked(|profiles| profiles.selected.clone());
        let land = move |result: Result<Profiles, Rebase>| -> Option<Value> {
            match result {
                Ok(next) => {
                    keep_choice(next.selected.as_deref());
                    let value = next.to_value();
                    profiles.try_set(next);
                    refused.try_set(None);
                    done();
                    Some(value)
                }
                Err(Rebase::Refused(why, kept)) => {
                    profiles.try_set(kept);
                    refused.try_set(Some(why.to_string()));
                    None
                }
                Err(Rebase::Unreadable) => {
                    keeper.try_set(Keeper::Nowhere);
                    refused.try_set(Some(
                        "A newer version of JStream has changed the profiles; this one leaves them alone."
                            .to_owned(),
                    ));
                    None
                }
            }
        };
        match keeper.get_untracked() {
            Keeper::Server => {
                let Some(control) = control.get_value() else {
                    return;
                };
                spawn_local(async move {
                    let kept = match ui_settings::get(&*control, PROFILES_KEY).await {
                        Ok(Kept::Value(value)) => Some(value),
                        Ok(Kept::Nothing | Kept::Unserved) => None,
                        Err(message) => {
                            refused.try_set(Some(message));
                            return;
                        }
                    };
                    let result = Profiles::rebase(kept.as_ref(), selected, &edit);
                    if let Some(value) = land(result)
                        && let Err(message) = ui_settings::set(&*control, PROFILES_KEY, value).await
                    {
                        error.try_set(Some(message));
                    }
                });
            }
            Keeper::Browser => {
                let result = Profiles::rebase(browser_kept().as_ref(), selected, &edit);
                if let Some(value) = land(result)
                    && let Ok(Some(storage)) = window().local_storage()
                {
                    let _ = storage.set_item(BROWSER_KEY, &value.to_string());
                }
            }
            Keeper::Nowhere => {}
        }
    };

    // Sends a profile's settings, reading the engine's back if it refuses them.
    let apply = move |settings: RenderFeaturesChange| {
        features.update(|now| *now = now.map(|now| now.with(&settings)));
        error.set(None);
        let Some(control) = control.get_value() else {
            return;
        };
        spawn_local(async move {
            if let Err(message) = rendering::set(&*control, settings).await {
                if let Ok(read) = rendering::read(&*control).await {
                    features.try_set(read);
                }
                error.try_set(Some(message));
            }
        });
    };

    let shown = Memo::new(move |_| {
        features
            .get()
            .and_then(|now| profiles.with(|profiles| profiles.shown(&now)))
    });
    let modified = move || {
        features
            .get()
            .zip(shown.get())
            .is_some_and(|(now, profile)| !profile.matches(&now))
    };
    let own = move || shown.get().is_some_and(|profile| !profile.built_in);
    let can_keep = move || keeper.get() != Keeper::Nowhere;

    let choose = move |name: String| {
        let Some(profile) = profiles.with_untracked(|profiles| profiles.find(&name)) else {
            return;
        };
        naming.set(None);
        deleting.set(None);
        keep_choice(Some(&name));
        profiles.update(|profiles| profiles.choose(Some(name)));
        apply(profile.settings);
    };
    let revert = move |_| {
        if let Some(profile) = shown.get_untracked() {
            apply(profile.settings);
        }
    };
    let save = move |_| {
        let (Some(now), Some(profile)) = (features.get_untracked(), shown.get_untracked()) else {
            return;
        };
        commit(Edit::Save(profile.name, now), error, Box::new(|| {}));
    };
    let begin = move |asked: Naming| {
        let start = match &asked {
            Naming::New => profiles.with_untracked(Profiles::next_name),
            Naming::Rename(name) => name.clone(),
        };
        typed.set(start);
        refusal.set(None);
        deleting.set(None);
        naming.set(Some(asked));
    };
    let finish = move |event: leptos::ev::SubmitEvent| {
        event.prevent_default();
        let Some(asked) = naming.get_untracked() else {
            return;
        };
        let edit = match asked {
            Naming::New => match features.get_untracked() {
                Some(now) => Edit::SaveNew(typed.get_untracked(), now),
                None => return,
            },
            Naming::Rename(name) => Edit::Rename(name, typed.get_untracked()),
        };
        commit(edit, refusal, Box::new(move || naming.set(None)));
    };
    let delete = move |_| {
        let Some(name) = deleting.get_untracked() else {
            return;
        };
        deleting.set(None);
        commit(Edit::Delete(name), error, Box::new(|| {}));
    };

    let option = move |profile: Profile| {
        let name = profile.name.clone();
        let label = profile.name.clone();
        view! {
            <option
                value=name.clone()
                prop:selected=move || shown.get().is_some_and(|shown| shown.name == name)
            >
                {label}
            </option>
        }
    };

    view! {
        <section class="prop-section rendering-profiles">
            <h4 class="eyebrow">"Profile"</h4>
            <div class="prop-grid">
                <div class="prop-row rendering-profile">
                    <label class="prop-label" for="setting-rendering-profile">
                        "Profile"
                        <Info text="A profile is a named set of the settings on this page, applied all at once. Low, Medium and High are built in and leave the texture memory and 3D model limits as they are. Save as new keeps the settings as they are now under a name of your own, which you can save over, rename or delete. Profiles are kept with your other UI settings." />
                    </label>
                    <div class="prop-control wide">
                        <select
                            id="setting-rendering-profile"
                            aria-label="Profile"
                            on:change=move |event| choose(event_target_value(&event))
                        >
                            <option value="" disabled prop:selected=move || shown.get().is_none()>
                                "Custom"
                            </option>
                            <optgroup label="Built in">
                                {built_ins().into_iter().map(option).collect_view()}
                            </optgroup>
                            {move || {
                                let saved = profiles.with(|profiles| profiles.saved.clone());
                                (!saved.is_empty()).then(|| view! {
                                    <optgroup label="Saved">
                                        {saved.into_iter().map(option).collect_view()}
                                    </optgroup>
                                })
                            }}
                        </select>
                        <Show when=modified>
                            <span class="badge rendering-profile-modified">"Modified"</span>
                        </Show>
                        <button
                            disabled=move || !(own() && modified() && can_keep())
                            title="Keep the settings as they are now in this profile"
                            on:click=save
                        >
                            "Save"
                        </button>
                        <button
                            disabled=move || !modified()
                            title="Put back the profile's settings"
                            on:click=revert
                        >
                            "Revert"
                        </button>
                        <button
                            disabled=move || !can_keep() || features.get().is_none()
                            on:click=move |_| begin(Naming::New)
                        >
                            "Save as new…"
                        </button>
                        <button
                            disabled=move || !(own() && can_keep())
                            on:click=move |_| {
                                if let Some(profile) = shown.get_untracked() {
                                    begin(Naming::Rename(profile.name));
                                }
                            }
                        >
                            "Rename…"
                        </button>
                        <button
                            class="danger secondary"
                            disabled=move || !(own() && can_keep())
                            on:click=move |_| {
                                naming.set(None);
                                deleting.set(shown.get_untracked().map(|profile| profile.name));
                            }
                        >
                            "Delete"
                        </button>
                        {move || naming.get().map(|asked| {
                            let what = match asked {
                                Naming::New => "Name of the new profile",
                                Naming::Rename(_) => "New name of the profile",
                            };
                            view! {
                                <form class="rendering-profile-name" on:submit=finish>
                                    <input
                                        type="text"
                                        aria-label=what
                                        maxlength=MAX_NAME.to_string()
                                        prop:value=move || typed.get()
                                        on:input=move |event| typed.set(event_target_value(&event))
                                    />
                                    <button type="submit">"OK"</button>
                                    <button type="button" on:click=move |_| naming.set(None)>
                                        "Cancel"
                                    </button>
                                </form>
                            }
                        })}
                        {move || refusal.get().filter(|_| naming.get().is_some()).map(|why| view! {
                            <p class="help settings-error" role="alert">{why}</p>
                        })}
                        {move || deleting.get().map(|name| view! {
                            <div class="confirm" role="alertdialog">
                                <p>{format!("Delete the profile “{name}”? The settings stay as they are.")}</p>
                                <button class="danger" on:click=delete>"Delete"</button>
                                <button on:click=move |_| deleting.set(None)>"Cancel"</button>
                            </div>
                        })}
                        <p class="help">
                            {move || match (shown.get(), keeper.get()) {
                                (_, Keeper::Nowhere) => "Profiles saved by a newer version of JStream are kept; this one can apply the built-in ones only.",
                                (Some(profile), _) if profile.built_in && modified() => "Built-in profiles can't be changed: save as a new profile to keep these settings.",
                                (None, _) => "These settings match no profile: save them as a new one to keep them.",
                                _ => "Applies every setting the profile names at once.",
                            }}
                        </p>
                    </div>
                </div>
            </div>
        </section>
    }
}

#[cfg(test)]
mod tests {
    use super::{Edit, MAX_NAME, Profiles, Rebase, Refusal, built_ins, capture};
    use jstream_protocol::{
        MODEL_MEMORY_MIB, PostAntialiasing, RenderFeatures, RenderFeaturesChange,
    };
    use serde_json::json;

    #[test]
    fn a_new_install_shows_medium() {
        let profiles = Profiles::default();
        let shown = profiles.shown(&RenderFeatures::DEFAULT).expect("a profile");
        assert_eq!(shown.name, "Medium");
        assert!(shown.matches(&RenderFeatures::DEFAULT));
    }

    #[test]
    fn the_built_ins_go_from_cheapest_to_sharpest() {
        let [low, medium, high] = built_ins();
        let at = |profile: &super::Profile| RenderFeatures::DEFAULT.with(&profile.settings);
        let (low, medium, high) = (at(&low), at(&medium), at(&high));
        assert!(!low.ambient_occlusion && !low.reflection_probes);
        assert!(!low.screen_space_reflections && high.screen_space_reflections);
        assert!(low.model_antialiasing < medium.model_antialiasing);
        assert!(medium.model_antialiasing < high.model_antialiasing);
        assert!(low.screen_space_steps < high.screen_space_steps);
        assert_eq!(low.model_post_antialiasing, PostAntialiasing::Fxaa);
        assert_eq!(high.model_resolution, 100);
        // Every value is one the engine accepts.
        for features in [low, medium, high] {
            assert!(capture(&features).model_limit_refusal().is_none());
        }
    }

    #[test]
    fn the_built_ins_leave_the_model_limits_alone() {
        let roomy = RenderFeatures {
            model_max_mib: MODEL_MEMORY_MIB[5],
            compact_textures: false,
            ..RenderFeatures::DEFAULT
        };
        for profile in built_ins() {
            let applied = roomy.with(&profile.settings);
            assert_eq!(
                applied.model_max_mib, MODEL_MEMORY_MIB[5],
                "{}",
                profile.name
            );
            assert!(!applied.compact_textures, "{}", profile.name);
        }
        // So Medium still matches with roomier limits.
        assert_eq!(
            Profiles::default().shown(&roomy).map(|p| p.name).as_deref(),
            Some("Medium")
        );
    }

    #[test]
    fn a_changed_setting_shows_the_profile_modified() {
        let profiles = Profiles {
            selected: Some("High".into()),
            ..Profiles::default()
        };
        let high = profiles.find("High").expect("built in");
        let features = RenderFeatures::DEFAULT.with(&high.settings);
        assert!(profiles.shown(&features).expect("shown").matches(&features));
        let changed = features.with(&RenderFeaturesChange {
            shadows: Some(false),
            ..RenderFeaturesChange::default()
        });
        let shown = profiles.shown(&changed).expect("still shown");
        assert_eq!(shown.name, "High");
        assert!(!shown.matches(&changed));
    }

    #[test]
    fn settings_no_profile_matches_show_none() {
        let odd = RenderFeatures {
            shadows: false,
            ..RenderFeatures::DEFAULT
        };
        assert_eq!(Profiles::default().shown(&odd), None);
    }

    #[test]
    fn a_profile_is_saved_renamed_and_deleted() {
        let mut profiles = Profiles::default();
        let odd = RenderFeatures {
            shadows: false,
            model_max_mib: MODEL_MEMORY_MIB[4],
            ..RenderFeatures::DEFAULT
        };
        assert_eq!(profiles.next_name(), "My profile 1");
        profiles.save_new("  Stream PC ", &odd).expect("saved");
        assert_eq!(profiles.selected.as_deref(), Some("Stream PC"));
        let saved = profiles.find("Stream PC").expect("saved");
        assert!(!saved.built_in && saved.matches(&odd));
        assert_eq!(saved.settings, capture(&odd));

        let other = RenderFeatures::DEFAULT;
        profiles.save("Stream PC", &other).expect("saved over");
        assert!(profiles.find("Stream PC").expect("kept").matches(&other));

        profiles.rename("Stream PC", "Laptop").expect("renamed");
        assert_eq!(profiles.selected.as_deref(), Some("Laptop"));
        assert!(profiles.find("Stream PC").is_none());
        // A rename may change only the case.
        profiles.rename("Laptop", "laptop").expect("recased");

        profiles.delete("laptop").expect("deleted");
        assert!(profiles.saved.is_empty());
        assert_eq!(profiles.selected, None);
    }

    #[test]
    fn built_ins_can_t_be_changed() {
        let mut profiles = Profiles::default();
        let features = RenderFeatures::DEFAULT;
        for name in ["Low", "Medium", "High"] {
            assert_eq!(
                profiles.save(name, &features),
                Err(Refusal::BuiltIn(name.into()))
            );
            assert_eq!(
                profiles.rename(name, "Mine"),
                Err(Refusal::BuiltIn(name.into()))
            );
            assert_eq!(profiles.delete(name), Err(Refusal::BuiltIn(name.into())));
        }
        assert_eq!(
            profiles.delete("Nope"),
            Err(Refusal::Missing("Nope".into()))
        );
    }

    #[test]
    fn a_name_must_be_new_and_short() {
        let mut profiles = Profiles::default();
        let features = RenderFeatures::DEFAULT;
        assert_eq!(profiles.save_new("  ", &features), Err(Refusal::Empty));
        assert_eq!(
            profiles.save_new(&"x".repeat(MAX_NAME + 1), &features),
            Err(Refusal::TooLong)
        );
        assert_eq!(
            profiles.save_new("high", &features),
            Err(Refusal::Taken("High".into()))
        );
        profiles.save_new("Mine", &features).expect("saved");
        profiles.save_new("Other", &features).expect("saved");
        assert_eq!(
            profiles.rename("Other", "MINE"),
            Err(Refusal::Taken("Mine".into()))
        );
        assert_eq!(profiles.next_name(), "My profile 1");
        profiles.save_new("My profile 1", &features).expect("saved");
        assert_eq!(profiles.next_name(), "My profile 2");
    }

    #[test]
    fn profiles_are_kept_and_read_back() {
        let mut profiles = Profiles::default();
        let features = RenderFeatures {
            model_post_antialiasing: PostAntialiasing::Temporal,
            ..RenderFeatures::DEFAULT
        };
        profiles.save_new("Mine", &features).expect("saved");
        let value = profiles.to_value();
        assert_eq!(value["version"], json!(1));
        let read = Profiles::from_value(&value).expect("readable");
        assert_eq!(read.saved, profiles.saved);
        // The choice stays with the client that made it.
        assert_eq!(read.selected, None);
    }

    #[test]
    fn a_kept_value_is_read_with_care() {
        // A newer version's value is left alone.
        assert_eq!(
            Profiles::from_value(&json!({"version": 2, "profiles": []})),
            None
        );
        assert_eq!(Profiles::from_value(&json!("nonsense")), None);
        // Bad entries are skipped, and a selection naming nothing is dropped.
        let value = json!({
            "version": 1,
            "profiles": [
                {"name": "Good", "settings": {"shadows": false}},
                {"name": "Medium", "settings": {}},
                {"name": "good", "settings": {}},
                {"name": "", "settings": {}},
                {"settings": {}},
                {"name": "Bad", "settings": {"shadows": "maybe"}},
            ],
        });
        let read = Profiles::from_value(&value).expect("readable");
        let names: Vec<_> = read.saved.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Good"]);
        // Which profile is chosen is each client's own: a `selected` kept by an
        // earlier build is ignored, and none is written.
        let value = json!({"version": 1, "selected": "Low", "profiles": []});
        assert_eq!(Profiles::from_value(&value).and_then(|p| p.selected), None);
        let mut chosen = Profiles::default();
        chosen.choose(Some("Low".into()));
        assert_eq!(chosen.selected.as_deref(), Some("Low"));
        assert!(chosen.to_value().get("selected").is_none());
        chosen.choose(Some("Gone".into()));
        assert_eq!(chosen.selected, None);
    }

    /// Two clients open the page on the same profiles; each edit is made on what is
    /// kept when it is written, so neither undoes the other's.
    #[test]
    fn an_edit_keeps_what_another_client_saved_since() {
        let features = RenderFeatures::DEFAULT;
        let mut first = Profiles::default();
        first.save_new("Shared", &features).expect("saved");
        let mut kept = first.to_value();

        // Client A saves a new profile, then client B, who read the profiles before
        // A's save, saves one too: both are kept.
        kept = Profiles::rebase(Some(&kept), None, &Edit::SaveNew("A".into(), features))
            .expect("A saves")
            .to_value();
        let b = Profiles::rebase(Some(&kept), None, &Edit::SaveNew("B".into(), features))
            .expect("B saves");
        let names: Vec<_> = b.saved.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Shared", "A", "B"]);
        assert_eq!(b.selected.as_deref(), Some("B"));
        kept = b.to_value();

        // A deletes Shared; B, still showing it, renames it: refused, with the kept
        // profiles to show instead.
        kept = Profiles::rebase(
            Some(&kept),
            Some("A".into()),
            &Edit::Delete("Shared".into()),
        )
        .expect("A deletes")
        .to_value();
        let refused = Profiles::rebase(
            Some(&kept),
            Some("Shared".into()),
            &Edit::Rename("Shared".into(), "Mine".into()),
        );
        let Err(Rebase::Refused(why, shown)) = refused else {
            panic!("refused: {refused:?}");
        };
        assert_eq!(why, Refusal::Missing("Shared".into()));
        assert_eq!(
            shown.selected, None,
            "the choice of a deleted profile is dropped"
        );
        assert_eq!(shown.saved.len(), 2);

        // A name another client took since is refused too.
        let taken = Profiles::rebase(Some(&kept), None, &Edit::SaveNew("a".into(), features));
        assert!(matches!(taken, Err(Rebase::Refused(Refusal::Taken(name), _)) if name == "A"));
    }

    #[test]
    fn an_edit_on_nothing_kept_or_a_newer_value() {
        let features = RenderFeatures::DEFAULT;
        let first = Profiles::rebase(
            None,
            Some("High".into()),
            &Edit::Save("Low".into(), features),
        );
        assert!(matches!(
            first,
            Err(Rebase::Refused(Refusal::BuiltIn(_), _))
        ));
        let saved =
            Profiles::rebase(None, None, &Edit::SaveNew("Mine".into(), features)).expect("saved");
        assert_eq!(saved.saved.len(), 1);
        let newer = json!({"version": 2, "profiles": []});
        assert_eq!(
            Profiles::rebase(Some(&newer), None, &Edit::SaveNew("Mine".into(), features)),
            Err(Rebase::Unreadable)
        );
    }
}
