//! Pilot mode: a person walking a 3D scene in the first person, its camera their eyes.
//!
//! `pilot.set_enabled` turns it on or off for a scene family, whoever sends it, so a
//! hotkey, a binding, a show step, a Stream Deck key or an agent can arm it while an
//! operator drives. `pilot.input` drives it: the held move axes and the look turned
//! since the last input, as a game's controls send them. The engine moves the walker at
//! a fixed step, so speed doesn't depend on how often input comes, and the scene's
//! camera follows it on every mix that draws the family. `scene.pilot` reads it, and
//! `pilot.changed` tells when it is turned on or off or someone starts or stops driving.
//!
//! None of it is stored or undone: it is runtime state, like a camera's live aim, and
//! the camera is the scene's own again when pilot mode is turned off.
//!
//! Distances are in scene pixels, speeds in metres a second over
//! [`PilotInfo::px_per_m`] scene pixels a metre.

use crate::finite::Finite32;
use crate::geometry::Vec3;
use crate::id::{ItemId, SceneId};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The most a look turns in one `pilot.input`, either way on either axis, in degrees.
pub const MAX_PILOT_LOOK_DEG: f32 = 180.0;

/// What `pilot.set_enabled` does to pilot mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PilotSwitch {
    /// Turns it on. Already on, it stays as it is, switching to the `mode` named if one is.
    On,
    /// Turns it off.
    Off,
    /// Turns it on when off and off when on.
    Toggle,
}

/// How the pilot moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PilotMode {
    /// On foot, in the first person (since 0.226): the move axes walk on the level, the
    /// look turns the head, which is held within 89° of level. Since 0.227 a walker has a
    /// body: gravity pulls it to the ground (the scene's ground, or where its feet were
    /// when pilot mode started in a scene with none), `jump` lifts it, it climbs low steps
    /// and stands on gentle slopes, and the scene's 3D models block it as they are drawn:
    /// by their surfaces, so it walks on terrain and inside a hollow model by its walls
    /// (a rigged model in its rest pose, and a model whose surface isn't indexed yet, for
    /// a moment after it first loads, by the box around it). Flat items never block.
    #[default]
    Walk,
    /// Flying free, in the first person (since 0.227): forward goes the way it looks, up
    /// and down go straight up and down, and nothing pulls or blocks it.
    Fly,
    /// Driving an item of the scene, a vehicle (since 0.233): the controls move and turn
    /// the item `pilot.set_enabled`'s `vehicle` names, and the camera is left to the
    /// scene, so a camera anchored to the vehicle rides it (a seat in a cockpit, or a
    /// chase view behind it). Turned off, the item glides back to where it is stored.
    Vehicle,
}

/// How a vehicle handles (since 0.233).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PilotHandling {
    /// Free flight, a spaceship or a drone: forward and back thrust along the nose, the
    /// other axes strafe, the look turns and pitches it about itself and `roll` rolls it.
    /// It keeps going until drag slows it, with no gravity.
    #[default]
    FreeFlight,
    /// On the ground, a car or a cart: forward and back drive it along its heading, right
    /// and left (or the look) steer it, and it stays at its height, level.
    Ground,
}

/// The vehicle a pilot drives, and how (since 0.233).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PilotVehicle {
    /// The item it drives: one of the scene's own items, or one inside a 3D group the scene
    /// places, placed by a geometry (a model, a 3D group or a card). It moves in the space
    /// it is placed in.
    pub item_id: ItemId,
    /// How it handles. Default free flight.
    #[serde(default)]
    pub handling: PilotHandling,
    /// Its top speed, in metres a second, greater than 0. Default 30 for free flight and
    /// 15 on the ground.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_speed_mps: Option<Finite32>,
    /// Where its nose points as it is placed, in degrees clockwise from looking into the
    /// scene (along -z), seen from above, before its own turn: 0 for a model built to face
    /// away from the viewer, 180 for one that faces the viewer. Default 0.
    #[serde(default)]
    pub nose_deg: Finite32,
}

impl PilotVehicle {
    /// The first field that isn't valid, and why.
    pub fn problem(&self) -> Option<(&'static str, String)> {
        if self.max_speed_mps.is_some_and(|v| v.get() <= 0.0) {
            return Some(("vehicle.max_speed_mps", "must be greater than 0".into()));
        }
        if !(-360.0..=360.0).contains(&self.nose_deg.get()) {
            return Some(("vehicle.nose_deg", "must be within -360..=360".into()));
        }
        None
    }
}

/// One `pilot.input`'s controls: what the held keys, sticks or axes want now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PilotControls {
    /// The move axes, each -1 to 1: right (negative left), up (negative down), forward
    /// (negative back), in the pilot's own frame. A key sends 1, a stick what it reads.
    /// Walking ignores up; flying goes straight up and down by it. Held until the next
    /// input. Default all 0.
    #[serde(rename = "move", default)]
    pub moves: [Finite32; 3],
    /// How far to turn since the last input, in degrees, each -180 to 180: yaw (positive
    /// to the right) and pitch (positive up). Turned once, as a mouse's movement is.
    /// Default 0.
    #[serde(default)]
    pub look: [Finite32; 2],
    /// Whether to run: faster on foot. Default `false`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub run: bool,
    /// Whether to jump (since 0.227): a walker on the ground jumps, and keeps jumping each
    /// time it lands while this is held. Default `false`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub jump: bool,
    /// The roll axis, -1 to 1, positive clockwise as the pilot sees it (since 0.233): a
    /// vehicle in free flight rolls by it. Held until the next input. Default 0.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub roll: Finite32,
    /// Whether use is pressed (since 0.235): pressing it while the pilot looks at an item
    /// a `pilot` binding's `use` names, within reach, fires that binding. It fires as it
    /// is pressed, once, so hold it no longer than a key is held. Default `false`.
    #[serde(rename = "use", default, skip_serializing_if = "is_false")]
    pub use_item: bool,
}

fn is_zero(value: &Finite32) -> bool {
    value.get() == 0.0
}

fn is_false(value: &bool) -> bool {
    !*value
}

impl PilotControls {
    /// The first field that isn't valid, and why: an axis outside -1 to 1, or a look
    /// outside -180 to 180.
    pub fn problem(&self) -> Option<(&'static str, String)> {
        if self.moves.iter().any(|v| !(-1.0..=1.0).contains(&v.get())) {
            return Some(("move", "each axis must be within -1..=1".into()));
        }
        if !(-1.0..=1.0).contains(&self.roll.get()) {
            return Some(("roll", "must be within -1..=1".into()));
        }
        if self
            .look
            .iter()
            .any(|v| !(-MAX_PILOT_LOOK_DEG..=MAX_PILOT_LOOK_DEG).contains(&v.get()))
        {
            return Some((
                "look",
                format!("each angle must be within -{MAX_PILOT_LOOK_DEG}..={MAX_PILOT_LOOK_DEG}"),
            ));
        }
        None
    }
}

/// The result of `scene.pilot`: a scene family's pilot now.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PilotInfo {
    /// Whether pilot mode is on.
    pub enabled: bool,
    /// How it moves. Omitted while it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PilotMode>,
    /// Whether a session drives it: one has sent `pilot.input` since it was turned on,
    /// and is still connected.
    pub driven: bool,
    /// Whether a walker stands on something (since 0.227). `false` while it is off and
    /// for a flyer.
    #[serde(default)]
    pub grounded: bool,
    /// The item a vehicle pilot drives (since 0.233). Omitted on foot, flying and off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vehicle: Option<ItemId>,
    /// The item the pilot would use now (since 0.235): one a `pilot` binding's `use`
    /// names that the middle of its view meets within reach, for a crosshair or a prompt.
    /// Omitted when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub can_use: Option<ItemId>,
    /// Where the pilot's eye is, in scene pixels; a vehicle's centre, in the space it is
    /// placed in. Omitted while it is off.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<Vec3>,
    /// Which way it faces, in degrees clockwise from looking into the scene (along -z),
    /// seen from above; a vehicle's nose. 0 while it is off.
    pub yaw_deg: Finite32,
    /// How far it looks up (negative down), in degrees from level. 0 while it is off.
    pub pitch_deg: Finite32,
    /// How fast it moves, in metres a second.
    pub speed_mps: Finite32,
    /// Scene pixels to a metre in this scene: a third of the canvas's height.
    pub px_per_m: Finite32,
}

/// The first field of a `pilot.set_enabled` or `pilot.input` that isn't valid, and why,
/// or `None` for any other action. The engine and the mock check these before they look
/// the scene up.
pub fn pilot_check(action: &crate::Action) -> Option<(&'static str, String)> {
    match action {
        crate::Action::PilotInput { controls, .. } => controls.problem(),
        crate::Action::PilotSetEnabled { mode, vehicle, .. } => match (mode, vehicle) {
            (Some(PilotMode::Vehicle), None) => {
                Some(("vehicle", "is needed to drive a vehicle".into()))
            }
            (Some(PilotMode::Walk | PilotMode::Fly), Some(_)) => {
                Some(("vehicle", "is only for the vehicle mode".into()))
            }
            (_, Some(vehicle)) => vehicle.problem(),
            _ => None,
        },
        _ => None,
    }
}

/// Whether `action` is a pilot action, `pilot.set_enabled` or `pilot.input`.
pub fn is_pilot_action(action: &crate::Action) -> bool {
    matches!(
        action,
        crate::Action::PilotSetEnabled { .. } | crate::Action::PilotInput { .. }
    )
}

/// The scene a pilot action names, if it names one: `pilot.set_enabled` may leave it
/// out for the program scene.
pub fn pilot_scene(action: &crate::Action) -> Option<&SceneId> {
    match action {
        crate::Action::PilotSetEnabled { scene_id, .. } => scene_id.as_ref(),
        crate::Action::PilotInput { scene_id, .. } => Some(scene_id),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(v: f32) -> Finite32 {
        Finite32::new(v).expect("finite")
    }

    #[test]
    fn controls_out_of_range_are_refused() {
        let ok = PilotControls {
            moves: [f(1.0), f(0.0), f(-1.0)],
            look: [f(180.0), f(-180.0)],
            run: true,
            jump: false,
            roll: f(-1.0),
            use_item: true,
        };
        assert_eq!(ok.problem(), None);
        let rolled = PilotControls { roll: f(2.0), ..ok };
        assert_eq!(rolled.problem().map(|p| p.0), Some("roll"));
        let far = PilotControls {
            moves: [f(1.5), f(0.0), f(0.0)],
            ..ok
        };
        assert_eq!(far.problem().map(|p| p.0), Some("move"));
        let spun = PilotControls {
            look: [f(0.0), f(181.0)],
            ..ok
        };
        assert_eq!(spun.problem().map(|p| p.0), Some("look"));
    }

    #[test]
    fn controls_read_with_defaults() {
        let read: PilotControls = serde_json::from_str(r#"{"move":[0,0,1]}"#).expect("parses");
        assert_eq!(read.moves[2].get(), 1.0);
        assert_eq!(read.look, [Finite32::ZERO; 2]);
        assert!(!read.run);
    }

    #[test]
    fn a_vehicle_goes_with_the_vehicle_mode_only() {
        let vehicle = PilotVehicle {
            item_id: ItemId::new("ship"),
            handling: PilotHandling::FreeFlight,
            max_speed_mps: None,
            nose_deg: Finite32::ZERO,
        };
        let set = |mode: Option<PilotMode>, vehicle: Option<PilotVehicle>| {
            pilot_check(&crate::Action::PilotSetEnabled {
                scene_id: None,
                enabled: PilotSwitch::On,
                mode,
                vehicle,
            })
            .map(|p| p.0)
        };
        assert_eq!(set(None, Some(vehicle.clone())), None);
        assert_eq!(set(Some(PilotMode::Vehicle), Some(vehicle.clone())), None);
        assert_eq!(set(Some(PilotMode::Vehicle), None), Some("vehicle"));
        assert_eq!(
            set(Some(PilotMode::Fly), Some(vehicle.clone())),
            Some("vehicle")
        );
        let stopped = PilotVehicle {
            max_speed_mps: Some(f(0.0)),
            ..vehicle
        };
        assert_eq!(set(None, Some(stopped)), Some("vehicle.max_speed_mps"));
    }
}
