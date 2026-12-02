//! The shader library (ADR-0302): built-in shaders a person starts a custom shader filter
//! or a shader source from, sorted into categories, and their own shaders saved under
//! User.
//!
//! **Built in.** Each entry is one file, `shaders/library/<folder>/<id>.wgsl`, written
//! exactly as the shader editor writes a shader (its `// @name`, `// @param` and, for a
//! source, `// @size`, `// @feedback` and `// @audio` lines), and one row of
//! [`ENTRIES`]. Its category says whether it is a filter or a source. The comment
//! paragraph after its `// @name` line is its description ([`about`]). Its preview is
//! `shaders/shader-previews/<id>.png`, which trunk copies into the bundle; `jstream-effects`'s
//! library test loads and draws every entry from the manifests in `shaders/packs.snap`,
//! which [`snapshot`] writes, and renders the previews again with
//! `JSTREAM_LIBRARY_PREVIEWS` set.
//!
//! **User.** Save to library writes the editor's text as a pack of its own, `library-<slug>`
//! ([`USER_PREFIX`]), through `pack.write` like any custom shader, so a person's library
//! lives in the engine's packs folder, follows them to every client, and each saved
//! shader is also a kind in Add filter or Add source. User lists the loaded kinds of those
//! packs ([`user_entries`]).
//!
//! Picking an entry copies its text into the shader being edited: the pack the filter or
//! source already has is written again, so the canvas shows it a moment later, and the
//! filter's or source's settings keep their values wherever a setting keeps its ID.
//!
//! Docs: docs/UI-FEATURES.md#filters, docs/adr/0302-a-shader-library-in-the-shader-editor.md

use crate::app::SessionContext;
use crate::panels::custom_shader::{self, Mode};
use crate::store::{Studio, query};
use jstream_control::protocol::{
    Action, Call, Edit, KindCategory, KindSummary, Query, QueryResult, Reference, Settings,
    SourceId, SourceKind,
};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

/// The first part of every User shader's pack ID.
pub const USER_PREFIX: &str = "library-";

/// The longest pack ID the engine takes (`jstream_effects::MAX_ID_LEN`).
const MAX_PACK_ID: usize = 32;

/// A shelf of the library.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Category {
    /// Colour grading, looks, black and white, false colour.
    Color,
    /// Blurs, sharpening, glow.
    Blur,
    /// Chroma, luma and colour keys.
    Keying,
    /// Edges, pixels, halftone, paint.
    Stylize,
    /// Ripples, swirls, lenses, mirrors.
    Distort,
    /// CRT, VHS, film, glitch, dither.
    Retro,
    /// Plasma, noise, gradients, tiles.
    Patterns,
    /// Stars, nebulae, tunnels, galaxies.
    Space,
    /// Raymarched 3D scenes.
    Raymarched,
    /// Mandelbrot, Julia and friends.
    Fractals,
    /// Particles: fireflies, snow, rain, bokeh.
    Particles,
    /// Shaders that read their own last frame: trails, reaction-diffusion.
    Feedback,
    /// Shaders that hear audio.
    Audio,
    /// Shaders that follow the song's beat and a DAW's Mods and notes.
    Music,
    /// Skies for 3D scenes and backdrops.
    Sky,
    /// Tileable floors for a plane model or a card lying flat.
    Ground,
    /// Colour bars, grids, countdowns.
    Utility,
    /// Shaders that read a scene's picture.
    Scenes,
    /// The person's own shaders.
    User,
}

impl Category {
    /// Every category, in the order the library lists them: the filters' first, then the
    /// sources', then User.
    pub const ALL: [Category; 19] = [
        Category::Color,
        Category::Blur,
        Category::Keying,
        Category::Stylize,
        Category::Distort,
        Category::Retro,
        Category::Patterns,
        Category::Space,
        Category::Raymarched,
        Category::Fractals,
        Category::Particles,
        Category::Feedback,
        Category::Audio,
        Category::Music,
        Category::Sky,
        Category::Ground,
        Category::Utility,
        Category::Scenes,
        Category::User,
    ];

    /// The category's name in the library.
    pub fn label(self) -> &'static str {
        match self {
            Category::Color => "Colour and looks",
            Category::Blur => "Blur and sharpen",
            Category::Keying => "Keying",
            Category::Stylize => "Stylize",
            Category::Distort => "Distort",
            Category::Retro => "Retro and glitch",
            Category::Patterns => "Patterns and noise",
            Category::Space => "Space",
            Category::Raymarched => "3D (raymarched)",
            Category::Fractals => "Fractals",
            Category::Particles => "Particles",
            Category::Feedback => "Feedback",
            Category::Audio => "Audio visualizers",
            Category::Music => "Beat and DAW",
            Category::Sky => "Sky",
            Category::Ground => "Ground",
            Category::Utility => "Test patterns",
            Category::Scenes => "Scene effects",
            Category::User => "User",
        }
    }

    /// The folder of `shaders/library` its files are in; `None` for User.
    pub fn folder(self) -> Option<&'static str> {
        Some(match self {
            Category::Color => "color",
            Category::Blur => "blur",
            Category::Keying => "keying",
            Category::Stylize => "stylize",
            Category::Distort => "distort",
            Category::Retro => "retro",
            Category::Patterns => "patterns",
            Category::Space => "space",
            Category::Raymarched => "raymarched",
            Category::Fractals => "fractals",
            Category::Particles => "particles",
            Category::Feedback => "feedback",
            Category::Audio => "audio",
            Category::Music => "music",
            Category::Sky => "sky",
            Category::Ground => "ground",
            Category::Utility => "utility",
            Category::Scenes => "scenes",
            Category::User => return None,
        })
    }

    /// What its built-in shaders make; `None` for User, which holds both.
    pub fn mode(self) -> Option<Mode> {
        match self {
            Category::Color
            | Category::Blur
            | Category::Keying
            | Category::Stylize
            | Category::Distort
            | Category::Retro => Some(Mode::Filter),
            Category::User => None,
            _ => Some(Mode::Source),
        }
    }

    /// The categories an editor of `mode` lists: those whose shaders it can take, then
    /// User. Empty ones are left out.
    pub fn for_mode(mode: Mode) -> Vec<Category> {
        Category::ALL
            .into_iter()
            .filter(|c| match c.mode() {
                Some(m) => m == mode && ENTRIES.iter().any(|e| e.category == *c),
                None => true,
            })
            .collect()
    }
}

/// A built-in shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Its ID, unique in the library: its file's name and its preview's.
    pub id: &'static str,
    /// Its shelf.
    pub category: Category,
    /// The shader.
    pub text: &'static str,
}

impl Entry {
    /// What it makes.
    pub fn mode(&self) -> Mode {
        self.category.mode().unwrap_or(Mode::Filter)
    }

    /// Its `// @name`.
    pub fn name(&self) -> String {
        name_of(self.text).unwrap_or_else(|| self.id.to_owned())
    }

    /// Its description: [`about`] its text.
    pub fn about(&self) -> String {
        about(self.text)
    }

    /// Its preview's path in the bundle.
    pub fn preview(&self) -> String {
        format!("shader-previews/{}.png", self.id)
    }

    /// Whether it hears audio: its `// @audio` line.
    pub fn hears_audio(&self) -> bool {
        self.text.lines().any(|l| l.trim() == "// @audio")
    }

    /// Whether it reads what a DAW or MIDI controller is doing: a `// @daw` line.
    pub fn reads_daw(&self) -> bool {
        self.text.lines().any(|l| l.trim() == "// @daw")
    }

    /// Whether it reads a scene: a `scene` setting.
    pub fn reads_scene(&self) -> bool {
        custom_shader::declared_as(self.text, self.mode()).is_ok_and(|d| {
            d.params
                .iter()
                .any(|p| p.kind == custom_shader::ParamKind::Scene)
        })
    }
}

macro_rules! entries {
    ($($category:ident $folder:literal [$($id:literal),* $(,)?])*) => {
        &[$($(Entry {
            id: $id,
            category: Category::$category,
            text: include_str!(concat!("../../shaders/library/", $folder, "/", $id, ".wgsl")),
        },)*)*]
    };
}

/// Every built-in shader, by category.
pub const ENTRIES: &[Entry] = entries! {
    Color "color" [
        "color-grade", "teal-orange", "bleach-bypass", "cross-process", "faded-film",
        "day-for-night", "black-and-white", "sepia", "duotone", "hue-shift", "posterize",
        "invert", "thermal", "beat-color",
    ]
    Blur "blur" ["gaussian-blur", "zoom-blur", "motion-blur", "tilt-shift", "sharpen", "glow"]
    Keying "keying" ["chroma-key", "luma-key", "color-isolate"]
    Stylize "stylize" [
        "vignette", "pixelate", "edge-detect", "emboss", "halftone", "oil-paint", "toon",
        "crosshatch",
    ]
    Distort "distort" ["ripple", "swirl", "fisheye", "kaleidoscope", "mirror", "wave", "heat-haze", "beat-bump"]
    Retro "retro" [
        "crt", "vhs", "film-grain", "glitch", "chromatic-aberration", "dither", "old-film",
        "scanlines",
    ]
    Patterns "patterns" [
        "plasma", "domain-warp", "gradient-flow", "voronoi-cells", "truchet", "lava-lamp",
        "moire",
    ]
    Space "space" ["starfield", "nebula", "galaxy", "planet", "tunnel"]
    Raymarched "raymarched" ["sdf-shapes", "infinite-spheres", "terrain", "blob"]
    Fractals "fractals" ["mandelbrot", "julia", "kaleido-fractal"]
    Particles "particles" ["fireflies", "snow", "rain", "bokeh"]
    Feedback "feedback" ["reaction-diffusion", "ink-trails", "game-of-life"]
    Audio "audio" [
        "spectrum-bars", "spectrum-ring", "oscilloscope", "beat-rings", "spectrogram",
        "audio-plasma", "audio-orb",
    ]
    Music "music" ["beat-pulse", "bar-steps", "mod-bars", "piano-roll", "note-sparks"]
    Sky "sky" [
        "sunset", "night-sky", "aurora", "volumetric-clouds", "night-sky-360",
        "cloudy-sky-360", "sunset-sky-360", "rainy-sky-360", "storm-sky-360",
    ]
    Ground "ground" ["tiles", "planks", "pavers", "panels"]
    Utility "utility" ["color-bars", "grid", "checkerboard", "linear-gradient", "countdown"]
    Scenes "scenes" [
        "scene-ripple", "scene-kaleidoscope", "scene-echo", "video-wall", "scene-dissolve",
    ]
};

/// The built-in shaders on `category`'s shelf.
pub fn entries_in(category: Category) -> impl Iterator<Item = &'static Entry> {
    ENTRIES.iter().filter(move |e| e.category == category)
}

/// The built-in shader called `id`.
pub fn entry(id: &str) -> Option<&'static Entry> {
    ENTRIES.iter().find(|e| e.id == id)
}

/// A shader's `// @name`, if it has one.
pub fn name_of(text: &str) -> Option<String> {
    text.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("//")?.trim().strip_prefix("@name")?;
        rest.starts_with(char::is_whitespace)
            .then(|| rest.trim().to_owned())
            .filter(|n| !n.is_empty())
    })
}

/// A shader's description: the comment paragraph after its `// @name` line, up to the
/// first empty comment line, joined into one line. Empty when it has none.
pub fn about(text: &str) -> String {
    let mut lines = text.lines().map(str::trim);
    if !lines.any(|l| {
        l.strip_prefix("//")
            .is_some_and(|r| r.trim().starts_with("@name"))
    }) {
        return String::new();
    }
    let mut words: Vec<&str> = Vec::new();
    let mut started = false;
    for line in lines {
        let Some(rest) = line.strip_prefix("//") else {
            break;
        };
        let rest = rest.trim();
        if rest.starts_with('@') {
            break;
        }
        if rest.is_empty() {
            if started {
                break;
            }
            continue;
        }
        started = true;
        words.push(rest);
    }
    words.join(" ")
}

/// One of the person's own shaders: a `library-*` pack's kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserEntry {
    /// Its pack.
    pub pack: String,
    /// Its name, from `kind.list`.
    pub name: String,
    /// What it makes.
    pub mode: Mode,
}

/// The person's own shaders among `kinds`, by name: the kinds of [`USER_PREFIX`] packs
/// the shader editor could have written.
pub fn user_entries(kinds: &[KindSummary]) -> Vec<UserEntry> {
    let mut out: Vec<UserEntry> = kinds
        .iter()
        .filter_map(|k| {
            let pack = custom_shader::pack_of(&k.kind_id)?;
            pack.starts_with(USER_PREFIX).then_some(())?;
            let mode = match k.category {
                KindCategory::VideoFilter => Mode::Filter,
                KindCategory::Source => Mode::Source,
                _ => return None,
            };
            Some(UserEntry {
                pack: pack.to_owned(),
                name: k.name.clone(),
                mode,
            })
        })
        .collect();
    out.sort_by_key(|e| e.name.to_lowercase());
    out
}

/// The pack a shader called `name` is saved to the library as: [`USER_PREFIX`] and its
/// name in lower-case letters, digits and `-`, at most 32 characters in all.
pub fn user_pack(name: &str) -> String {
    let mut slug = String::new();
    for c in name.chars().flat_map(char::to_lowercase) {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let room = MAX_PACK_ID - USER_PREFIX.len();
    let mut slug: String = slug.chars().take(room).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        slug.push_str("shader");
    }
    format!("{USER_PREFIX}{slug}")
}

/// Every built-in entry's manifest, as the editor writes it for a pack named after the
/// entry, under a `=== <folder>/<id>` line: what `shaders/packs.snap` holds, for
/// `jstream-effects`'s library test.
pub fn snapshot() -> String {
    let mut out = String::from(
        "# The manifest the shader editor writes for each built-in library shader \
         (crates/jstream-ui/src/panels/shader_library.rs).\n\
         # Written by its test with JSTREAM_BLESS=1; jstream-effects loads and draws each one.\n",
    );
    for e in ENTRIES {
        let folder = e.category.folder().unwrap_or_default();
        let files = custom_shader::pack_files_as(e.mode(), e.id, e.text)
            .unwrap_or_else(|error| panic!("{folder}/{}: {error}", e.id));
        let manifest = files
            .iter()
            .find(|f| f.path == custom_shader::MANIFEST_FILE)
            .and_then(|f| match &f.content {
                jstream_control::protocol::PackContent::Text(t) => Some(t.clone()),
                _ => None,
            })
            .unwrap_or_default();
        out.push_str(&format!("=== {folder}/{}\n{manifest}", e.id));
    }
    out
}

/// `text` with its `// @name` line saying `name`: the line replaced where it has one,
/// added at the top where it hasn't.
pub fn with_name(text: &str, name: &str) -> String {
    let name = name.trim();
    let mut done = false;
    let mut out: Vec<String> = Vec::new();
    for line in text.split('\n') {
        let is_name = line
            .trim()
            .strip_prefix("//")
            .map(str::trim)
            .and_then(|r| r.strip_prefix("@name"))
            .is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace));
        if is_name && !done {
            out.push(format!("// @name {name}"));
            done = true;
        } else {
            out.push(line.to_owned());
        }
    }
    let joined = out.join("\n");
    if done {
        joined
    } else {
        format!("// @name {name}\n{joined}")
    }
}

/// What a shader source that hears audio hears: its `audio` and `audio_source`
/// settings (ADR-0093) as one choice.
#[derive(Clone, Debug, PartialEq)]
pub enum Hears {
    /// Neither set: the program mix.
    Mix,
    /// `audio`: a bus after its fader.
    Bus(Value),
    /// `audio_source`: one source, before any bus.
    Source(Value),
}

impl Hears {
    /// What `settings` hear: the source when `audio_source` names one, which wins over
    /// `audio`, as the engine reads them.
    pub fn of(settings: &Settings) -> Hears {
        let set = |id: &str| settings.0.get(id).filter(|v| !v.is_null()).cloned();
        match (set("audio_source"), set("audio")) {
            (Some(source), _) => Hears::Source(source),
            (None, Some(bus)) => Hears::Bus(bus),
            _ => Hears::Mix,
        }
    }

    /// The choice's value in the picker: empty for the mix, else its reference's JSON.
    pub fn key(&self) -> String {
        match self {
            Hears::Mix => String::new(),
            Hears::Bus(v) | Hears::Source(v) => v.to_string(),
        }
    }

    /// The choice a picker's value names.
    pub fn from_key(key: &str) -> Hears {
        match serde_json::from_str::<Reference>(key) {
            Ok(r @ Reference::Bus { .. }) => Hears::Bus(r.to_value()),
            Ok(r @ Reference::Source { .. }) => Hears::Source(r.to_value()),
            _ => Hears::Mix,
        }
    }

    /// The `source.set_settings` patch that makes a source hear this, setting both.
    pub fn patch(&self) -> Settings {
        let (audio, source) = match self {
            Hears::Mix => (Value::Null, Value::Null),
            Hears::Bus(v) => (v.clone(), Value::Null),
            Hears::Source(v) => (Value::Null, v.clone()),
        };
        let mut patch = Settings::new();
        patch.insert("audio", audio);
        patch.insert("audio_source", source);
        patch
    }
}

/// What a shader source of `source_id` hears, as a picker of the program mix, each bus
/// and each other source with audio. A change is sent at once, as one undo step.
#[component]
pub fn HearsPicker(
    /// The shader source.
    source_id: SourceId,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let own = source_id.clone();
    let current = Memo::new(move |_| {
        studio.collection.with(|c| {
            c.as_ref()
                .and_then(|c| c.source(&own))
                .map_or(Hears::Mix, |s| Hears::of(&s.settings))
        })
    });
    let choices = {
        let own = source_id.clone();
        move || {
            studio.collection.with(|c| {
                let Some(c) = c.as_ref() else {
                    return Vec::new();
                };
                let buses = c.buses.iter().map(|b| {
                    let r = Reference::Bus {
                        bus_id: b.bus_id.clone(),
                    };
                    (r.to_value().to_string(), format!("Bus: {}", b.name))
                });
                let sources = c
                    .sources
                    .iter()
                    .filter(|s| {
                        s.source_id != own
                            && s.audio.is_some()
                            && !matches!(s.kind, SourceKind::Scene { .. })
                    })
                    .map(|s| {
                        let r = Reference::Source {
                            source_id: s.source_id.clone(),
                        };
                        (r.to_value().to_string(), format!("Source: {}", s.name))
                    });
                buses.chain(sources).collect::<Vec<_>>()
            })
        }
    };
    let on_change = move |event: leptos::ev::Event| {
        let Some(s) = session.get() else {
            return;
        };
        let hears = Hears::from_key(&event_target_value(&event));
        studio.apply(
            &s,
            vec![Edit::SourceSetSettings {
                source_id: source_id.clone(),
                patch: hears.patch(),
            }],
        );
    };
    view! {
        <label class="shader-hears">
            <span>"Hears"</span>
            <select aria-label="What the shader hears" prop:value=move || current.get().key() on:change=on_change>
                <option value="">"Program mix"</option>
                {move || {
                    choices()
                        .into_iter()
                        .map(|(value, name)| view! { <option value=value>{name}</option> })
                        .collect_view()
                }}
            </select>
        </label>
    }
}

/// Which card the library has picked: a built-in entry's ID, or a User shader's pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Picked {
    /// A built-in entry.
    Entry(&'static str),
    /// A User shader.
    User(String),
}

/// The library, in place of the shader's text in the editor: the categories an editor of
/// `mode` lists down the side, and the shaders of the one open as cards with their
/// previews. Picking a card hands its text to `pick`.
#[component]
pub fn LibraryPanel(
    /// What the editor makes.
    mode: Mode,
    /// The card picked, if any.
    picked: RwSignal<Option<Picked>>,
    /// Takes a picked shader's text.
    pick: impl Fn(String) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let studio = expect_context::<Studio>();
    let session = expect_context::<SessionContext>();
    let categories = Category::for_mode(mode);
    let open = RwSignal::new(categories.first().copied().unwrap_or(Category::User));
    let problem = RwSignal::new(None::<String>);
    let deleting = RwSignal::new(None::<String>);
    let users = Memo::new(move |_| {
        studio.kinds.with(|k| {
            user_entries(k.as_deref().unwrap_or_default())
                .into_iter()
                .filter(|e| e.mode == mode)
                .collect::<Vec<_>>()
        })
    });
    let side = categories
        .into_iter()
        .map(|c| {
            let count = move || match c {
                Category::User => users.with(Vec::len),
                c => entries_in(c).count(),
            };
            view! {
                <button
                    type="button"
                    class="shader-lib-category"
                    class:open=move || open.get() == c
                    aria-pressed=move || (open.get() == c).to_string()
                    on:click=move |_| open.set(c)
                >
                    <span>{c.label()}</span>
                    <span class="shader-lib-count">{count}</span>
                </button>
            }
        })
        .collect_view();
    let read_user = move |pack: String| {
        let Some(s) = session.get() else {
            return;
        };
        picked.set(Some(Picked::User(pack.clone())));
        problem.set(None);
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
                Ok(opened) => pick(opened.wgsl),
                Err(error) => _ = problem.try_set(Some(error)),
            }
        });
    };
    let delete_user = move |pack: String| {
        let Some(s) = session.get() else {
            return;
        };
        deleting.set(None);
        spawn_local(async move {
            let action = Action::PackDelete { pack };
            match s.control.call(Call::Action { action }).await {
                Ok(_) => studio.relist_kinds(&s).await,
                Err(error) => _ = problem.try_set(Some(error.to_string())),
            }
        });
    };
    let built_in = move |c: Category| {
        entries_in(c)
            .map(|e| {
                let id = e.id;
                let chosen = move || picked.get() == Some(Picked::Entry(id));
                let badges = [
                    e.hears_audio().then_some("Hears audio"),
                    e.reads_daw().then_some("Reads the DAW"),
                    e.text.lines().any(|l| l.trim() == "// @feedback").then_some("Trails"),
                    e.reads_scene().then_some("Reads a scene"),
                ];
                view! {
                    <li>
                        <button
                            type="button"
                            class="shader-lib-card"
                            class:picked=chosen
                            aria-pressed=move || chosen().to_string()
                            on:click=move |_| {
                                picked.set(Some(Picked::Entry(id)));
                                pick(e.text.to_owned());
                            }
                        >
                            <img class="shader-lib-preview" src=e.preview() alt="" loading="lazy" />
                            <span class="shader-lib-name">{e.name()}</span>
                            <span class="shader-lib-about">{e.about()}</span>
                            <span class="shader-lib-badges">
                                {badges.into_iter().flatten().map(|b| view! { <span class="chip">{b}</span> }).collect_view()}
                            </span>
                        </button>
                    </li>
                }
                .into_any()
            })
            .collect_view()
            .into_any()
    };
    let user_cards = move || {
        let list = users.get();
        if list.is_empty() {
            return view! {
                <li class="shader-lib-empty">
                    "Your own shaders show here. Save one with Save to library… under the shader's text."
                </li>
            }
            .into_any();
        }
        list.into_iter()
            .map(|u| {
                let pack = u.pack.clone();
                let chosen = {
                    let pack = pack.clone();
                    move || picked.get() == Some(Picked::User(pack.clone()))
                };
                let asking = {
                    let pack = pack.clone();
                    move || deleting.get().as_deref() == Some(pack.as_str())
                };
                let (p1, p2, p3) = (pack.clone(), pack.clone(), pack.clone());
                view! {
                    <li class="shader-lib-user">
                        <button
                            type="button"
                            class="shader-lib-card"
                            class:picked=chosen.clone()
                            aria-pressed=move || chosen().to_string()
                            on:click=move |_| read_user(p1.clone())
                        >
                            <span class="shader-lib-preview shader-lib-initial" aria-hidden="true">
                                {u.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()}
                            </span>
                            <span class="shader-lib-name">{u.name.clone()}</span>
                            <span class="shader-lib-about">{format!("Pack “{}”", u.pack)}</span>
                        </button>
                        {move || if asking() {
                            let p = p2.clone();
                            view! {
                                <span class="shader-lib-delete">
                                    <span>"Delete it? Anything added from it in Add filter or Add source stops drawing."</span>
                                    <button type="button" class="danger sm" on:click=move |_| delete_user(p.clone())>"Delete"</button>
                                    <button type="button" class="secondary sm" on:click=move |_| deleting.set(None)>"Keep"</button>
                                </span>
                            }.into_any()
                        } else {
                            let p = p3.clone();
                            view! {
                                <button type="button" class="danger secondary sm shader-lib-remove" on:click=move |_| deleting.set(Some(p.clone()))>
                                    "Delete…"
                                </button>
                            }.into_any()
                        }}
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    let cards = move || match open.get() {
        Category::User => user_cards(),
        c => built_in(c),
    };
    view! {
        <div class="shader-lib">
            <nav class="shader-lib-side" aria-label="Library categories">{side}</nav>
            <div class="shader-lib-main">
                {move || problem.get().map(|p| view! { <p class="shader-status problem" role="alert">{p}</p> })}
                <ul class="shader-lib-cards">{cards}</ul>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;

    fn library_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("shaders/library")
    }

    #[test]
    fn every_entry_declares_itself_in_its_mode() {
        for e in ENTRIES {
            let declared = custom_shader::declared_as(e.text, e.mode())
                .unwrap_or_else(|error| panic!("{}: {error}", e.id));
            assert_eq!(
                Some(declared.name.clone()),
                name_of(e.text),
                "{} has a // @name",
                e.id
            );
            assert!(!e.about().is_empty(), "{} has a description", e.id);
            assert!(
                e.about().len() <= 240,
                "{}'s description fits a line or two",
                e.id
            );
        }
    }

    #[test]
    fn entries_are_unique_and_every_file_is_listed() {
        let ids: BTreeSet<&str> = ENTRIES.iter().map(|e| e.id).collect();
        assert_eq!(ids.len(), ENTRIES.len(), "IDs are unique");
        let names: BTreeSet<String> = ENTRIES.iter().map(Entry::name).collect();
        assert_eq!(names.len(), ENTRIES.len(), "names are unique");
        for category in Category::ALL {
            let Some(folder) = category.folder() else {
                continue;
            };
            let dir = library_dir().join(folder);
            let Ok(read) = std::fs::read_dir(&dir) else {
                assert_eq!(entries_in(category).count(), 0, "{folder} has no folder");
                continue;
            };
            for file in read {
                let name = file.expect("dir entry").file_name();
                let name = name.to_string_lossy();
                let id = name
                    .strip_suffix(".wgsl")
                    .unwrap_or_else(|| panic!("{folder}/{name}"));
                assert!(
                    entries_in(category).any(|e| e.id == id),
                    "{folder}/{name} is a row of ENTRIES"
                );
            }
        }
    }

    #[test]
    fn every_entry_has_a_preview() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("shaders/shader-previews");
        for e in ENTRIES {
            assert!(
                dir.join(format!("{}.png", e.id)).is_file(),
                "{} has no preview; render them with JSTREAM_LIBRARY_PREVIEWS=1 \
                 cargo test -p jstream-effects library",
                e.id
            );
        }
    }

    #[test]
    fn the_snapshot_jstream_effects_draws_is_current() {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("shaders/packs.snap");
        let now = snapshot();
        if std::env::var_os("JSTREAM_BLESS").is_some() {
            std::fs::write(&path, &now).expect("write the snapshot");
            return;
        }
        let kept = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(
            kept == now,
            "shaders/packs.snap is out of date: run JSTREAM_BLESS=1 cargo test -p jstream-ui \
             shader_library"
        );
    }

    #[test]
    fn each_editor_lists_its_own_categories_then_user() {
        let filters = Category::for_mode(Mode::Filter);
        assert_eq!(filters.first(), Some(&Category::Color));
        assert_eq!(filters.last(), Some(&Category::User));
        assert!(filters.iter().all(|c| c.mode() != Some(Mode::Source)));
        let sources = Category::for_mode(Mode::Source);
        assert_eq!(sources.last(), Some(&Category::User));
        assert!(sources.iter().all(|c| c.mode() != Some(Mode::Filter)));
    }

    #[test]
    fn a_description_is_the_paragraph_after_the_name() {
        let text = "// @name Glow\n//\n// A soft bloom\n// on top.\n//\n// @param a float 0..1 = 0 \"A\"\n";
        assert_eq!(about(text), "A soft bloom on top.");
        assert_eq!(about("// no name\n// text\n"), "");
        assert_eq!(about("// @name X\n// @param a float 0..1 = 0 \"A\"\n"), "");
    }

    #[test]
    fn a_saved_shader_s_pack_is_its_name_made_safe() {
        assert_eq!(user_pack("My Warm Look!"), "library-my-warm-look");
        assert_eq!(user_pack("  ---  "), "library-shader");
        assert_eq!(user_pack("Été 2026"), "library-t-2026");
        let long = user_pack("a very long name that goes on and on and on");
        assert!(long.len() <= MAX_PACK_ID && !long.ends_with('-'), "{long}");
    }

    #[test]
    fn user_entries_are_the_library_packs_kinds() {
        let kind = |id: &str, category, name: &str| KindSummary {
            kind_id: id.into(),
            category,
            name: name.into(),
            version: 1,
            quarantined: false,
        };
        let kinds = vec![
            kind("library-b/shader", KindCategory::Source, "Bands"),
            kind("custom-1/shader", KindCategory::VideoFilter, "Custom"),
            kind("library-a/shader", KindCategory::VideoFilter, "amber"),
            kind("library-a/other", KindCategory::VideoFilter, "Other"),
            kind("blur", KindCategory::VideoFilter, "Blur"),
        ];
        assert_eq!(
            user_entries(&kinds),
            vec![
                UserEntry {
                    pack: "library-a".into(),
                    name: "amber".into(),
                    mode: Mode::Filter
                },
                UserEntry {
                    pack: "library-b".into(),
                    name: "Bands".into(),
                    mode: Mode::Source
                },
            ]
        );
    }

    #[test]
    fn a_saved_shader_s_name_line_follows_the_name_given() {
        assert_eq!(
            with_name(
                "// @name Old\n// @param a float 0..1 = 0 \"A\"\nfn x() {}",
                " New one "
            ),
            "// @name New one\n// @param a float 0..1 = 0 \"A\"\nfn x() {}"
        );
        assert_eq!(
            with_name("fn x() {}\n", "Fresh"),
            "// @name Fresh\nfn x() {}\n"
        );
        // A word that only starts with `@name` is not the line.
        assert_eq!(with_name("// @names\n", "N"), "// @name N\n// @names\n");
    }

    #[test]
    fn what_a_source_hears_is_one_choice_of_its_two_settings() {
        let bus = Reference::Bus {
            bus_id: jstream_control::protocol::BusId::new("bus-1"),
        }
        .to_value();
        let source = Reference::Source {
            source_id: SourceId::new("mic"),
        }
        .to_value();
        let mut settings = Settings::new();
        assert_eq!(Hears::of(&settings), Hears::Mix);
        settings.insert("audio", bus.clone());
        assert_eq!(Hears::of(&settings), Hears::Bus(bus.clone()));
        settings.insert("audio_source", source.clone());
        assert_eq!(
            Hears::of(&settings),
            Hears::Source(source.clone()),
            "a source wins"
        );
        for hears in [
            Hears::Mix,
            Hears::Bus(bus.clone()),
            Hears::Source(source.clone()),
        ] {
            assert_eq!(Hears::from_key(&hears.key()), hears);
            assert_eq!(Hears::of(&hears.patch()), hears, "the patch sets both");
            assert_eq!(hears.patch().0.len(), 2);
        }
        assert_eq!(Hears::from_key("not json"), Hears::Mix);
    }

    #[test]
    fn only_a_shader_still_the_template_opens_on_the_library() {
        assert!(custom_shader::is_template(custom_shader::TEMPLATE));
        assert!(custom_shader::is_template(custom_shader::SOURCE_TEMPLATE));
        assert!(!custom_shader::is_template(ENTRIES[0].text));
    }
}
