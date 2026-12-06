//! The walker: how one fixed step of held controls moves a person on foot, or a
//! flyer through the scene.
//!
//! Pure functions of the body, the controls, what it collides with and the step's
//! length, so a test scripts inputs and reads where the body ends up. Scene space is x right, y down, z toward the
//! viewer, so a person looking into the scene looks along -z and up is -y.

use super::Pose;
use super::world::{World, add, dot, scale};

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

/// A person's size and strength, in metres and metres a second.
pub(crate) const RADIUS_M: f64 = 0.3;
const HEIGHT_M: f64 = 1.8;
pub(crate) const EYE_M: f64 = 1.7;
const STEP_M: f64 = 0.35;
const GRAVITY_MPS2: f64 = 9.81;
const JUMP_M: f64 = 1.0;
/// The steepest slope a person stands on, in degrees; steeper is a wall.
const MAX_SLOPE_DEG: f64 = 46.0;
/// The share of a step's speed change a body in the air makes: it steers a little.
const AIR_CONTROL: f64 = 0.15;
/// How far from the middle of the feet the ground is felt, in body radii.
const FOOT_SPREAD: f64 = 0.7;
/// How many times a step pushes the body out of what it overlaps.
const PASSES: usize = 4;
/// How fast a flyer goes, in metres a second, and running.
const FLY_MPS: f64 = 3.0;
const FLY_RUN_MPS: f64 = 9.0;

/// A person's body: where its eye is and how fast it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Body {
    pub(crate) pose: Pose,
    /// Its velocity in scene pixels a second.
    pub(crate) velocity: [f64; 3],
    /// Whether it stands on something.
    pub(crate) grounded: bool,
}

/// A person's size and strength in scene pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Shape {
    radius: f64,
    height: f64,
    /// From the feet up to the eye.
    pub(crate) eye: f64,
    step: f64,
    gravity: f64,
    jump_speed: f64,
    /// The least upward part of a surface's normal that stands a body.
    stand: f64,
}

impl Shape {
    /// A person at `px_per_m` scene pixels a metre.
    pub(crate) fn person(px_per_m: f64) -> Self {
        let gravity = GRAVITY_MPS2 * px_per_m;
        Self {
            radius: RADIUS_M * px_per_m,
            height: HEIGHT_M * px_per_m,
            eye: EYE_M * px_per_m,
            step: STEP_M * px_per_m,
            gravity,
            jump_speed: (2.0 * gravity * JUMP_M * px_per_m).sqrt(),
            stand: MAX_SLOPE_DEG.to_radians().cos(),
        }
    }

    /// How far below the eye each of the body's side spheres is centred: the lowest,
    /// whose bottom is a step above the feet, the middle and the head.
    fn spheres(&self) -> [f64; 3] {
        let low = self.eye - self.step - self.radius;
        let head = self.eye - (self.height - self.radius);
        [low, (low + head) / 2.0, head]
    }
}

/// What the controls hold for one step, already in the walker's units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Held {
    /// Right and forward, each -1 to 1.
    pub(crate) right: f64,
    pub(crate) forward: f64,
    /// Up, for a flyer, -1 to 1.
    pub(crate) up: f64,
    pub(crate) run: bool,
    pub(crate) jump: bool,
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

/// The level velocity `held` wants of a body facing `yaw_deg`, at `speed` scene pixels a
/// second, and whether it wants to move at all.
fn wish(yaw_deg: f64, held: Held, speed: f64) -> ([f64; 3], bool) {
    let [fx, fz] = forward(yaw_deg);
    // Right is forward turned a quarter clockwise, seen from above.
    let (rx, rz) = (-fz, fx);
    let (mut right, mut ahead) = (held.right.clamp(-1.0, 1.0), held.forward.clamp(-1.0, 1.0));
    // Diagonals are no faster than straight on.
    let length = (right * right + ahead * ahead).sqrt();
    if length > 1.0 {
        right /= length;
        ahead /= length;
    }
    (
        [
            (rx * right + fx * ahead) * speed,
            0.0,
            (rz * right + fz * ahead) * speed,
        ],
        right != 0.0 || ahead != 0.0,
    )
}

/// Pushes the body whose eye is at `eye` out of every solid in `world` its sides
/// overlap, taking from `velocity` what moved into what it was pushed off. Returns
/// whether anything pushed it.
fn push_out(eye: &mut [f64; 3], velocity: &mut [f64; 3], world: &World, shape: &Shape) -> bool {
    let mut any = false;
    for _ in 0..PASSES {
        let mut pushed = false;
        for below in shape.spheres() {
            for solid in &world.solids {
                let centre = [eye[0], eye[1] + below, eye[2]];
                if !solid.near(centre, shape.radius) {
                    continue;
                }
                if let Some((n, depth)) = solid.push(centre, shape.radius) {
                    *eye = add(*eye, scale(n, depth));
                    let into = dot(*velocity, n);
                    if into < 0.0 {
                        *velocity = add(*velocity, scale(n, -into));
                    }
                    pushed = true;
                }
            }
            for triangle in &world.triangles {
                let centre = [eye[0], eye[1] + below, eye[2]];
                if let Some((n, depth)) =
                    super::world::triangle_push(triangle, centre, shape.radius)
                {
                    *eye = add(*eye, scale(n, depth));
                    let into = dot(*velocity, n);
                    if into < 0.0 {
                        *velocity = add(*velocity, scale(n, -into));
                    }
                    pushed = true;
                }
            }
        }
        if !pushed {
            break;
        }
        any = true;
    }
    any
}

/// The highest surface a body standing at `(x, z)` finds under its feet between the
/// heights `from` and `to` (`y` grows downward, so `from` is the higher): the top of
/// a solid no steeper than it stands on, felt at the middle of its feet and around
/// them, or `floor`.
fn ground_under(
    (x, z): (f64, f64),
    (from, to): (f64, f64),
    (world, floor): (&World, f64),
    shape: &Shape,
) -> Option<f64> {
    let mut best: Option<f64> = (from..=to).contains(&floor).then_some(floor);
    let r = shape.radius * FOOT_SPREAD;
    for (dx, dz) in [(0.0, 0.0), (r, 0.0), (-r, 0.0), (0.0, r), (0.0, -r)] {
        let origin = [x + dx, from, z + dz];
        let hits = world
            .solids
            .iter()
            .filter_map(|solid| solid.down_hit(origin, to - from))
            .chain(
                world
                    .triangles
                    .iter()
                    .filter_map(|t| super::world::triangle_down_hit(t, origin, to - from)),
            );
        for (t, normal) in hits {
            if -normal[1] >= shape.stand {
                let y = from + t;
                best = Some(best.map_or(y, |b| b.min(y)));
            }
        }
    }
    best
}

/// `body` on foot after `dt` seconds of `held`, at `px_per_m` scene pixels a metre, in
/// `world` over `floor` (the height its feet stand at where the scene has no ground).
/// It walks the way it faces, on the level: looking down doesn't slow it. Gravity pulls
/// it down, a jump lifts it off the ground, it climbs a step up to [`STEP_M`] and stays
/// on the ground going down one, and it slides along what blocks it.
///
/// Its sides are a column of spheres from a step above its feet to its head, pushed out
/// of what they overlap, so what is lower than a step never blocks it; its feet feel for
/// the ground under them, so it stands on the top of whatever it is over.
pub(crate) fn step(
    body: Body,
    held: Held,
    (world, floor): (&World, f64),
    px_per_m: f64,
    dt: f64,
) -> Body {
    let shape = Shape::person(px_per_m);
    // The scene's ground is the floor where it has one.
    let floor = world.ground.unwrap_or(floor);
    let speed = if held.run { RUN_MPS } else { WALK_MPS } * px_per_m;
    let (wish, wants) = wish(body.pose.yaw_deg, held, speed);
    let mut k = 1.0 - (-SPEED_RATE * dt).exp();
    if !body.grounded {
        k *= AIR_CONTROL;
    }
    let mut v = [
        body.velocity[0] + (wish[0] - body.velocity[0]) * k,
        body.velocity[1] + shape.gravity * dt,
        body.velocity[2] + (wish[2] - body.velocity[2]) * k,
    ];
    if !wants && body.grounded && v[0].hypot(v[2]) < REST_PX_S {
        v[0] = 0.0;
        v[2] = 0.0;
    }
    let jumped = body.grounded && held.jump;
    if jumped {
        v[1] = -shape.jump_speed;
    } else if body.grounded {
        v[1] = 0.0;
    }
    let start = body.pose.eye;
    let feet = start[1] + shape.eye;

    // Across first, sliding along what its sides meet.
    let mut eye = [start[0] + v[0] * dt, start[1], start[2] + v[2] * dt];
    push_out(&mut eye, &mut v, world, &shape);

    // Then up or down. A body on the ground keeps to it a step up or down; one in the
    // air lands on what is under it.
    let mut to = feet + v[1] * dt;
    let mut grounded = false;
    if v[1] >= 0.0 {
        let reach = if body.grounded {
            to.max(feet + shape.step)
        } else {
            to
        };
        let from = if body.grounded {
            feet - shape.step
        } else {
            feet.min(to)
        };
        if let Some(ground) = ground_under((eye[0], eye[2]), (from, reach), (world, floor), &shape)
            && (body.grounded || ground <= to)
        {
            to = ground;
            v[1] = 0.0;
            grounded = true;
        }
    }
    // Never below the floor, whatever else.
    if to >= floor {
        to = floor;
        v[1] = v[1].min(0.0);
        grounded = true;
    }
    eye[1] = to - shape.eye;
    // A head that meets something going up stops rising.
    let before = eye;
    if push_out(&mut eye, &mut v, world, &shape) && eye[1] > before[1] {
        v[1] = v[1].max(0.0);
    }

    // Standing still, it stays exactly where it is, so rounding never creeps it.
    if (0..3).all(|i| (eye[i] - start[i]).abs() < 1e-6) {
        eye = start;
    }
    Body {
        pose: Pose { eye, ..body.pose },
        velocity: v,
        grounded,
    }
}

/// `body` flying after `dt` seconds of `held`: forward goes the way it looks, up and
/// down go straight up and down, nothing pulls it and nothing stops it.
pub(crate) fn fly(body: Body, held: Held, px_per_m: f64, dt: f64) -> Body {
    let speed = if held.run { FLY_RUN_MPS } else { FLY_MPS } * px_per_m;
    let (level, _) = wish(
        body.pose.yaw_deg,
        Held {
            forward: 0.0,
            ..held
        },
        speed,
    );
    let look = body.pose.direction();
    let ahead = held.forward.clamp(-1.0, 1.0) * speed;
    let up = held.up.clamp(-1.0, 1.0) * speed;
    let wish = [
        level[0] + look[0] * ahead,
        look[1] * ahead - up,
        level[2] + look[2] * ahead,
    ];
    let k = 1.0 - (-SPEED_RATE * dt).exp();
    let mut velocity = [0, 1, 2].map(|i| body.velocity[i] + (wish[i] - body.velocity[i]) * k);
    if wish == [0.0; 3] && super::world::length(velocity) < REST_PX_S {
        velocity = [0.0; 3];
    }
    Body {
        pose: Pose {
            eye: add(body.pose.eye, scale(velocity, dt)),
            ..body.pose
        },
        velocity,
        grounded: false,
    }
}
