//! A 3D model's object poses (ADR-0268): the `model` source's `object_poses` setting,
//! read and written as the Inspector and the canvas's gizmo edit one object of it.
//!
//! The setting maps an object's name, as `source.sizes` lists the model's objects, to
//! `{"offset": [x, y, z], "rotation": [x, y, z]}`: an offset in the model's pixels (the
//! size and depth `source.sizes` reports) and degrees about the object's centre, x its
//! tilt, y its turn and z its roll. Everything here is pure and tested natively.
//!
//! Docs: crates/jstream-ui/README.md#design, docs/adr/0268-a-models-objects-move-and-turn-on-their-own.md

use jstream_control::protocol::{Edit, Settings, SourceId};
use serde_json::{Map, Value, json};

/// The id of the `model` kind's setting.
pub const SETTING: &str = "object_poses";

/// One object's pose: where it is moved to and how far it is turned.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    /// Its offset along the model's x, y and z, in the model's pixels.
    pub offset: [f32; 3],
    /// Its tilt (x), turn (y) and roll (z), in degrees.
    pub rotation: [f32; 3],
}

impl Pose {
    /// Whether it leaves the object where the file puts it.
    pub fn is_rest(&self) -> bool {
        self.offset == [0.0; 3] && self.rotation == [0.0; 3]
    }

    fn to_value(self) -> Value {
        let mut pose = Map::new();
        if self.offset != [0.0; 3] {
            pose.insert("offset".into(), json!(self.offset));
        }
        if self.rotation != [0.0; 3] {
            pose.insert("rotation".into(), json!(self.rotation));
        }
        Value::Object(pose)
    }
}

impl Pose {
    /// Where the object's point `p` is drawn at this pose, `centre` the centre of the
    /// object's box, all in the model's pixels: turned about the centre by its roll (z),
    /// then turn (y), then tilt (x), then moved by its offset, as the engine draws it.
    pub fn place(&self, p: [f64; 3], centre: [f64; 3]) -> [f64; 3] {
        let [x, y, z] = self.rotation.map(|d| f64::from(d).to_radians());
        let r = [0, 1, 2].map(|i| p[i] - centre[i]);
        let (sz, cz) = z.sin_cos();
        let r = [r[0] * cz - r[1] * sz, r[0] * sz + r[1] * cz, r[2]];
        let (sy, cy) = y.sin_cos();
        let r = [r[0] * cy + r[2] * sy, r[1], -r[0] * sy + r[2] * cy];
        let (sx, cx) = x.sin_cos();
        let r = [r[0], r[1] * cx - r[2] * sx, r[1] * sx + r[2] * cx];
        [0, 1, 2].map(|i| centre[i] + r[i] + f64::from(self.offset[i]))
    }
}

/// One field of a [`Pose`], as the Inspector shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// The offset along an axis (0 x, 1 y, 2 z).
    Offset(usize),
    /// The angle about an axis (0 x, 1 y, 2 z).
    Rotation(usize),
}

impl Pose {
    /// The value of `field`.
    pub fn get(&self, field: Field) -> f32 {
        match field {
            Field::Offset(axis) => self.offset[axis],
            Field::Rotation(axis) => self.rotation[axis],
        }
    }

    /// This pose with `field` set to `value`, kept within the protocol's bounds.
    #[must_use]
    pub fn with(mut self, field: Field, value: f32) -> Pose {
        match field {
            Field::Offset(axis) => {
                let limit = jstream_control::protocol::MAX_OBJECT_OFFSET as f32;
                self.offset[axis] = value.clamp(-limit, limit);
            }
            Field::Rotation(axis) => self.rotation[axis] = wrap(value),
        }
        self
    }
}

/// `deg` within ±180°, as an item's angles are kept.
pub fn wrap(deg: f32) -> f32 {
    let d = deg.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

fn triple(pose: &Value, field: &str) -> [f32; 3] {
    let parts = pose.get(field).and_then(Value::as_array);
    [0, 1, 2].map(|i| {
        parts
            .and_then(|p| p.get(i))
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
            .map_or(0.0, |v| v as f32)
    })
}

/// The pose `settings` give the object `name`: at rest when they name none.
pub fn pose_of(settings: &Settings, name: &str) -> Pose {
    settings
        .get(SETTING)
        .and_then(|poses| poses.get(name))
        .map_or_else(Pose::default, |pose| Pose {
            offset: triple(pose, "offset"),
            rotation: triple(pose, "rotation"),
        })
}

/// The whole setting with `name` at `pose`, every other object's pose kept; an object
/// at rest is left out.
pub fn with_pose(settings: &Settings, name: &str, pose: Pose) -> Value {
    let mut poses = match settings.get(SETTING) {
        Some(Value::Object(poses)) => poses.clone(),
        _ => Map::new(),
    };
    if pose.is_rest() {
        poses.remove(name);
    } else {
        poses.insert(name.to_owned(), pose.to_value());
    }
    Value::Object(poses)
}

/// The edit that sets the object `name` of `source_id`, whose settings are `settings`,
/// to `pose`.
pub fn edit(source_id: SourceId, settings: &Settings, name: &str, pose: Pose) -> Edit {
    let mut patch = Settings::default();
    patch.insert(SETTING.to_owned(), with_pose(settings, name, pose));
    Edit::SourceSetSettings { source_id, patch }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(poses: Value) -> Settings {
        let mut settings = Settings::default();
        settings.insert(SETTING.to_owned(), poses);
        settings
    }

    #[test]
    fn a_pose_is_read_by_name_and_missing_fields_are_zero() {
        let s = settings(json!({"Door": {"offset": [1, 2, 3]}, "Lid": {"rotation": [0, 90, 0]}}));
        assert_eq!(
            pose_of(&s, "Door"),
            Pose {
                offset: [1.0, 2.0, 3.0],
                rotation: [0.0; 3]
            }
        );
        assert_eq!(pose_of(&s, "Lid").rotation, [0.0, 90.0, 0.0]);
        assert!(pose_of(&s, "Wheel").is_rest());
        assert!(pose_of(&Settings::default(), "Door").is_rest());
    }

    #[test]
    fn writing_a_pose_keeps_the_others_and_drops_one_at_rest() {
        let s = settings(json!({"Door": {"offset": [1, 2, 3]}, "Lid": {"rotation": [0, 90, 0]}}));
        let moved = Pose::default().with(Field::Rotation(2), 200.0);
        assert_eq!(moved.rotation, [0.0, 0.0, -160.0]);
        assert_eq!(
            with_pose(&s, "Door", moved),
            json!({"Door": {"rotation": [0.0, 0.0, -160.0]}, "Lid": {"rotation": [0, 90, 0]}})
        );
        assert_eq!(
            with_pose(&s, "Lid", Pose::default()),
            json!({"Door": {"offset": [1, 2, 3]}})
        );
        let Edit::SourceSetSettings { patch, .. } =
            edit(SourceId::new("m"), &s, "Lid", Pose::default())
        else {
            panic!("a settings edit");
        };
        assert_eq!(
            patch.get(SETTING),
            Some(&json!({"Door": {"offset": [1, 2, 3]}}))
        );
    }
}
