//! The walker: how one fixed step of held controls moves a person on foot.
//!
//! A pure function of the body, the controls and the step's length, so a test scripts
//! inputs and reads where the body ends up. Scene space is x right, y down, z toward the
//! viewer, so a person looking into the scene looks along -z and up is -y.

use super::Pose;

/// How fast a person walks and runs, in metres a second.
pub(crate) const WALK_MPS: f64 = 1.4;
pub(crate) const RUN_MPS: f64 = 4.0;
/// How quickly the body's speed meets what the controls want: the share of the gap
/// closed in a second is `1 - e^-RATE`, so a walk is at full speed in about a fifth of
/// a second and stops as quickly.
const SPEED_RATE: f64 = 14.0;
/// How far the head turns up or down, in degrees from level: never quite straight up or
/// down, where the way it faces would be lost.
pub(crate) const MAX_PITCH_DEG: f64 = 89.0;
/// Below this speed, in scene pixels a second, a body with no controls held stops dead,
/// so it comes to rest instead of creeping for ever.
const REST_PX_S: f64 = 0.5;

/// A person's body: where its eye is and how fast it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Body {
    pub(crate) pose: Pose,
    /// Its velocity in scene pixels a second.
    pub(crate) velocity: [f64; 3],
}

/// What the controls hold for one step, already in the walker's units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Held {
    /// Right and forward, each -1 to 1.
    pub(crate) right: f64,
    pub(crate) forward: f64,
    pub(crate) run: bool,
}

/// The way a body facing `yaw_deg` faces, on the level: (x, z).
pub(crate) fn forward(yaw_deg: f64) -> [f64; 2] {
    let yaw = yaw_deg.to_radians();
    [yaw.sin(), -yaw.cos()]
}

/// `body` turned by `look` (yaw right, pitch up, in degrees), its pitch held within
/// [`MAX_PITCH_DEG`] of level.
pub(crate) fn turn(body: Body, [yaw, pitch]: [f64; 2]) -> Body {
    Body {
        pose: Pose {
            yaw_deg: body.pose.yaw_deg + yaw,
            pitch_deg: (body.pose.pitch_deg + pitch).clamp(-MAX_PITCH_DEG, MAX_PITCH_DEG),
            ..body.pose
        },
        ..body
    }
}

/// `body` after `dt` seconds of `held`, at `px_per_m` scene pixels a metre. It walks on
/// the level, the way it faces: looking down doesn't slow it.
pub(crate) fn step(body: Body, held: Held, px_per_m: f64, dt: f64) -> Body {
    let [fx, fz] = forward(body.pose.yaw_deg);
    // Right is forward turned a quarter clockwise, seen from above.
    let (rx, rz) = (-fz, fx);
    let (mut right, mut ahead) = (held.right.clamp(-1.0, 1.0), held.forward.clamp(-1.0, 1.0));
    // Diagonals are no faster than straight on.
    let length = (right * right + ahead * ahead).sqrt();
    if length > 1.0 {
        right /= length;
        ahead /= length;
    }
    let speed = if held.run { RUN_MPS } else { WALK_MPS } * px_per_m;
    let wish = [
        (rx * right + fx * ahead) * speed,
        0.0,
        (rz * right + fz * ahead) * speed,
    ];
    let k = 1.0 - (-SPEED_RATE * dt).exp();
    let mut velocity = [
        body.velocity[0] + (wish[0] - body.velocity[0]) * k,
        0.0,
        body.velocity[2] + (wish[2] - body.velocity[2]) * k,
    ];
    if right == 0.0 && ahead == 0.0 && velocity[0].hypot(velocity[2]) < REST_PX_S {
        velocity = [0.0; 3];
    }
    let eye = body.pose.eye;
    Body {
        pose: Pose {
            eye: [eye[0] + velocity[0] * dt, eye[1], eye[2] + velocity[2] * dt],
            ..body.pose
        },
        velocity,
    }
}
