//! Pilot mode: a scene family's camera as the eyes of a person walking the scene
//! (`pilot.set_enabled`, `pilot.input`, `scene.pilot`).
//!
//! The engine keeps one [`Pilot`] per scene family that pilot mode is on for, in
//! [`Pilots`]. `pilot.input` only stores what the controls hold; the `jstream-pilot`
//! thread steps every pilot at a fixed [`STEP`] on the engine's animation clock, so a
//! pilot moves as fast however often input comes, and publishes each one's last two
//! poses on the render parameter channel ([`LiveParams`](crate::snapshot)) as a
//! [`Drawn`]. The render thread draws the pose between the two for its frame's time,
//! one step behind, so a picture moves smoothly between steps and the render thread
//! does no stepping of its own.
//!
//! A pilot replaces the family's camera as its keyframe glide, camera motion, live aim
//! and the 3D group it rides with would place it: its eye and look replace the camera's
//! position, aim and roll, and only the field of view is kept, so the live aim's zoom
//! still applies and its pan and tilt don't. Turned off, it glides back to the camera underneath over
//! [`RELEASE_SECS`] and is forgotten.
//!
//! A walker meets the scene as a [`world::World`] built at each step from what is drawn:
//! the environment light's ground plane, or the floor it started on, and the surface of
//! each visible model near it as it is placed. It stands on what is under it, steps up low
//! edges, falls under gravity and jumps; a flyer passes through everything.
//!
//! A keyframe switch in the family that changes the camera takes the pilot to the
//! keyframe's camera over the transition running, from wherever it is, and it carries on
//! from there; the controls wait until it lands. One that keeps the camera leaves it be.
//!
//! A pilot in the vehicle mode drives an item instead of the camera
//! ([`vehicle`]): it publishes the item's last two poses as a [`VehicleDrawn`], which
//! replaces the item's position and turn wherever it is drawn at a frame's time, before
//! its motion, so a camera anchored to it rides along. Nothing stored changes, and turned
//! off, the item glides back to where it is stored.

pub(crate) mod vehicle;
mod walk;
pub(crate) mod world;

use std::collections::{BTreeMap, BTreeSet};

use jstream_media::MediaTime;
use jstream_protocol::{
    ClientId, Finite32, ItemGeometry, ItemId, PilotControls, PilotInfo, PilotMode, PilotVehicle,
    SceneCamera, SceneId, Vec3,
};

/// How long one step of the pilot is, in seconds: 120 steps a second.
pub(crate) const STEP: f64 = 1.0 / 120.0;
/// How often the `jstream-pilot` thread wakes to step the pilots.
pub(crate) const EVERY: std::time::Duration = std::time::Duration::from_micros(8_333);
/// The most steps one wake takes, so a stalled thread never jumps a pilot across the
/// scene: a quarter of a second.
const MAX_STEPS: u32 = 30;
/// How long held controls last without a new `pilot.input`, in seconds: a client that
/// stops sending stops the pilot, as letting the keys go does.
pub(crate) const INPUT_LASTS: f64 = 1.0;
/// How long a pilot turned off takes to glide back to the camera underneath, in seconds.
pub(crate) const RELEASE_SECS: f64 = 0.6;
/// Scene pixels to a metre are the canvas's height over this: a third, so 1080 pixels
/// is 3 m and a person's eye sits where a framing camera's view feels human.
const CANVAS_METRES: f64 = 3.0;

/// Where a pilot's eye is and which way it looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pose {
    /// The eye, in scene pixels.
    pub(crate) eye: [f64; 3],
    /// Degrees clockwise from looking into the scene (along -z), seen from above. Not
    /// wrapped, so two poses a step apart always interpolate the short way.
    pub(crate) yaw_deg: f64,
    /// Degrees up from level.
    pub(crate) pitch_deg: f64,
}

impl Pose {
    /// The pose `camera` looks from: its position, and the way to its target.
    fn of(camera: &SceneCamera) -> Self {
        let p = [
            f64::from(camera.position.x.get()),
            f64::from(camera.position.y.get()),
            f64::from(camera.position.z.get()),
        ];
        let t = [
            f64::from(camera.target.x.get()),
            f64::from(camera.target.y.get()),
            f64::from(camera.target.z.get()),
        ];
        let d = [t[0] - p[0], t[1] - p[1], t[2] - p[2]];
        let flat = d[0].hypot(d[2]);
        Self {
            eye: p,
            yaw_deg: d[0].atan2(-d[2]).to_degrees(),
            pitch_deg: (-d[1])
                .atan2(flat)
                .to_degrees()
                .clamp(-walk::MAX_PITCH_DEG, walk::MAX_PITCH_DEG),
        }
    }

    /// The unit vector it looks along.
    fn direction(&self) -> [f64; 3] {
        let (yaw, pitch) = (self.yaw_deg.to_radians(), self.pitch_deg.to_radians());
        [
            pitch.cos() * yaw.sin(),
            -pitch.sin(),
            -pitch.cos() * yaw.cos(),
        ]
    }

    fn lerp(&self, to: &Pose, k: f64) -> Pose {
        let mix = |a: f64, b: f64| a + (b - a) * k;
        Pose {
            eye: [
                mix(self.eye[0], to.eye[0]),
                mix(self.eye[1], to.eye[1]),
                mix(self.eye[2], to.eye[2]),
            ],
            yaw_deg: mix(self.yaw_deg, to.yaw_deg),
            pitch_deg: mix(self.pitch_deg, to.pitch_deg),
        }
    }
}

/// What the render thread draws a piloted family's camera from: the pilot's last two
/// poses with their times, in seconds on the animation clock, and when it was turned off
/// if it glides back. Small and `Copy`, so the parameter channel carries it as a value.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Drawn {
    from: (f64, Pose),
    to: (f64, Pose),
    /// When the glide back to the camera underneath started, once turned off.
    released: Option<f64>,
}

impl Drawn {
    /// Whether a picture drawn through it changes with time: the pilot moved in its last
    /// step, or it glides back.
    pub(crate) fn moves(&self) -> bool {
        self.from.1 != self.to.1 || self.released.is_some()
    }

    /// The pose at `at` seconds: one step behind, between the last two poses.
    fn pose_at(&self, at: f64) -> Pose {
        let (t0, from) = self.from;
        let (t1, to) = self.to;
        let at = at - STEP;
        if t1 <= t0 || at >= t1 {
            to
        } else if at <= t0 {
            from
        } else {
            from.lerp(&to, (at - t0) / (t1 - t0))
        }
    }

    /// `camera`, the family's camera as it would be drawn at `at` without a pilot, as the
    /// pilot draws it: from the pilot's eye along its look, level, with `camera`'s field
    /// of view and target distance. Gliding back, it eases from that to `camera`.
    pub(crate) fn apply(&self, camera: SceneCamera, at: MediaTime) -> SceneCamera {
        let at = at.as_secs_f64();
        let pose = self.pose_at(at);
        let k = match self.released {
            Some(start) => {
                let k = ((at - start) / RELEASE_SECS).clamp(0.0, 1.0);
                k * k * (3.0 - 2.0 * k)
            }
            None => 0.0,
        };
        if k >= 1.0 {
            return camera;
        }
        let under = Pose::of(&camera);
        let eye = pose.lerp(&under, k).eye;
        // The direction eases as a vector, so it takes the short way round whatever
        // the two yaws are.
        let (a, b) = (pose.direction(), under.direction());
        let mut dir = [
            a[0] + (b[0] - a[0]) * k,
            a[1] + (b[1] - a[1]) * k,
            a[2] + (b[2] - a[2]) * k,
        ];
        let length = (dir[0] * dir[0] + dir[1] * dir[1] + dir[2] * dir[2]).sqrt();
        if length < 1e-9 {
            dir = b;
        } else {
            dir = dir.map(|v| v / length);
        }
        let reach = f64::from(camera.target_distance()).max(1.0);
        let point = |v: [f64; 3]| Vec3::new(v[0] as f32, v[1] as f32, v[2] as f32);
        let (Some(position), Some(target)) = (
            point(eye),
            point([
                eye[0] + dir[0] * reach,
                eye[1] + dir[1] * reach,
                eye[2] + dir[2] * reach,
            ]),
        ) else {
            return camera;
        };
        let roll = f64::from(camera.roll_deg.get()) * k;
        SceneCamera {
            position,
            target,
            roll_deg: Finite32::new(roll as f32).unwrap_or(Finite32::ZERO),
            ..camera
        }
    }
}

/// One scene family's pilot.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Pilot {
    mode: PilotMode,
    body: walk::Body,
    px_per_m: f64,
    /// Where a walker's feet stand in a scene with no ground: where they were when it
    /// started.
    floor: f64,
    /// The session driving it, once one has sent input.
    driver: Option<ClientId>,
    /// What the driver's controls hold, and when they last said so, in seconds.
    held: walk::Held,
    held_at: f64,
    /// The look the driver asked for since the last step: yaw and pitch in degrees.
    look: [f64; 2],
    /// The time it has been stepped to, in seconds.
    stepped: f64,
    /// The last two poses, for the render thread.
    drawn: Drawn,
    /// Which scene of its family was shown when it last looked: a keyframe switch
    /// changes it.
    shown: Option<SceneId>,
    /// A keyframe's camera it glides to, ignoring the controls until it lands.
    going: Option<Going>,
    /// The roll the driver's controls hold, -1 to 1.
    roll: f64,
    /// The vehicle it drives, in the vehicle mode.
    vehicle: Option<Driving>,
    /// Whether the driver's use is held, and whether it was pressed since the pilot
    /// last looked for what to use.
    use_held: bool,
    used: bool,
    /// The item it would use now.
    can_use: Option<ItemId>,
    /// The items whose boxes its body is in.
    inside: BTreeSet<ItemId>,
}

/// The vehicle a pilot drives.
#[derive(Clone, Debug, PartialEq)]
struct Driving {
    item: ItemId,
    handling: vehicle::Handling,
    body: vehicle::Body,
    drawn: VehicleDrawn,
}

impl Driving {
    /// Lets it go at `at` seconds, where it is drawn now and standing still, to glide
    /// back to where it is stored. A vehicle already let go glides on.
    fn release(&mut self, at: f64) {
        if self.drawn.released.is_some() {
            return;
        }
        let pose = self.drawn.pose_at(at);
        self.drawn = VehicleDrawn {
            from: (at, pose),
            to: (at, pose),
            released: Some(at),
        };
    }
}

/// What the render thread draws a driven vehicle from: its last two poses with their
/// times, in seconds on the animation clock, and when it was let go if it glides back to
/// where it is stored, as [`Drawn`] is for a camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct VehicleDrawn {
    from: (f64, vehicle::Pose),
    to: (f64, vehicle::Pose),
    released: Option<f64>,
}

impl VehicleDrawn {
    /// Whether an item drawn through it changes with time.
    pub(crate) fn moves(&self) -> bool {
        self.from.1 != self.to.1 || self.released.is_some()
    }

    fn pose_at(&self, at: f64) -> vehicle::Pose {
        let (t0, from) = self.from;
        let (t1, to) = self.to;
        let at = at - STEP;
        if t1 <= t0 || at >= t1 {
            to
        } else if at <= t0 {
            from
        } else {
            from.lerp(&to, (at - t0) / (t1 - t0))
        }
    }

    /// `geometry`, the item's as it would be drawn at `at` without a pilot, moved to the
    /// vehicle's pose; let go, it eases from there back to `geometry`.
    pub(crate) fn apply(&self, geometry: ItemGeometry, at: MediaTime) -> ItemGeometry {
        let at = at.as_secs_f64();
        let pose = self.pose_at(at);
        let k = match self.released {
            Some(start) => {
                let k = ((at - start) / RELEASE_SECS).clamp(0.0, 1.0);
                k * k * (3.0 - 2.0 * k)
            }
            None => 0.0,
        };
        if k >= 1.0 {
            return geometry;
        }
        pose.lerp(&vehicle::Pose::of(&geometry), k)
            .geometry(geometry)
    }
}

/// A pilot's glide to a keyframe's camera: from where it was, to the camera's pose, over
/// `secs` from `start` on the animation clock.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Going {
    from: Pose,
    to: Pose,
    start: f64,
    secs: f64,
}

impl Going {
    /// The pose at `at` seconds, and whether it has landed.
    fn pose_at(&self, at: f64) -> (Pose, bool) {
        let k = if self.secs > 0.0 {
            ((at - self.start) / self.secs).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if k >= 1.0 {
            (self.to, true)
        } else {
            (self.from.lerp(&self.to, k * k * (3.0 - 2.0 * k)), false)
        }
    }
}

impl Pilot {
    fn new(mode: PilotMode, from: &SceneCamera, canvas_height: u32, at: f64) -> Self {
        let pose = Pose::of(from);
        let px_per_m = f64::from(canvas_height.max(1)) / CANVAS_METRES;
        Self {
            mode,
            body: walk::Body {
                pose,
                velocity: [0.0; 3],
                grounded: false,
            },
            px_per_m,
            floor: pose.eye[1] + walk::EYE_M * px_per_m,
            driver: None,
            held: walk::Held::default(),
            held_at: at,
            look: [0.0; 2],
            stepped: at,
            drawn: Drawn {
                from: (at, pose),
                to: (at, pose),
                released: None,
            },
            shown: None,
            going: None,
            roll: 0.0,
            vehicle: None,
            use_held: false,
            used: false,
            can_use: None,
            inside: BTreeSet::new(),
        }
    }

    /// A pilot driving `item`, placed by `geometry` now, as `settings` says.
    fn driving(
        item: ItemId,
        settings: &PilotVehicle,
        geometry: &ItemGeometry,
        from: &SceneCamera,
        canvas_height: u32,
        at: f64,
    ) -> Self {
        let mut pilot = Self::new(PilotMode::Vehicle, from, canvas_height, at);
        let pose = vehicle::Pose::of(geometry);
        pilot.vehicle = Some(Driving {
            item,
            handling: vehicle::Handling::of(settings, pilot.px_per_m),
            body: vehicle::Body {
                pose,
                velocity: [0.0; 3],
            },
            drawn: VehicleDrawn {
                from: (at, pose),
                to: (at, pose),
                released: None,
            },
        });
        pilot
    }

    fn enabled(&self) -> bool {
        self.drawn.released.is_none()
    }

    /// Steps it up to `at` seconds. Returns whether its drawn poses changed.
    fn advance(&mut self, at: f64, world: &world::World) -> bool {
        if !self.enabled() {
            return false;
        }
        if at - self.held_at > INPUT_LASTS {
            self.held = walk::Held::default();
            self.roll = 0.0;
        }
        if self.vehicle.is_some() {
            return self.drive(at);
        }
        let before = self.drawn;
        let started = self.stepped;
        let mut steps = 0;
        while self.stepped + STEP <= at && steps < MAX_STEPS {
            let look = std::mem::take(&mut self.look);
            self.stepped += STEP;
            steps += 1;
            if let Some(going) = self.going {
                // Gliding to a keyframe's camera: the controls wait until it lands, and
                // then it starts from rest there, a walker over the floor under its eye.
                let (pose, landed) = going.pose_at(self.stepped);
                self.body.pose = pose;
                self.body.velocity = [0.0; 3];
                if landed {
                    self.going = None;
                    self.body.grounded = false;
                    self.floor = pose.eye[1] + walk::EYE_M * self.px_per_m;
                }
                continue;
            }
            let body = walk::turn(self.body, look);
            self.body = match self.mode {
                PilotMode::Walk => {
                    walk::step(body, self.held, (world, self.floor), self.px_per_m, STEP)
                }
                PilotMode::Fly | PilotMode::Vehicle => {
                    walk::fly(body, self.held, self.px_per_m, STEP)
                }
            };
        }
        if self.stepped + STEP <= at {
            // It fell behind: it skips the time it couldn't step rather than race.
            self.stepped = at;
        }
        let (_, last) = self.drawn.to;
        let still = last == self.body.pose && self.drawn.from.1 == last;
        // A pilot standing still keeps what it draws, times and all, so it publishes
        // nothing; one that moves is drawn from where it was at the last step it took.
        if steps > 0 && !still {
            let from = if last == self.body.pose {
                self.stepped
            } else {
                started
            };
            self.drawn.from = (from, last);
            self.drawn.to = (self.stepped, self.body.pose);
        }
        self.drawn != before
    }

    /// [`Self::advance`] for a pilot driving a vehicle.
    fn drive(&mut self, at: f64) -> bool {
        let Some(driving) = self.vehicle.as_mut() else {
            return false;
        };
        let before = driving.drawn;
        let started = self.stepped;
        let mut steps = 0;
        while self.stepped + STEP <= at && steps < MAX_STEPS {
            let look = std::mem::take(&mut self.look);
            driving.body = vehicle::step(
                driving.body,
                self.held,
                (look, self.roll),
                &driving.handling,
                STEP,
            );
            self.stepped += STEP;
            steps += 1;
        }
        if self.stepped + STEP <= at {
            self.stepped = at;
        }
        let (_, last) = driving.drawn.to;
        let pose = driving.body.pose;
        let still = last == pose && driving.drawn.from.1 == last;
        if steps > 0 && !still {
            let from = if last == pose { self.stepped } else { started };
            driving.drawn.from = (from, last);
            driving.drawn.to = (self.stepped, pose);
        }
        driving.drawn != before
    }

    fn info(&self) -> PilotInfo {
        if let Some(driving) = &self.vehicle {
            let finite = |v: f64| Finite32::new(v as f32).unwrap_or(Finite32::ZERO);
            let at = driving.body.pose.at;
            let v = driving.body.velocity;
            let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() / self.px_per_m;
            let (yaw, pitch) = vehicle::heading(&driving.body, &driving.handling);
            return PilotInfo {
                enabled: true,
                mode: Some(PilotMode::Vehicle),
                driven: self.driver.is_some(),
                grounded: false,
                vehicle: Some(driving.item.clone()),
                can_use: None,
                position: Vec3::new(at[0] as f32, at[1] as f32, at[2] as f32),
                yaw_deg: finite(yaw.rem_euclid(360.0)),
                pitch_deg: finite(pitch),
                speed_mps: finite(speed),
                px_per_m: finite(self.px_per_m),
            };
        }
        let finite = |v: f64| Finite32::new(v as f32).unwrap_or(Finite32::ZERO);
        let eye = self.body.pose.eye;
        let v = self.body.velocity;
        let speed = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt() / self.px_per_m;
        PilotInfo {
            enabled: true,
            mode: Some(self.mode),
            driven: self.driver.is_some(),
            grounded: self.body.grounded,
            vehicle: None,
            can_use: self.can_use.clone(),
            position: Vec3::new(eye[0] as f32, eye[1] as f32, eye[2] as f32),
            yaw_deg: finite(self.body.pose.yaw_deg.rem_euclid(360.0)),
            pitch_deg: finite(self.body.pose.pitch_deg),
            speed_mps: finite(speed),
            px_per_m: finite(self.px_per_m),
        }
    }
}

/// Why a pilot refused input.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Refused {
    /// Pilot mode is off for the family.
    Off,
    /// Another session drives it.
    Driven,
}

/// What changed for a family's pilot that `pilot.changed` tells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Change {
    pub(crate) family: SceneId,
    pub(crate) enabled: bool,
    pub(crate) driven: bool,
}

/// Every scene family's pilot.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Pilots {
    by_family: BTreeMap<SceneId, Pilot>,
    /// Vehicles a pilot that stays on got out of, gliding back to where they are stored.
    leaving: BTreeMap<ItemId, VehicleDrawn>,
}

/// How far ahead, in metres, a pilot can use an item it looks at.
const USE_REACH_M: f64 = 2.5;

/// How far around a walker's eye, in metres, the world it collides with is gathered:
/// past its feet, and past anywhere one step can take it.
const REACH_M: f64 = 4.0;

fn secs(at: MediaTime) -> f64 {
    at.as_secs_f64()
}

impl Pilots {
    /// Whether pilot mode is on for `family`.
    pub(crate) fn enabled(&self, family: &SceneId) -> bool {
        self.by_family.get(family).is_some_and(Pilot::enabled)
    }

    /// Whether any pilot needs stepping or is gliding back, or a vehicle is.
    pub(crate) fn any(&self) -> bool {
        !self.by_family.is_empty() || !self.leaving.is_empty()
    }

    /// Replaces `pilot` with `with`, keeping its driver, and lets the vehicle it was
    /// driving glide home from where it is.
    fn replace(
        leaving: &mut BTreeMap<ItemId, VehicleDrawn>,
        pilot: &mut Pilot,
        with: Pilot,
        at: f64,
    ) {
        let driver = pilot.driver.take();
        let old = std::mem::replace(pilot, with);
        pilot.driver = driver;
        if let Some(mut driving) = old.vehicle {
            driving.release(at);
            leaving.insert(driving.item, driving.drawn);
        }
    }

    /// Turns pilot mode on for `family` at `at`, starting from `from`, the camera last
    /// drawn for it, with a canvas `canvas_height` pixels tall, moving as `mode` says, or
    /// walking when `None`. A pilot already on switches to `mode`, and keeps the mode it
    /// has when `None`; one gliding back starts again from where it is. Returns whether it
    /// was off.
    pub(crate) fn enable(
        &mut self,
        family: &SceneId,
        mode: Option<PilotMode>,
        from: &SceneCamera,
        canvas_height: u32,
        at: MediaTime,
    ) -> bool {
        let at = secs(at);
        match self.by_family.get_mut(family) {
            Some(pilot) if pilot.enabled() && pilot.vehicle.is_some() => {
                // Out of the vehicle, which glides home as the pilot sets off on foot or
                // flying; with no mode named, it stays aboard.
                if let Some(mode) = mode {
                    let on_foot = Pilot::new(mode, from, canvas_height, at);
                    Self::replace(&mut self.leaving, pilot, on_foot, at);
                }
                false
            }
            Some(pilot) if pilot.enabled() => {
                let mode = mode.unwrap_or(pilot.mode);
                if pilot.mode != mode {
                    // Landing from flight, or taking off, starts from rest.
                    pilot.mode = mode;
                    pilot.body.velocity = [0.0; 3];
                    pilot.body.grounded = false;
                }
                false
            }
            Some(pilot) => {
                // Gliding back: it picks up from the camera drawn now.
                let on_foot = Pilot::new(mode.unwrap_or_default(), from, canvas_height, at);
                Self::replace(&mut self.leaving, pilot, on_foot, at);
                true
            }
            None => {
                self.by_family.insert(
                    family.clone(),
                    Pilot::new(mode.unwrap_or_default(), from, canvas_height, at),
                );
                true
            }
        }
    }

    /// Turns pilot mode on for `family` at `at` in the vehicle mode, driving `item`, which
    /// is placed by `geometry` now, as `settings` says; `from` and `canvas_height` as for
    /// [`Self::enable`]. A pilot already driving `item` takes the new settings where it
    /// is; one on foot, or driving another item, gets in. Returns whether it was off.
    pub(crate) fn enable_vehicle(
        &mut self,
        family: &SceneId,
        (item, settings, geometry): (&ItemId, &PilotVehicle, &ItemGeometry),
        from: &SceneCamera,
        canvas_height: u32,
        at: MediaTime,
    ) -> bool {
        // A vehicle gliding home is taken from where it is drawn now.
        let gliding = self.leaving.remove(item).or_else(|| {
            self.by_family
                .get(family)
                .and_then(|pilot| pilot.vehicle.as_ref())
                .filter(|driving| &driving.item == item && driving.drawn.released.is_some())
                .map(|driving| driving.drawn)
        });
        let geometry = &gliding.map_or(*geometry, |drawn| drawn.apply(*geometry, at));
        let at = secs(at);
        let fresh = || Pilot::driving(item.clone(), settings, geometry, from, canvas_height, at);
        match self.by_family.get_mut(family) {
            Some(pilot) if pilot.enabled() => {
                match pilot.vehicle.as_mut() {
                    Some(driving) if &driving.item == item => {
                        driving.handling = vehicle::Handling::of(settings, pilot.px_per_m);
                    }
                    _ => Self::replace(&mut self.leaving, pilot, fresh(), at),
                }
                false
            }
            Some(pilot) => {
                Self::replace(&mut self.leaving, pilot, fresh(), at);
                true
            }
            None => {
                self.by_family.insert(family.clone(), fresh());
                true
            }
        }
    }

    /// Turns pilot mode off for `family` at `at`: its camera glides back. Returns whether
    /// it was on.
    pub(crate) fn disable(&mut self, family: &SceneId, at: MediaTime) -> bool {
        let at = secs(at);
        let Some(pilot) = self.by_family.get_mut(family) else {
            return false;
        };
        if !pilot.enabled() {
            return false;
        }
        // It glides from where it is drawn now, standing still.
        if let Some(driving) = pilot.vehicle.as_mut() {
            driving.release(at);
        }
        let pose = pilot.drawn.pose_at(at);
        pilot.drawn = Drawn {
            from: (at, pose),
            to: (at, pose),
            released: Some(at),
        };
        pilot.driver = None;
        true
    }

    /// Takes `controls` from `client` for `family`'s pilot at `at`: they apply from its
    /// next step, at most one step after `at`. Returns whether `client` became its driver.
    pub(crate) fn input(
        &mut self,
        family: &SceneId,
        client: &ClientId,
        controls: &PilotControls,
        at: MediaTime,
    ) -> Result<bool, Refused> {
        let at = secs(at);
        let pilot = self
            .by_family
            .get_mut(family)
            .filter(|pilot| pilot.enabled())
            .ok_or(Refused::Off)?;
        let took = match &pilot.driver {
            Some(driver) if driver != client => return Err(Refused::Driven),
            Some(_) => false,
            None => {
                pilot.driver = Some(client.clone());
                true
            }
        };
        let get = |v: Finite32| f64::from(v.get());
        pilot.held = walk::Held {
            right: get(controls.moves[0]),
            forward: get(controls.moves[2]),
            up: get(controls.moves[1]),
            run: controls.run,
            jump: controls.jump,
        };
        pilot.roll = get(controls.roll);
        // Use fires as it is pressed.
        pilot.used |= controls.use_item && !pilot.use_held;
        pilot.use_held = controls.use_item;
        pilot.held_at = at;
        pilot.look[0] += get(controls.look[0]);
        pilot.look[1] += get(controls.look[1]);
        Ok(took)
    }

    /// Which scene of `family` its pilot last saw shown, if it is on.
    pub(crate) fn shown(&self, family: &SceneId) -> Option<&SceneId> {
        self.by_family
            .get(family)
            .filter(|pilot| pilot.enabled())
            .and_then(|pilot| pilot.shown.as_ref())
    }

    /// Tells `family`'s pilot that `shown` is the scene of the family shown now. With
    /// `to`, the keyframe switched to has a camera of its own, and the pilot glides from
    /// where it is to that camera over `over` seconds from `at`, ignoring the controls until it
    /// lands, then carries on from there. Returns whether the pilot changed.
    pub(crate) fn go_to(
        &mut self,
        family: &SceneId,
        shown: SceneId,
        to: Option<&SceneCamera>,
        over: f64,
        at: MediaTime,
    ) -> bool {
        let Some(pilot) = self.by_family.get_mut(family).filter(|p| p.enabled()) else {
            return false;
        };
        pilot.shown = Some(shown);
        // A vehicle's camera is the scene's: a keyframe moves it as it would anyway.
        let (Some(to), None) = (to, &pilot.vehicle) else {
            return false;
        };
        let from = pilot.body.pose;
        let mut to = Pose::of(to);
        // The yaw goes the short way round.
        to.yaw_deg = from.yaw_deg + (to.yaw_deg - from.yaw_deg + 180.0).rem_euclid(360.0) - 180.0;
        pilot.going = Some(Going {
            from,
            to,
            start: secs(at),
            secs: over.max(0.0),
        });
        pilot.held = walk::Held::default();
        pilot.look = [0.0; 2];
        true
    }

    /// Lets go of every pilot `client` drives: its session ended. They stop where they
    /// are and stay on. Returns the families that changed.
    pub(crate) fn forget(&mut self, client: &ClientId) -> Vec<Change> {
        let mut changed = Vec::new();
        for (family, pilot) in &mut self.by_family {
            if pilot.driver.as_ref() == Some(client) {
                pilot.driver = None;
                pilot.held = walk::Held::default();
                pilot.roll = 0.0;
                changed.push(Change {
                    family: family.clone(),
                    enabled: pilot.enabled(),
                    driven: false,
                });
            }
        }
        changed
    }

    /// Steps every pilot to `at` in what `world_of` gives for its family around a
    /// walker (the box, in the scene, its next steps can reach), and forgets those whose
    /// glide back is over. Returns whether what the render thread draws changed.
    pub(crate) fn tick(
        &mut self,
        at: MediaTime,
        world_of: impl Fn(&SceneId, ([f64; 3], [f64; 3])) -> world::World,
    ) -> bool {
        let at = secs(at);
        let before = self.by_family.len();
        self.by_family.retain(|_, pilot| {
            pilot
                .drawn
                .released
                .is_none_or(|start| at - start < RELEASE_SECS)
        });
        let leaving = self.leaving.len();
        self.leaving
            .retain(|_, drawn| drawn.released.is_none_or(|start| at - start < RELEASE_SECS));
        let mut changed = self.by_family.len() != before || self.leaving.len() != leaving;
        for (family, pilot) in &mut self.by_family {
            if pilot.enabled() {
                let world = match pilot.mode {
                    PilotMode::Walk => {
                        let reach = REACH_M * pilot.px_per_m;
                        let eye = pilot.body.pose.eye;
                        world_of(family, (eye.map(|v| v - reach), eye.map(|v| v + reach)))
                    }
                    PilotMode::Fly | PilotMode::Vehicle => world::World::default(),
                };
                changed |= pilot.advance(at, &world);
            }
        }
        changed
    }

    /// What the render thread draws each piloted family's camera from: a pilot driving
    /// a vehicle leaves the camera to the scene.
    pub(crate) fn drawn(&self) -> BTreeMap<SceneId, Drawn> {
        self.by_family
            .iter()
            .filter(|(_, pilot)| pilot.vehicle.is_none())
            .map(|(family, pilot)| (family.clone(), pilot.drawn))
            .collect()
    }

    /// What the render thread draws each driven vehicle from, by its item, and each one
    /// gliding home: one a pilot drives wins over one it got out of.
    pub(crate) fn vehicles(&self) -> BTreeMap<ItemId, VehicleDrawn> {
        let mut vehicles = self.leaving.clone();
        vehicles.extend(
            self.by_family
                .values()
                .filter_map(|pilot| pilot.vehicle.as_ref())
                .map(|driving| (driving.item.clone(), driving.drawn)),
        );
        vehicles
    }

    /// What `scene.pilot` answers for `family`, with `canvas_height` for a pilot that is
    /// off.
    pub(crate) fn info(&self, family: &SceneId, canvas_height: u32) -> PilotInfo {
        match self.by_family.get(family).filter(|pilot| pilot.enabled()) {
            Some(pilot) => pilot.info(),
            None => PilotInfo {
                enabled: false,
                mode: None,
                driven: false,
                grounded: false,
                vehicle: None,
                can_use: None,
                position: None,
                yaw_deg: Finite32::ZERO,
                pitch_deg: Finite32::ZERO,
                speed_mps: Finite32::ZERO,
                px_per_m: Finite32::new((f64::from(canvas_height.max(1)) / CANVAS_METRES) as f32)
                    .unwrap_or(Finite32::ONE),
            },
        }
    }

    /// Looks at what `family`'s pilot meets among `items`, the boxes of the items
    /// `pilot` bindings name, each with whether one of them uses it and whether one
    /// walks into or out of it: what it would use now, and what its body came into
    /// and left since it last looked. Returns the bindings to fire: an item used, as
    /// use was pressed with it in view within [`USE_REACH_M`], and an item entered or
    /// left. A pilot on foot or flying only; one in a vehicle, or off, meets nothing.
    pub(crate) fn interact(
        &mut self,
        family: &SceneId,
        items: &[(ItemId, world::Solid, bool, bool)],
    ) -> Vec<(ItemId, jstream_protocol::PilotOn)> {
        use jstream_protocol::PilotOn;
        let Some(pilot) = self.by_family.get_mut(family) else {
            return Vec::new();
        };
        if !pilot.enabled() || pilot.vehicle.is_some() {
            pilot.can_use = None;
            pilot.used = false;
            pilot.inside.clear();
            return Vec::new();
        }
        let eye = pilot.body.pose.eye;
        let look = pilot.body.pose.direction();
        let reach = USE_REACH_M * pilot.px_per_m;
        pilot.can_use = items
            .iter()
            .filter(|(_, _, uses, _)| *uses)
            .filter_map(|(item, solid, _, _)| Some((item, solid.ray_enter(eye, look, reach)?)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(item, _)| item.clone());
        let mut out = Vec::new();
        if std::mem::take(&mut pilot.used)
            && let Some(item) = &pilot.can_use
        {
            out.push((item.clone(), PilotOn::Use));
        }
        // The body: its eye, and its feet a radius above the ground.
        let radius = walk::RADIUS_M * pilot.px_per_m;
        let feet = [
            eye[0],
            eye[1] + (walk::EYE_M - walk::RADIUS_M) * pilot.px_per_m,
            eye[2],
        ];
        let inside: BTreeSet<ItemId> = items
            .iter()
            .filter(|(_, solid, _, zone)| {
                *zone && (solid.push(eye, radius).is_some() || solid.push(feet, radius).is_some())
            })
            .map(|(item, ..)| item.clone())
            .collect();
        out.extend(
            inside
                .difference(&pilot.inside)
                .map(|item| (item.clone(), PilotOn::Enter)),
        );
        out.extend(
            pilot
                .inside
                .difference(&inside)
                .map(|item| (item.clone(), PilotOn::Exit)),
        );
        pilot.inside = inside;
        out
    }

    /// Whether `family`'s pilot is driven.
    pub(crate) fn driven(&self, family: &SceneId) -> bool {
        self.by_family
            .get(family)
            .is_some_and(|pilot| pilot.driver.is_some())
    }

    /// The families with a pilot, on or gliding back.
    pub(crate) fn families(&self) -> impl Iterator<Item = &SceneId> {
        self.by_family.keys()
    }

    /// Forgets `family`'s pilot at once, gliding none back: its family can no longer be
    /// piloted. Returns whether it had one.
    pub(crate) fn forget_family(&mut self, family: &SceneId) -> bool {
        self.by_family.remove(family).is_some()
    }

    /// Forgets every pilot at once, gliding none back: the collection was replaced.
    pub(crate) fn clear(&mut self) {
        self.by_family.clear();
    }
}

#[cfg(test)]
mod tests;
