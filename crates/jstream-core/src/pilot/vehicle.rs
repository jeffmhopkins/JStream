//! The vehicle: how one fixed step of held controls moves and turns an item of the scene.
//!
//! A vehicle is an item placed by a geometry. Its pose is the geometry's centre and depth,
//! and its orientation is the geometry's rotation, tilt and turn held as a quaternion, so
//! it turns about its own axes and never locks at straight up or down. The geometry turns
//! a point about z by `rotation_deg`, then about y by `turn_deg`, then about x by
//! `tilt_deg`, in the scene's y-down space; [`Pose::geometry`] decomposes the quaternion
//! back into those three.
//!
//! Pure functions of the body, the controls and the step's length, so a test scripts
//! inputs and reads where the vehicle ends up.

use jstream_protocol::{Finite32, ItemGeometry, PilotHandling, PilotVehicle};

use super::walk::Held;

/// Default top speeds, in metres a second.
const FREE_FLIGHT_MPS: f64 = 30.0;
const GROUND_MPS: f64 = 15.0;
/// How quickly a vehicle's speed meets what its controls ask: the share of the gap closed
/// in a second is `1 - e^-RATE`, about a second to full speed.
const SPEED_RATE: f64 = 2.0;
/// How fast a ground vehicle steers at full lock, and a free flyer rolls, in degrees a
/// second.
const STEER_DPS: f64 = 90.0;
const ROLL_DPS: f64 = 90.0;
/// Below this speed, in scene pixels a second, a vehicle with nothing held stops dead.
const REST_PX_S: f64 = 0.5;

/// A rotation, as a unit quaternion `[w, x, y, z]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Quat(pub(crate) [f64; 4]);

impl Quat {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 0.0]);

    /// The rotation by `deg` degrees about the unit `axis`, right-handed.
    fn about(axis: [f64; 3], deg: f64) -> Self {
        let (s, c) = (deg.to_radians() * 0.5).sin_cos();
        Self([c, axis[0] * s, axis[1] * s, axis[2] * s])
    }

    /// `self` after `then`: `then` turns what `self` has turned.
    fn then(self, then: Quat) -> Quat {
        let [aw, ax, ay, az] = then.0;
        let [bw, bx, by, bz] = self.0;
        Quat([
            aw * bw - ax * bx - ay * by - az * bz,
            aw * bx + ax * bw + ay * bz - az * by,
            aw * by - ax * bz + ay * bw + az * bx,
            aw * bz + ax * by - ay * bx + az * bw,
        ])
        .unit()
    }

    fn unit(self) -> Quat {
        let n = self.0.iter().map(|v| v * v).sum::<f64>().sqrt();
        if n < 1e-12 {
            Self::IDENTITY
        } else {
            Quat(self.0.map(|v| v / n))
        }
    }

    /// `v` turned by it.
    pub(crate) fn rotate(self, v: [f64; 3]) -> [f64; 3] {
        let m = self.matrix();
        [
            m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
            m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
            m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
        ]
    }

    fn matrix(self) -> [[f64; 3]; 3] {
        let [w, x, y, z] = self.0;
        [
            [
                1.0 - 2.0 * (y * y + z * z),
                2.0 * (x * y - w * z),
                2.0 * (x * z + w * y),
            ],
            [
                2.0 * (x * y + w * z),
                1.0 - 2.0 * (x * x + z * z),
                2.0 * (y * z - w * x),
            ],
            [
                2.0 * (x * z - w * y),
                2.0 * (y * z + w * x),
                1.0 - 2.0 * (x * x + y * y),
            ],
        ]
    }

    /// The rotation `k` of the way from `self` to `to`, the short way round.
    pub(crate) fn slerp(self, to: Quat, k: f64) -> Quat {
        let mut b = to.0;
        let mut dot: f64 = self.0.iter().zip(b).map(|(a, b)| a * b).sum();
        if dot < 0.0 {
            b = b.map(|v| -v);
            dot = -dot;
        }
        if dot > 0.9995 {
            let mixed = [0, 1, 2, 3].map(|i| self.0[i] + (b[i] - self.0[i]) * k);
            return Quat(mixed).unit();
        }
        let theta = dot.clamp(-1.0, 1.0).acos();
        let (wa, wb) = (
            ((1.0 - k) * theta).sin() / theta.sin(),
            (k * theta).sin() / theta.sin(),
        );
        Quat([0, 1, 2, 3].map(|i| self.0[i] * wa + b[i] * wb)).unit()
    }
}

/// Where a vehicle is and how it is turned: its geometry's centre and depth, in the
/// pixels of the space it is placed in, and its rotation.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    pub(crate) at: [f64; 3],
    pub(crate) turn: Quat,
}

impl Pose {
    /// The pose `geometry` places an item at.
    pub(crate) fn of(geometry: &ItemGeometry) -> Self {
        let get = |v: Finite32| f64::from(v.get());
        // A point is turned about z, then y, then x: the x turn is applied last.
        let turn = Quat::about([0.0, 0.0, 1.0], get(geometry.rotation_deg))
            .then(Quat::about([0.0, 1.0, 0.0], get(geometry.turn_deg)))
            .then(Quat::about([1.0, 0.0, 0.0], get(geometry.tilt_deg)));
        Self {
            at: [
                get(geometry.center.x),
                get(geometry.center.y),
                get(geometry.depth_px),
            ],
            turn,
        }
    }

    /// `geometry` moved to this pose: its centre, depth, rotation, tilt and turn
    /// replaced, everything else kept.
    pub(crate) fn geometry(&self, geometry: ItemGeometry) -> ItemGeometry {
        // M = Rx(tilt) Ry(turn) Rz(rotation).
        let m = self.turn.matrix();
        let turn = m[0][2].clamp(-1.0, 1.0).asin();
        let (tilt, rotation) = if m[0][2].abs() < 0.999_999 {
            ((-m[1][2]).atan2(m[2][2]), (-m[0][1]).atan2(m[0][0]))
        } else {
            // Turned a quarter: tilt and rotation turn about the same axis.
            (m[2][1].atan2(m[1][1]), 0.0)
        };
        let finite = |v: f64, or: Finite32| Finite32::new(v as f32).unwrap_or(or);
        let mut moved = geometry;
        moved.center.x = finite(self.at[0], geometry.center.x);
        moved.center.y = finite(self.at[1], geometry.center.y);
        moved.depth_px = finite(self.at[2], geometry.depth_px);
        moved.tilt_deg = finite(tilt.to_degrees(), geometry.tilt_deg);
        moved.turn_deg = finite(turn.to_degrees(), geometry.turn_deg);
        moved.rotation_deg = finite(rotation.to_degrees(), geometry.rotation_deg);
        moved
    }

    pub(crate) fn lerp(&self, to: &Pose, k: f64) -> Pose {
        Pose {
            at: [0, 1, 2].map(|i| self.at[i] + (to.at[i] - self.at[i]) * k),
            turn: self.turn.slerp(to.turn, k),
        }
    }
}

/// How a vehicle handles, resolved from its `PilotVehicle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Handling {
    pub(crate) kind: PilotHandling,
    /// Top speed, in scene pixels a second.
    max_px_s: f64,
    /// Its nose and up in its own unturned frame.
    nose: [f64; 3],
}

impl Handling {
    pub(crate) fn of(vehicle: &PilotVehicle, px_per_m: f64) -> Self {
        let mps = vehicle.max_speed_mps.map_or(
            match vehicle.handling {
                PilotHandling::FreeFlight => FREE_FLIGHT_MPS,
                PilotHandling::Ground => GROUND_MPS,
            },
            |v| f64::from(v.get()),
        );
        let nose = f64::from(vehicle.nose_deg.get()).to_radians();
        Self {
            kind: vehicle.handling,
            max_px_s: mps * px_per_m,
            nose: [nose.sin(), 0.0, -nose.cos()],
        }
    }
}

/// A vehicle as it moves.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Body {
    pub(crate) pose: Pose,
    /// In scene pixels a second.
    pub(crate) velocity: [f64; 3],
}

/// The vehicle's own axes as they point now: forward (its nose), right and up.
pub(crate) fn axes(body: &Body, handling: &Handling) -> ([f64; 3], [f64; 3], [f64; 3]) {
    let n = handling.nose;
    let up_local = [0.0, -1.0, 0.0];
    // Right is up × forward: for a nose along -z, +x.
    let right_local = [
        up_local[1] * n[2] - up_local[2] * n[1],
        up_local[2] * n[0] - up_local[0] * n[2],
        up_local[0] * n[1] - up_local[1] * n[0],
    ];
    let t = body.pose.turn;
    (t.rotate(n), t.rotate(right_local), t.rotate(up_local))
}

/// One step of `dt` seconds: the look `[yaw, pitch]` in degrees turns it once, then the
/// held controls (and `roll`, -1 to 1) move it.
pub(crate) fn step(
    body: Body,
    held: Held,
    (look, roll): ([f64; 2], f64),
    handling: &Handling,
    dt: f64,
) -> Body {
    let mut body = body;
    let (forward, right, up) = axes(&body, handling);
    let boost = if held.run { 2.0 } else { 1.0 };
    let max = handling.max_px_s * boost;
    let blend = 1.0 - (-SPEED_RATE * dt).exp();
    match handling.kind {
        PilotHandling::FreeFlight => {
            // By the right-hand rule in this y-down space: a turn about its up swings the
            // nose right, one about its right swings it down, and one about its nose raises
            // its right side, so pitching up and a clockwise roll as the pilot sees it
            // (the right side lowered) turn the other way.
            let turn = Quat::about(up, look[0])
                .then(Quat::about(right, -look[1]))
                .then(Quat::about(forward, -roll * ROLL_DPS * dt));
            body.pose.turn = body.pose.turn.then(turn);
            let (forward, right, up) = axes(&body, handling);
            let wish = [0, 1, 2].map(|i| {
                (forward[i] * held.forward + right[i] * held.right + up[i] * held.up) * max
            });
            body.velocity =
                [0, 1, 2].map(|i| body.velocity[i] + (wish[i] - body.velocity[i]) * blend);
        }
        PilotHandling::Ground => {
            // Steering and the look turn it about the scene's up; it keeps its height.
            let steer = look[0] + held.right * STEER_DPS * dt;
            body.pose.turn = body.pose.turn.then(Quat::about([0.0, -1.0, 0.0], steer));
            let (forward, _, _) = axes(&body, handling);
            let flat = forward[0].hypot(forward[2]);
            let ahead = if flat < 1e-9 {
                [0.0; 3]
            } else {
                [forward[0] / flat, 0.0, forward[2] / flat]
            };
            let speed = [0, 2]
                .map(|i| body.velocity[i] * ahead[i])
                .iter()
                .sum::<f64>();
            let speed = speed + (held.forward * max - speed) * blend;
            body.velocity = [ahead[0] * speed, 0.0, ahead[2] * speed];
        }
    }
    let moving = held.forward != 0.0 || held.right != 0.0 || held.up != 0.0;
    let speed = body.velocity.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !moving && speed < REST_PX_S {
        body.velocity = [0.0; 3];
    }
    body.pose.at = [0, 1, 2].map(|i| body.pose.at[i] + body.velocity[i] * dt);
    body
}

/// Which way the nose points, in degrees clockwise from looking into the scene (along
/// -z), seen from above, and how far up, in degrees.
pub(crate) fn heading(body: &Body, handling: &Handling) -> (f64, f64) {
    let (f, _, _) = axes(body, handling);
    let flat = f[0].hypot(f[2]);
    (
        f[0].atan2(-f[2]).to_degrees(),
        (-f[1]).atan2(flat).to_degrees(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_protocol::ItemId;

    fn f(v: f32) -> Finite32 {
        Finite32::new(v).expect("finite")
    }

    fn geometry(tilt: f32, turn: f32, rotation: f32) -> ItemGeometry {
        let mut geometry = ItemGeometry::covering_canvas(1920, 1080).expect("canvas");
        geometry.tilt_deg = f(tilt);
        geometry.turn_deg = f(turn);
        geometry.rotation_deg = f(rotation);
        geometry.depth_px = f(-200.0);
        geometry
    }

    fn handling(kind: PilotHandling, nose: f32) -> Handling {
        Handling::of(
            &PilotVehicle {
                item_id: ItemId::new("ship"),
                handling: kind,
                max_speed_mps: Some(f(10.0)),
                nose_deg: f(nose),
            },
            360.0,
        )
    }

    fn still(geometry: &ItemGeometry) -> Body {
        Body {
            pose: Pose::of(geometry),
            velocity: [0.0; 3],
        }
    }

    fn close(a: [f64; 3], b: [f64; 3]) -> bool {
        (0..3).all(|i| (a[i] - b[i]).abs() < 1e-6)
    }

    #[test]
    fn a_pose_reads_back_the_geometry_it_came_from() {
        for (tilt, turn, rotation) in [(0.0, 0.0, 0.0), (20.0, -35.0, 70.0), (-80.0, 60.0, -150.0)]
        {
            let placed = geometry(tilt, turn, rotation);
            let back = Pose::of(&placed).geometry(placed);
            for (a, b) in [
                (back.tilt_deg, placed.tilt_deg),
                (back.turn_deg, placed.turn_deg),
                (back.rotation_deg, placed.rotation_deg),
                (back.depth_px, placed.depth_px),
            ] {
                assert!((a.get() - b.get()).abs() < 1e-3, "{back:?} from {placed:?}");
            }
        }
    }

    #[test]
    fn a_pose_turns_points_as_the_geometry_does() {
        // A point on the item's right edge, turned as the geometry turns it.
        let placed = geometry(20.0, -35.0, 70.0);
        let pose = Pose::of(&placed);
        let turned = pose.turn.rotate([100.0, 0.0, 0.0]);
        let jstream_protocol::Placed::At(at) = placed.place(100.0, 0.0).expect("placed") else {
            panic!("in front");
        };
        assert!(
            (turned[0] + 960.0 - f64::from(at.x)).abs() < 1e-3,
            "{turned:?} {at:?}"
        );
        assert!(
            (turned[1] + 540.0 - f64::from(at.y)).abs() < 1e-3,
            "{turned:?} {at:?}"
        );
    }

    #[test]
    fn free_flight_thrusts_along_the_nose_and_turns_about_itself() {
        let flat = geometry(0.0, 0.0, 0.0);
        let h = handling(PilotHandling::FreeFlight, 0.0);
        let (forward, right, up) = axes(&still(&flat), &h);
        assert!(close(forward, [0.0, 0.0, -1.0]) && close(right, [1.0, 0.0, 0.0]));
        assert!(close(up, [0.0, -1.0, 0.0]));
        let held = Held {
            forward: 1.0,
            ..Held::default()
        };
        let mut body = still(&flat);
        for _ in 0..600 {
            body = step(body, held, ([0.0; 2], 0.0), &h, 1.0 / 120.0);
        }
        assert!(
            body.pose.at[2] < -200.0 - 3000.0,
            "it flew into the scene: {body:?}"
        );
        let speed = body.velocity[2].abs();
        assert!(
            (speed - 3600.0).abs() < 100.0,
            "near its top speed: {speed}"
        );

        // A look to the right swings the nose right, up swings it up, and a roll to the
        // right lowers the right side.
        let yawed = step(still(&flat), Held::default(), ([90.0, 0.0], 0.0), &h, 0.0);
        assert!(close(axes(&yawed, &h).0, [1.0, 0.0, 0.0]), "{yawed:?}");
        let pitched = step(still(&flat), Held::default(), ([0.0, 90.0], 0.0), &h, 0.0);
        assert!(close(axes(&pitched, &h).0, [0.0, -1.0, 0.0]), "{pitched:?}");
        let rolled = step(still(&flat), Held::default(), ([0.0; 2], 1.0), &h, 1.0);
        assert!(close(axes(&rolled, &h).1, [0.0, 1.0, 0.0]), "{rolled:?}");
        // Pitched straight up, it turns on through the top instead of locking.
        let over = step(pitched, Held::default(), ([0.0, 90.0], 0.0), &h, 0.0);
        assert!(close(axes(&over, &h).0, [0.0, 0.0, 1.0]), "{over:?}");
    }

    #[test]
    fn a_nose_toward_the_viewer_flies_toward_the_viewer() {
        let h = handling(PilotHandling::FreeFlight, 180.0);
        let body = still(&geometry(0.0, 0.0, 0.0));
        assert!(close(axes(&body, &h).0, [0.0, 0.0, 1.0]));
        assert!(
            close(axes(&body, &h).1, [-1.0, 0.0, 0.0]),
            "its right is the viewer's left"
        );
        assert!((heading(&body, &h).0.rem_euclid(360.0) - 180.0).abs() < 1e-6);
    }

    #[test]
    fn a_ground_vehicle_steers_on_the_level_and_keeps_its_height() {
        let h = handling(PilotHandling::Ground, 0.0);
        let held = Held {
            forward: 1.0,
            right: 1.0,
            up: 1.0,
            ..Held::default()
        };
        let mut body = still(&geometry(0.0, 0.0, 0.0));
        for _ in 0..120 {
            body = step(body, held, ([0.0; 2], 0.0), &h, 1.0 / 120.0);
        }
        assert_eq!(body.pose.at[1], 540.0, "up does nothing on the ground");
        let (yaw, pitch) = heading(&body, &h);
        assert!((yaw - 90.0).abs() < 1.0, "a second at full lock: {yaw}");
        assert!(pitch.abs() < 1e-6);
        assert!(
            body.pose.at[0] > 960.0 && body.pose.at[2] < -200.0,
            "{body:?}"
        );
    }

    #[test]
    fn letting_go_coasts_to_a_stop() {
        let h = handling(PilotHandling::FreeFlight, 0.0);
        let mut body = still(&geometry(0.0, 0.0, 0.0));
        body.velocity = [0.0, 0.0, -1000.0];
        for _ in 0..1200 {
            body = step(body, Held::default(), ([0.0; 2], 0.0), &h, 1.0 / 120.0);
        }
        assert_eq!(body.velocity, [0.0; 3]);
    }
}
