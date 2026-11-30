//! The 3D rendering switches (ADR-0170 decision 1): which of the costly 3D effects the
//! engine draws, for every scene at once. An application setting, like the warm budget:
//! `studio.set_rendering` changes it and `studio.get` reports it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Which of the costly 3D effects the engine draws (ADR-0170 decision 1, since 0.147).
///
/// A switch caps what every scene may use. Off, the effect is drawn nowhere, whatever a
/// scene, light or filter asks for; on, each scene gets what it asks for. No switch
/// changes the collection, so turning one back on restores every scene as it was. Every
/// switch but `screen_space_reflections` is on until `studio.set_rendering` changes it
/// ([`RenderFeatures::DEFAULT`]). `model_resolution` is not a switch of an effect: it
/// sets how many pixels 3D models are drawn with (ADR-0197).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct RenderFeatures {
    /// Shadow maps (ADR-0151 decision 3). Off, no light casts a shadow, whatever its
    /// `shadows` setting.
    #[serde(default = "on")]
    pub shadows: bool,
    /// The `ambient_occlusion` filter (ADR-0151 decision 5). Off, it passes its input
    /// through.
    #[serde(default = "on")]
    pub ambient_occlusion: bool,
    /// The `volumetric_fog` filter (ADR-0151 decision 6). Off, it passes its input
    /// through.
    #[serde(default = "on")]
    pub volumetric_fog: bool,
    /// The `floor_reflection` filter (ADR-0151 decision 4), which draws its scene a
    /// second time. Off, it passes its input through and the scene isn't redrawn.
    #[serde(default = "on")]
    pub floor_reflections: bool,
    /// Reflection probes (ADR-0170 decision 3, since 0.165), which draw their scene six
    /// times a capture. Off, no probe captures and every surface reflects its
    /// environment as without one.
    #[serde(default = "on")]
    pub reflection_probes: bool,
    /// The largest face a probe captures at, in pixels a side: one of
    /// [`PROBE_RESOLUTIONS`] (since 0.165). A probe set larger captures at this.
    #[serde(default = "max_probe")]
    pub max_probe_resolution: u32,
    /// Screen-space reflections (ADR-0170 decision 4, since 0.172), one extra pass over
    /// each scene whose `reflections` is on. Off, its surfaces reflect their probes and
    /// environment only. Off until turned on (ADR-0185), since it can cost a modest GPU
    /// its frame rate.
    #[serde(default)]
    pub screen_space_reflections: bool,
    /// How many steps a screen-space reflection's ray takes through the view depth: one
    /// of [`SCREEN_SPACE_STEPS`] (since 0.172). More finds thinner things, at more cost.
    #[serde(default = "screen_space_steps")]
    pub screen_space_steps: u32,
    /// How many pixels 3D models are drawn with, as a percentage of their canvas's width
    /// and of its height (ADR-0197, since 0.178): 0, the default, lets the engine choose,
    /// lowering it through [`MODEL_RESOLUTIONS`] while the GPU is short of time; 100
    /// always draws them whole; a smaller one always draws them at that size. Until
    /// 0.194 a fixed size was one of [`MODEL_RESOLUTIONS`]; since, it is any whole
    /// percentage in [`MODEL_RESOLUTION_RANGE`].
    #[serde(default)]
    pub model_resolution: u32,
    /// The smallest size the engine may lower 3D models to while it chooses
    /// (`model_resolution` 0), as a percentage of their canvas's width and of its height
    /// (since 0.194): any whole percentage in [`MODEL_RESOLUTION_RANGE`]. 50, the
    /// default, lets it use every size it has; 100 keeps them whole. A size between two
    /// of [`MODEL_RESOLUTIONS`] is the last one it steps down to. A fixed
    /// `model_resolution` is drawn as set, whatever this is.
    #[serde(default = "min_model")]
    pub min_model_resolution: u32,
    /// The samples each pixel of a 3D model's layer is drawn with (ADR-0242, since
    /// 0.196): multisampled anti-aliasing, one of [`MODEL_ANTIALIASING`]. 1 draws models
    /// without it, their slanted edges stepped; more smooths their edges, thin ones
    /// included, before any filter (a bloom among them) runs over the layer, at more GPU
    /// time and memory. 4, the default, is what a file or client that leaves it out
    /// reads as. A count the GPU can't draw draws with the most it can below it.
    #[serde(default = "model_antialiasing")]
    pub model_antialiasing: u32,
    /// The most GPU memory a 3D model loaded from a file may take, in MiB: its vertex
    /// and index data and its textures with their mips (since 0.207). One of
    /// [`MODEL_MEMORY_MIB`]; a model file may be read up to this size too. A model whose
    /// textures take it past this loads with its largest textures halved until it fits;
    /// one past it without them, or past the triangle or texture count, doesn't load, and
    /// its source says which.
    #[serde(default = "model_max_mib")]
    pub model_max_mib: u32,
    /// The most triangles a 3D model loaded from a file may have, one of
    /// [`MODEL_TRIANGLES`] (since 0.207).
    #[serde(default = "model_max_triangles")]
    pub model_max_triangles: u32,
    /// The most textures a 3D model loaded from a file may have, one of
    /// [`MODEL_TEXTURE_COUNTS`] (since 0.207).
    #[serde(default = "model_max_textures")]
    pub model_max_textures: u32,
    /// The longest side, in texels, a 3D model's texture keeps, one of
    /// [`MODEL_TEXTURE_SIDES`] (since 0.207): a longer one is halved until it fits, and a
    /// source's own `texture_size` may keep it smaller. A GPU that can't hold a side
    /// this long draws it smaller.
    #[serde(default = "model_max_texture_side")]
    pub model_max_texture_side: u32,
    /// Whether a 3D model's textures are block compressed as its file is loaded (since
    /// 0.211, ADR-0269): colour and data as BC1, or BC3 with alpha, and normal maps as
    /// BC5, a quarter to an eighth of the memory, which is what
    /// [`RenderFeatures::model_max_mib`] then counts. Off keeps them as straight RGBA8,
    /// every texel as the file has it, at up to eight times the memory. A GPU that
    /// samples no BC texture is given them decoded either way. Absent means `true`.
    #[serde(default = "model_compress_textures")]
    pub model_compress_textures: bool,
    /// The post-process anti-aliasing 3D models are smoothed with after they are drawn
    /// (ADR-0265, since 0.209), on top of `model_antialiasing` or in place of it: a
    /// full-screen pass that finds edges by contrast and blends across them. `off`, the
    /// default, adds no pass.
    #[serde(default)]
    pub model_post_antialiasing: PostAntialiasing,
    /// How much of each frame the `temporal` pass takes from the frames before, a
    /// percentage, one of [`TEMPORAL_HISTORY`] (ADR-0266, since 0.209): more is smoother
    /// and steadier, less ghosts less behind fast motion. 90, the default, is what a file
    /// or client that leaves it out reads as.
    #[serde(default = "model_temporal_history")]
    pub model_temporal_history: u32,
    /// Whether the engine holds the textures it makes from frames compact (since 0.212,
    /// ADR-0270): uploaded pictures and frames and the mip chains of what is placed in
    /// 3D, drawn small or shown on a model in 8-bit sRGB rather than half floats, and a
    /// sky's baked nebulae packed into three small floats, each half the GPU memory.
    /// Off keeps them as half floats, which hold light past 1 in a chain made from a
    /// scene. A reflected panorama's chain is always kept whole. A picture already
    /// uploaded keeps its format until it is uploaded again. Absent means `true`.
    #[serde(default = "compact_textures")]
    pub compact_textures: bool,
}

/// The history weights the temporal pass may take, percentages (ADR-0266).
pub const TEMPORAL_HISTORY: [u32; 4] = [70, 80, 90, 95];

fn model_temporal_history() -> u32 {
    TEMPORAL_HISTORY[2]
}

/// A post-process anti-aliasing pass over 3D models (ADR-0265, since 0.209).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PostAntialiasing {
    /// No pass: the models' edges are as their samples leave them.
    #[default]
    Off,
    /// Fast approximate anti-aliasing (FXAA): one pass, about a millisecond at 1080p on
    /// a modest GPU. It softens stepped edges, and a little of fine texture with them.
    Fxaa,
    /// Temporal anti-aliasing (ADR-0266, since 0.209): the scene's shared 3D pass drawn
    /// with one sample whose position moves a little each frame, blended along each
    /// model's motion into the frames before. The smoothest edges for the least GPU time,
    /// at the cost of a little softness, and a trace behind fast motion that
    /// `model_temporal_history` trades against steadiness. A model drawn into its own
    /// layer keeps its samples instead.
    Temporal,
    /// A pass this version of the protocol doesn't know. Never sent; produced only when
    /// parsing a pass from a newer server, so a client from 0.209 on can still read
    /// `studio.get` when a later pass is set. The engine refuses it in
    /// `studio.set_rendering` with `invalid_argument`.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// The sizes a reflection probe's faces may be, in pixels a side (ADR-0170 decision 3).
pub const PROBE_RESOLUTIONS: [u32; 3] = [128, 256, 512];

/// The steps a screen-space reflection's ray may take (ADR-0170 decision 4): low,
/// medium and high quality.
pub const SCREEN_SPACE_STEPS: [u32; 3] = [16, 32, 64];

/// 0, for the engine to choose, then the sizes it steps 3D models through while it
/// does (ADR-0197), each a percentage of the canvas's width and of its height.
pub const MODEL_RESOLUTIONS: [u32; 6] = [0, 100, 85, 75, 67, 50];

/// The percentages a fixed [`RenderFeatures::model_resolution`] and
/// [`RenderFeatures::min_model_resolution`] may be (since 0.194): any whole one from
/// the smallest of [`MODEL_RESOLUTIONS`] to 100.
pub const MODEL_RESOLUTION_RANGE: std::ops::RangeInclusive<u32> = 50..=100;

/// The samples a pixel of a 3D model's layer may be drawn with
/// ([`RenderFeatures::model_antialiasing`], ADR-0242): off, then 2x, 4x and 8x
/// multisampling.
pub const MODEL_ANTIALIASING: [u32; 4] = [1, 2, 4, 8];

/// The GPU memory a 3D model may be limited to ([`RenderFeatures::model_max_mib`]),
/// in MiB.
pub const MODEL_MEMORY_MIB: [u32; 6] = [256, 512, 1024, 2048, 4096, 8192];

/// The triangle counts a 3D model may be limited to
/// ([`RenderFeatures::model_max_triangles`]).
pub const MODEL_TRIANGLES: [u32; 6] = [
    500_000, 1_000_000, 2_000_000, 5_000_000, 10_000_000, 20_000_000,
];

/// The texture counts a 3D model may be limited to
/// ([`RenderFeatures::model_max_textures`]).
pub const MODEL_TEXTURE_COUNTS: [u32; 5] = [32, 64, 128, 256, 512];

/// The longest texture sides a 3D model's textures may be limited to
/// ([`RenderFeatures::model_max_texture_side`]), in texels.
pub const MODEL_TEXTURE_SIDES: [u32; 4] = [2048, 4096, 8192, 16_384];

fn model_compress_textures() -> bool {
    RenderFeatures::DEFAULT.model_compress_textures
}

fn compact_textures() -> bool {
    RenderFeatures::DEFAULT.compact_textures
}

fn model_max_mib() -> u32 {
    RenderFeatures::DEFAULT.model_max_mib
}

fn model_max_triangles() -> u32 {
    RenderFeatures::DEFAULT.model_max_triangles
}

fn model_max_textures() -> u32 {
    RenderFeatures::DEFAULT.model_max_textures
}

fn model_max_texture_side() -> u32 {
    RenderFeatures::DEFAULT.model_max_texture_side
}

fn model_antialiasing() -> u32 {
    MODEL_ANTIALIASING[2]
}

fn min_model() -> u32 {
    *MODEL_RESOLUTION_RANGE.start()
}

fn on() -> bool {
    true
}

fn screen_space_steps() -> u32 {
    SCREEN_SPACE_STEPS[0]
}

fn max_probe() -> u32 {
    PROBE_RESOLUTIONS[PROBE_RESOLUTIONS.len() - 1]
}

impl Default for RenderFeatures {
    fn default() -> Self {
        Self::DEFAULT
    }
}

impl RenderFeatures {
    /// What the engine draws until `studio.set_rendering` changes it: every switch on but
    /// `screen_space_reflections`, and the largest probe faces at the fewest steps (low
    /// quality, ADR-0185).
    pub const DEFAULT: Self = Self {
        screen_space_reflections: false,
        ..Self::ALL
    };

    /// Every switch on.
    pub const ALL: Self = Self {
        shadows: true,
        ambient_occlusion: true,
        volumetric_fog: true,
        floor_reflections: true,
        reflection_probes: true,
        max_probe_resolution: 512,
        screen_space_reflections: true,
        screen_space_steps: 16,
        model_resolution: 0,
        min_model_resolution: 50,
        model_antialiasing: 4,
        model_max_mib: 512,
        model_max_triangles: 2_000_000,
        model_max_textures: 64,
        model_max_texture_side: 4096,
        model_compress_textures: true,
        model_post_antialiasing: PostAntialiasing::Off,
        model_temporal_history: 90,
        compact_textures: true,
    };

    /// Whether a scene filter of `kind_id` is drawn: `false` only for a filter kind a
    /// switch that is off names.
    #[must_use]
    pub fn draws_filter(&self, kind_id: &str) -> bool {
        match kind_id {
            "ambient_occlusion" => self.ambient_occlusion,
            "volumetric_fog" => self.volumetric_fog,
            "floor_reflection" => self.floor_reflections,
            _ => true,
        }
    }

    /// These switches with each one `change` names set to its value, and the rest kept.
    #[must_use]
    pub fn with(self, change: &RenderFeaturesChange) -> Self {
        Self {
            shadows: change.shadows.unwrap_or(self.shadows),
            ambient_occlusion: change.ambient_occlusion.unwrap_or(self.ambient_occlusion),
            volumetric_fog: change.volumetric_fog.unwrap_or(self.volumetric_fog),
            floor_reflections: change.floor_reflections.unwrap_or(self.floor_reflections),
            reflection_probes: change.reflection_probes.unwrap_or(self.reflection_probes),
            max_probe_resolution: change
                .max_probe_resolution
                .unwrap_or(self.max_probe_resolution),
            screen_space_reflections: change
                .screen_space_reflections
                .unwrap_or(self.screen_space_reflections),
            screen_space_steps: change.screen_space_steps.unwrap_or(self.screen_space_steps),
            model_resolution: change.model_resolution.unwrap_or(self.model_resolution),
            min_model_resolution: change
                .min_model_resolution
                .unwrap_or(self.min_model_resolution),
            model_antialiasing: change.model_antialiasing.unwrap_or(self.model_antialiasing),
            model_max_mib: change.model_max_mib.unwrap_or(self.model_max_mib),
            model_max_triangles: change
                .model_max_triangles
                .unwrap_or(self.model_max_triangles),
            model_max_textures: change.model_max_textures.unwrap_or(self.model_max_textures),
            model_max_texture_side: change
                .model_max_texture_side
                .unwrap_or(self.model_max_texture_side),
            model_compress_textures: change
                .model_compress_textures
                .unwrap_or(self.model_compress_textures),
            model_post_antialiasing: change
                .model_post_antialiasing
                .unwrap_or(self.model_post_antialiasing),
            model_temporal_history: change
                .model_temporal_history
                .unwrap_or(self.model_temporal_history),
            compact_textures: change.compact_textures.unwrap_or(self.compact_textures),
        }
    }

    /// The face size a probe set to `resolution` captures at: the largest of
    /// [`PROBE_RESOLUTIONS`] no larger than both it and [`Self::max_probe_resolution`].
    #[must_use]
    pub fn probe_face(&self, resolution: u32) -> u32 {
        let cap = resolution.min(self.max_probe_resolution);
        PROBE_RESOLUTIONS
            .iter()
            .copied()
            .rev()
            .find(|&size| size <= cap)
            .unwrap_or(PROBE_RESOLUTIONS[0])
    }
}

/// What `studio.set_rendering` changes: each switch it names, and none it leaves out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct RenderFeaturesChange {
    /// Whether lights set to cast shadows draw them, or left out to keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadows: Option<bool>,
    /// Whether the `ambient_occlusion` filter draws, or left out to keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ambient_occlusion: Option<bool>,
    /// Whether the `volumetric_fog` filter draws, or left out to keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volumetric_fog: Option<bool>,
    /// Whether the `floor_reflection` filter draws, or left out to keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub floor_reflections: Option<bool>,
    /// Whether reflection probes capture, or left out to keep it (since 0.165).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reflection_probes: Option<bool>,
    /// The largest face a probe captures at, one of [`PROBE_RESOLUTIONS`], or left out
    /// to keep it (since 0.165). `studio.set_rendering` refuses any other size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_probe_resolution: Option<u32>,
    /// Whether screen-space reflections draw, or left out to keep it (since 0.172).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_space_reflections: Option<bool>,
    /// How many steps a screen-space reflection's ray takes, one of
    /// [`SCREEN_SPACE_STEPS`], or left out to keep it (since 0.172).
    /// `studio.set_rendering` refuses any other count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_space_steps: Option<u32>,
    /// How many pixels 3D models are drawn with, 0 to let the engine choose or a whole
    /// percentage in [`MODEL_RESOLUTION_RANGE`] (one of [`MODEL_RESOLUTIONS`] until
    /// 0.194), or left out to keep it (since 0.178). `studio.set_rendering` refuses any
    /// other value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_resolution: Option<u32>,
    /// The smallest size the engine may lower 3D models to while it chooses, a whole
    /// percentage in [`MODEL_RESOLUTION_RANGE`], or left out to keep it (since
    /// 0.194). `studio.set_rendering` refuses any other value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_model_resolution: Option<u32>,
    /// The samples a pixel of a 3D model's layer is drawn with, one of
    /// [`MODEL_ANTIALIASING`], or left out to keep it (since 0.196).
    /// `studio.set_rendering` refuses any other count.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_antialiasing: Option<u32>,
    /// The most GPU memory a 3D model loaded from a file may take, one of
    /// [`MODEL_MEMORY_MIB`], or left out to keep it (since 0.207).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_max_mib: Option<u32>,
    /// The most triangles such a model may have, one of [`MODEL_TRIANGLES`], or left out
    /// to keep it (since 0.207).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_max_triangles: Option<u32>,
    /// The most textures such a model may have, one of [`MODEL_TEXTURE_COUNTS`], or left
    /// out to keep it (since 0.207).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_max_textures: Option<u32>,
    /// The longest side its textures keep, one of [`MODEL_TEXTURE_SIDES`], or left out to
    /// keep it (since 0.207).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_max_texture_side: Option<u32>,
    /// Whether a 3D model's textures are block compressed as it loads, or left out to
    /// keep it (since 0.211).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_compress_textures: Option<bool>,
    /// The post-process anti-aliasing 3D models are smoothed with, or left out to keep
    /// it (since 0.209).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_post_antialiasing: Option<PostAntialiasing>,
    /// The temporal pass's history weight, one of [`TEMPORAL_HISTORY`], or left out to
    /// keep it (since 0.209). `studio.set_rendering` refuses any other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_temporal_history: Option<u32>,
    /// Whether the textures the engine makes from frames are held compact, or left out
    /// to keep it (since 0.212).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_textures: Option<bool>,
}

impl RenderFeaturesChange {
    /// The first of its 3D model limits that is none of its choices, as the field and
    /// why, for `studio.set_rendering` to refuse; `None` when every one it names is.
    #[must_use]
    pub fn model_limit_refusal(&self) -> Option<(&'static str, String)> {
        let check = |field: &'static str, value: Option<u32>, choices: &[u32], what: &str| {
            value
                .filter(|value| !choices.contains(value))
                .map(|value| (field, format!("{what} is one of {choices:?}, not {value}")))
        };
        check(
            "model_max_mib",
            self.model_max_mib,
            &MODEL_MEMORY_MIB,
            "a 3D model's memory limit in MiB",
        )
        .or_else(|| {
            check(
                "model_max_triangles",
                self.model_max_triangles,
                &MODEL_TRIANGLES,
                "a 3D model's triangle limit",
            )
        })
        .or_else(|| {
            check(
                "model_max_textures",
                self.model_max_textures,
                &MODEL_TEXTURE_COUNTS,
                "a 3D model's texture limit",
            )
        })
        .or_else(|| {
            check(
                "model_max_texture_side",
                self.model_max_texture_side,
                &MODEL_TEXTURE_SIDES,
                "a 3D model's longest texture side",
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::{RenderFeatures, RenderFeaturesChange};

    #[test]
    fn a_change_sets_what_it_names_and_keeps_the_rest() {
        let off = RenderFeatures::ALL.with(&RenderFeaturesChange {
            shadows: Some(false),
            floor_reflections: Some(false),
            ..RenderFeaturesChange::default()
        });
        assert!(!off.shadows && !off.floor_reflections);
        assert!(off.ambient_occlusion && off.volumetric_fog);
        assert_eq!(off.with(&RenderFeaturesChange::default()), off);
        assert!(!off.draws_filter("floor_reflection"));
        assert!(off.draws_filter("ambient_occlusion"));
        assert!(off.draws_filter("depth_fog"), "a kind no switch names");
    }

    #[test]
    fn a_probe_captures_at_its_size_within_the_cap() {
        let capped = RenderFeatures {
            max_probe_resolution: 256,
            ..RenderFeatures::ALL
        };
        assert_eq!(RenderFeatures::ALL.probe_face(512), 512);
        assert_eq!(capped.probe_face(512), 256);
        assert_eq!(capped.probe_face(128), 128);
        assert_eq!(capped.probe_face(200), 128, "between sizes, the one below");
        assert_eq!(capped.probe_face(0), 128, "never below the smallest");
    }

    #[test]
    fn a_switch_an_older_server_leaves_out_reads_as_its_default() {
        let read: RenderFeatures = serde_json::from_str(r#"{"shadows":false}"#).expect("parses");
        assert_eq!(
            read,
            RenderFeatures {
                shadows: false,
                ..RenderFeatures::DEFAULT
            }
        );
        assert!(read.reflection_probes && read.max_probe_resolution == 512);
        assert!(!read.screen_space_reflections && read.screen_space_steps == 16);
        assert_eq!(read.model_resolution, 0, "the engine chooses");
        assert_eq!(read.min_model_resolution, 50, "every size it has");
        assert_eq!(
            (
                read.model_max_mib,
                read.model_max_triangles,
                read.model_max_textures,
                read.model_max_texture_side
            ),
            (512, 2_000_000, 64, 4096),
            "the 3D model limits before 0.207"
        );
        assert!(
            read.model_compress_textures,
            "a model's textures compressed before 0.211"
        );
        assert_eq!(
            read.model_post_antialiasing,
            super::PostAntialiasing::Off,
            "no post-process pass"
        );
        assert_eq!(read.model_temporal_history, 90);
        assert!(read.compact_textures, "compact frame textures before 0.212");
        assert_eq!(RenderFeatures::default(), RenderFeatures::DEFAULT);
    }

    #[test]
    fn a_model_limit_must_be_one_of_its_choices() {
        let ok = RenderFeaturesChange {
            model_max_mib: Some(2048),
            model_max_triangles: Some(20_000_000),
            model_max_textures: Some(512),
            model_max_texture_side: Some(16_384),
            ..RenderFeaturesChange::default()
        };
        assert_eq!(ok.model_limit_refusal(), None);
        assert_eq!(RenderFeaturesChange::default().model_limit_refusal(), None);
        let defaults = super::RenderFeatures::DEFAULT;
        assert!(super::MODEL_MEMORY_MIB.contains(&defaults.model_max_mib));
        assert!(super::MODEL_TRIANGLES.contains(&defaults.model_max_triangles));
        assert!(super::MODEL_TEXTURE_COUNTS.contains(&defaults.model_max_textures));
        assert!(super::MODEL_TEXTURE_SIDES.contains(&defaults.model_max_texture_side));
        let refused = RenderFeaturesChange {
            model_max_triangles: Some(3),
            ..RenderFeaturesChange::default()
        }
        .model_limit_refusal()
        .expect("refused");
        assert_eq!(refused.0, "model_max_triangles");
        assert!(refused.1.contains("not 3"), "{}", refused.1);
    }

    #[test]
    fn a_post_pass_a_newer_server_names_reads_as_unknown() {
        let read: RenderFeatures =
            serde_json::from_str(r#"{"model_post_antialiasing":"fxaa"}"#).expect("parses");
        assert_eq!(read.model_post_antialiasing, super::PostAntialiasing::Fxaa);
        let read: RenderFeatures =
            serde_json::from_str(r#"{"model_post_antialiasing":"later"}"#).expect("parses");
        assert_eq!(
            read.model_post_antialiasing,
            super::PostAntialiasing::Unknown
        );
    }
}
