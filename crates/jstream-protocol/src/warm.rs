//! The warm scenes as `studio.get` and `studio.warm_changed` report them (ADR-0288).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::SceneId;

/// Why the studio keeps a scene warm (ADR-0117 §7, ADR-0149, ADR-0288), in the order the
/// warm scenes rank.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WarmBy {
    /// It is the Preview scene.
    Preview,
    /// It is the scene a running show goes to next.
    Upcoming,
    /// `scene.warm` warmed it.
    Request,
    /// Its `keep_warm` option is on.
    KeepWarm,
    /// A hotkey's or a trigger's `scene.switch` names it.
    Binding,
    /// It was on program recently.
    Recent,
}

/// A scene the studio keeps warm beside the program (ADR-0288), in the order they rank.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WarmScene {
    /// The scene.
    pub scene_id: SceneId,
    /// Why it is warm.
    pub by: WarmBy,
    /// Whether a switch to it now waits for nothing: every source it draws has started
    /// (a model has loaded, a page has been built), and it has been drawn ahead on the
    /// snapshot thread with what it draws now, so its shaders are made. It turns false
    /// again while a change to the scene, or to what it draws, is drawn ahead.
    pub ready: bool,
    /// Whether the GPU-byte limit (`studio.set_warm`'s `gpu_mib`, ADR-0150) leaves it
    /// cold: its sources rest as any cold scene's do, and it is never ready. Omitted for
    /// `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub cold: bool,
}
