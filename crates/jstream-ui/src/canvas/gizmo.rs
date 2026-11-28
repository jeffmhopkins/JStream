//! The move and rotate gizmos of a 3D scene's selected item: arrows along the scene's
//! axes that slide it along one of them, and rings that turn it about the axis each of
//! its angles turns it about.
//!
//! The item's placement is `center.x`, `center.y` and `depth_px` in the scene's space
//! (x right, y down, z toward the canvas's viewer), turned by `rotation_deg` about z,
//! then `turn_deg` about y, then `tilt_deg` about x (`ItemGeometry::place`). So a ring is
//! one of those angles, drawn about the axis a change of it turns the item about (the
//! gimbal axes): `tilt_deg` about the scene's x, `turn_deg` about x turned by the tilt,
//! and `rotation_deg` about the item's own normal. A ring's drag adds to that one angle,
//! so it is exactly a turn about the drawn ring for the item it is drawn on.
//!
//! An object of a model picked in the Sources panel (ADR-0268) has the same gizmo on its
//! own [`Frame`]: arrows along the model's axes as the item places them, which slide its
//! offset, and rings about the gimbal axes of its own tilt, turn and roll, carried into
//! the scene the same way.
//!
//! Everything here is pure and tested natively; `mod.rs` draws it, hit-tests it and
//! sends the moved geometry, or the object's pose, as any other drag (live values, one
//! commit on release).
//!
//! Docs: crates/jstream-ui/README.md#canvas, docs/adr/0094-scene-cameras.md, docs/adr/0268-a-models-objects-move-and-turn-on-their-own.md

use crate::canvas::transform::Point;
use crate::object_poses::Pose;
use jstream_control::protocol::{CameraView, Finite32, ItemGeometry, Placed, Vec2, Vec3};

/// Which gizmo the selected item shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Three arrows along the scene's x, y and z.
    Move,
    /// Three rings, one for each of the item's angles.
    Rotate,
}

/// An axis of the scene's space, or of the item's angles for a ring: x is `tilt_deg`,
/// y `turn_deg` and z `rotation_deg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    /// The scene's x, right; for a ring, `tilt_deg`.
    X,
    /// The scene's y, down; for a ring, `turn_deg`.
    Y,
    /// The scene's z, toward the canvas's viewer; for a ring, `rotation_deg`.
    Z,
}

impl Axis {
    /// The axis's colour, as 3D tools colour x, y and z.
    pub fn colour(self) -> &'static str {
        match self {
            Axis::X => "#ef5b5b",
            Axis::Y => "#5bc46a",
            Axis::Z => "#4f8cff",
        }
    }

    /// Its letter, for a readout.
    pub fn letter(self) -> &'static str {
        match self {
            Axis::X => "X",
            Axis::Y => "Y",
            Axis::Z => "Z",
        }
    }
}

/// One handle of a gizmo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Handle {
    /// Slides the item along a scene axis.
    Arrow(Axis),
    /// Turns the item by one of its angles.
    Ring(Axis),
}

/// A drawn handle: its polylines on the canvas (a ring is cut where it passes behind the
/// camera) and, for an arrow, its tip.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    /// The handle drawn.
    pub handle: Handle,
    /// Its polylines, in canvas pixels.
    pub lines: Vec<Vec<Point>>,
    /// An arrow's tip, in canvas pixels.
    pub tip: Option<Point>,
}

/// A gizmo as the camera shows it: the item's centre on the canvas and its handles.
#[derive(Clone, Debug, PartialEq)]
pub struct Gizmo {
    /// The item's centre, in canvas pixels.
    pub origin: Point,
    /// Its handles.
    pub parts: Vec<Part>,
}

/// The screen pixels a gizmo's arrows reach and its rings' radius.
pub const ARM_PX: f32 = 90.0;
/// How close to a handle, in screen pixels, a press grabs it.
pub const GRAB_PX: f32 = 8.0;
/// Points drawn around a ring.
const RING_STEPS: usize = 64;
/// Under this sine between a handle's axis and the line of sight, an arrow pointing at
/// the camera, or a ring seen edge-on, is dragged on the screen instead of in the scene.
const EDGE_ON: f64 = 0.25;
/// Degrees a ring seen edge-on turns per screen pixel along it.
pub const RING_DEG_PER_PX: f32 = 0.5;

type V3 = [f64; 3];

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn add(a: V3, b: V3, scale: f64) -> V3 {
    [0, 1, 2].map(|i| a[i] + b[i] * scale)
}

fn unit(a: V3) -> Option<V3> {
    let length = dot(a, a).sqrt();
    (length > 1e-12 && length.is_finite()).then(|| a.map(|v| v / length))
}

/// The item's centre in the scene's space.
fn origin_of(geometry: &ItemGeometry) -> V3 {
    [
        f64::from(geometry.center.x.get()),
        f64::from(geometry.center.y.get()),
        f64::from(geometry.depth_px.get()),
    ]
}

/// The canvas point of a scene point, or `None` behind the camera.
fn project(view: &CameraView, at: V3) -> Option<Point> {
    let point = Vec3::new(at[0] as f32, at[1] as f32, at[2] as f32)?;
    match view.place(point) {
        Placed::At(p) if p.x.is_finite() && p.y.is_finite() => Some(Point { x: p.x, y: p.y }),
        _ => None,
    }
}

/// The ray from the camera through canvas point `at`, as its start and unit direction.
fn ray(view: &CameraView, at: Point) -> Option<(V3, V3)> {
    let [right, down, forward] = view.axes();
    let [cx, cy] = view.principal();
    let focal = f64::from(view.focal_px());
    let dx = f64::from(at.x) - f64::from(cx);
    let dy = f64::from(at.y) - f64::from(cy);
    let direction = [0, 1, 2].map(|i| forward[i] * focal + right[i] * dx + down[i] * dy);
    Some((view.position(), unit(direction)?))
}

/// The axis a ring turns about, for angles applied about z, then y, then x: the gimbal
/// axis of that angle, given the tilt (about x) and turn (about y).
fn gimbal(tilt_deg: f64, turn_deg: f64, axis: Axis) -> V3 {
    let (sin_t, cos_t) = tilt_deg.to_radians().sin_cos();
    let (sin_u, cos_u) = turn_deg.to_radians().sin_cos();
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        // y turned about x by the tilt (CSS rotateX).
        Axis::Y => [0.0, cos_t, sin_t],
        // z turned about y by the turn, then about x by the tilt: the item's normal.
        Axis::Z => [sin_u, -cos_u * sin_t, cos_u * cos_t],
    }
}

fn scene_axis(axis: Axis) -> V3 {
    match axis {
        Axis::X => [1.0, 0.0, 0.0],
        Axis::Y => [0.0, 1.0, 0.0],
        Axis::Z => [0.0, 0.0, 1.0],
    }
}

/// Two unit vectors spanning the plane normal to `axis`, `v = axis × u`, so the angle
/// from `u` toward `v` grows with a right-handed turn about `axis`.
fn plane_basis(axis: V3) -> (V3, V3) {
    let helper = if axis[0].abs() < 0.9 {
        [1.0, 0.0, 0.0]
    } else {
        [0.0, 1.0, 0.0]
    };
    let u = unit(cross(helper, axis)).unwrap_or([0.0, 1.0, 0.0]);
    (u, cross(axis, u))
}

const AXES: [Axis; 3] = [Axis::X, Axis::Y, Axis::Z];

fn index(axis: Axis) -> usize {
    match axis {
        Axis::X => 0,
        Axis::Y => 1,
        Axis::Z => 2,
    }
}

/// What a gizmo is drawn on: a centre in the scene, the unit axes its arrows slide along
/// and its rings turn about, and how many scene pixels one unit of an arrow's value is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    origin: V3,
    arrows: [V3; 3],
    /// Scene pixels per unit of each arrow's value: 1 for an item, which moves in scene
    /// pixels, and the model's scale along that axis for an object, which moves in the
    /// model's pixels.
    per_unit: [f64; 3],
    rings: [V3; 3],
    /// Only the roll ring: a billboard faces the camera whatever its turn and tilt.
    roll_only: bool,
}

impl Frame {
    /// The frame of an item at `geometry` through `view`: arrows along the scene's axes,
    /// rings about its angles' gimbal axes, on the angles that face a billboard to the
    /// camera.
    pub fn item(geometry: &ItemGeometry, view: &CameraView) -> Frame {
        let seen = geometry.facing(view);
        let (tilt, turn) = (
            f64::from(seen.tilt_deg.get()),
            f64::from(seen.turn_deg.get()),
        );
        Frame {
            origin: origin_of(&seen),
            arrows: AXES.map(scene_axis),
            per_unit: [1.0; 3],
            rings: AXES.map(|axis| gimbal(tilt, turn, axis)),
            roll_only: seen.billboard,
        }
    }

    /// The frame of a model's object (ADR-0268) whose centre is at `origin` in the
    /// scene: `axes` are the model's x, y and z as the item places them, each the scene
    /// vector of one of the model's pixels, and `rotation_deg` the object's own tilt, turn
    /// and roll. Its arrows are along those axes and its rings about the gimbal axes of
    /// its angles, carried into the scene by them; a mirrored placement turns the other
    /// way, so a ring's sense is flipped with it. `None` when the axes are degenerate.
    pub fn object(origin: [f64; 3], axes: [[f64; 3]; 3], rotation_deg: [f32; 3]) -> Option<Frame> {
        let arrows = [unit(axes[0])?, unit(axes[1])?, unit(axes[2])?];
        let per_unit = axes.map(|a| dot(a, a).sqrt());
        let mirrored = dot(axes[0], cross(axes[1], axes[2])) < 0.0;
        let sense = if mirrored { -1.0 } else { 1.0 };
        let [tilt, turn, _] = rotation_deg.map(f64::from);
        let carried = |g: V3| [0, 1, 2].map(|r| (0..3).map(|c| axes[c][r] * g[c]).sum::<f64>());
        let ring =
            |axis: Axis| unit(carried(gimbal(tilt, turn, axis))).map(|a| a.map(|v| v * sense));
        Some(Frame {
            origin,
            arrows,
            per_unit,
            rings: [ring(Axis::X)?, ring(Axis::Y)?, ring(Axis::Z)?],
            roll_only: false,
        })
    }

    fn arrow(&self, axis: Axis) -> V3 {
        self.arrows[index(axis)]
    }

    fn ring(&self, axis: Axis) -> V3 {
        self.rings[index(axis)]
    }

    /// How far an arrow's drag of `amount` scene pixels moves its value.
    pub fn value_of(&self, handle: Handle, amount: f64) -> f64 {
        match handle {
            Handle::Arrow(axis) => amount / self.per_unit[index(axis)],
            Handle::Ring(_) => amount,
        }
    }
}

/// The scene length an arm of `arm` canvas pixels has at the frame's distance, or `None`
/// when it isn't in front of the camera.
fn arm_length(frame: &Frame, view: &CameraView, arm: f32) -> Option<f64> {
    let depth = dot(add(frame.origin, view.position(), -1.0), view.axes()[2]);
    let focal = f64::from(view.focal_px());
    (depth > 1.0 && focal > 0.0).then(|| f64::from(arm) * depth / focal)
}

/// The handles a `kind` gizmo has on `frame`.
fn handles(kind: Kind, frame: &Frame) -> Vec<Handle> {
    match kind {
        Kind::Move => AXES.map(Handle::Arrow).to_vec(),
        Kind::Rotate if frame.roll_only => vec![Handle::Ring(Axis::Z)],
        Kind::Rotate => AXES.map(Handle::Ring).to_vec(),
    }
}

/// The `kind` gizmo on `frame` through `view`, its arms `arm` canvas pixels long on
/// screen, or `None` when its centre isn't in front of the camera.
pub fn gizmo(kind: Kind, frame: &Frame, view: &CameraView, arm: f32) -> Option<Gizmo> {
    let length = arm_length(frame, view, arm)?;
    let centre = frame.origin;
    let origin = project(view, centre)?;
    let parts = handles(kind, frame)
        .into_iter()
        .map(|handle| match handle {
            Handle::Arrow(axis) => {
                let tip = project(view, add(centre, frame.arrow(axis), length));
                Part {
                    handle,
                    lines: tip.map(|tip| vec![vec![origin, tip]]).unwrap_or_default(),
                    tip,
                }
            }
            Handle::Ring(axis) => {
                let (u, v) = plane_basis(frame.ring(axis));
                let mut lines = Vec::new();
                let mut line = Vec::new();
                for step in 0..=RING_STEPS {
                    let angle = std::f64::consts::TAU * step as f64 / RING_STEPS as f64;
                    let (sin, cos) = angle.sin_cos();
                    let at = add(add(centre, u, cos * length), v, sin * length);
                    match project(view, at) {
                        Some(point) => line.push(point),
                        None if line.len() > 1 => lines.push(std::mem::take(&mut line)),
                        None => line.clear(),
                    }
                }
                if line.len() > 1 {
                    lines.push(line);
                }
                Part {
                    handle,
                    lines,
                    tip: None,
                }
            }
        })
        .collect();
    Some(Gizmo { origin, parts })
}

fn segment_distance(point: Point, a: Point, b: Point) -> f32 {
    let (abx, aby) = (b.x - a.x, b.y - a.y);
    let length = abx * abx + aby * aby;
    let t = if length > 0.0 {
        (((point.x - a.x) * abx + (point.y - a.y) * aby) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (x, y) = (a.x + abx * t - point.x, a.y + aby * t - point.y);
    (x * x + y * y).sqrt()
}

/// The handle within `reach` canvas pixels of `point`, the nearest when several are.
pub fn handle_at(gizmo: &Gizmo, point: Point, reach: f32) -> Option<Handle> {
    let mut best: Option<(f32, Handle)> = None;
    for part in &gizmo.parts {
        let mut near = part.tip.map_or(f32::MAX, |tip| {
            ((tip.x - point.x).powi(2) + (tip.y - point.y).powi(2)).sqrt()
        });
        for line in &part.lines {
            for pair in line.windows(2) {
                near = near.min(segment_distance(point, pair[0], pair[1]));
            }
        }
        if near <= reach && best.is_none_or(|(d, _)| near < d) {
            best = Some((near, part.handle));
        }
    }
    best.map(|(_, handle)| handle)
}

/// A grabbed handle: how the pointer's moves become a distance along its axis or an
/// angle about it, fixed at the press.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Grab {
    /// An arrow seen from the side: the point of its line nearest the pointer's ray.
    Along {
        /// The item's centre at the press.
        origin: V3,
        /// The arrow's unit axis.
        axis: V3,
        /// How far along it the press was.
        from: f64,
    },
    /// An arrow pointing at or away from the camera: dragging down brings the item
    /// toward the camera, by `per_px` scene pixels per canvas pixel.
    AlongScreen {
        /// Scene pixels per canvas pixel down, signed toward the camera.
        per_px: f64,
        /// Where the press was.
        from: Point,
    },
    /// A ring facing the camera enough: the angle about its axis of where the pointer's
    /// ray meets its plane, unwrapped as it goes round.
    Around {
        /// The item's centre at the press.
        origin: V3,
        /// The ring's unit axis.
        axis: V3,
        /// Where its angles are measured from.
        u: V3,
        /// `axis × u`, a quarter turn on.
        v: V3,
        /// The pointer's angle at the last move, in radians.
        last: f64,
        /// How far it has turned since the press, in radians.
        turned: f64,
    },
    /// A ring seen edge-on: the pointer's move along the line it is on screen, the way
    /// its rim nearest the camera goes as its angle grows.
    AroundScreen {
        /// The unit direction on the canvas that turns it forward.
        tangent: [f32; 2],
        /// Where the press was.
        from: Point,
    },
}

/// Where the ray through `at` meets the plane through `origin` normal to `axis`, as an
/// angle from `u` toward `v`.
fn angle_at(view: &CameraView, at: Point, (origin, axis, u, v): (V3, V3, V3, V3)) -> Option<f64> {
    let (start, direction) = ray(view, at)?;
    let facing = dot(direction, axis);
    if facing.abs() < 1e-9 {
        return None;
    }
    let t = dot(add(origin, start, -1.0), axis) / facing;
    if !t.is_finite() || t <= 0.0 {
        return None;
    }
    let rel = add(add(start, direction, t), origin, -1.0);
    let angle = dot(rel, v).atan2(dot(rel, u));
    angle.is_finite().then_some(angle)
}

/// The distance along the line through `origin` along unit `axis` of the point nearest
/// the ray through `at`.
fn along_at(view: &CameraView, at: Point, origin: V3, axis: V3) -> Option<f64> {
    let (start, direction) = ray(view, at)?;
    let b = dot(axis, direction);
    let denominator = 1.0 - b * b;
    if denominator < 1e-9 {
        return None;
    }
    let w = add(origin, start, -1.0);
    let t = (b * dot(direction, w) - dot(axis, w)) / denominator;
    t.is_finite().then_some(t)
}

/// Grabs `handle` of the gizmo on `frame` with a press at canvas point `at`, its arms
/// `arm` canvas pixels long.
pub fn grab(handle: Handle, frame: &Frame, view: &CameraView, at: Point, arm: f32) -> Option<Grab> {
    let origin = frame.origin;
    let (_, sight) = ray(view, at)?;
    match handle {
        Handle::Arrow(axis) => {
            let axis = frame.arrow(axis);
            let b = dot(axis, sight);
            if 1.0 - b * b > EDGE_ON * EDGE_ON
                && let Some(from) = along_at(view, at, origin, axis)
            {
                return Some(Grab::Along { origin, axis, from });
            }
            // Toward the camera is along the axis's side facing it.
            let toward = -dot(axis, view.axes()[2]).signum();
            let per_px = arm_length(frame, view, 1.0)? * toward;
            Some(Grab::AlongScreen { per_px, from: at })
        }
        Handle::Ring(axis) => {
            let axis = frame.ring(axis);
            let (u, v) = plane_basis(axis);
            if dot(axis, sight).abs() > EDGE_ON
                && let Some(last) = angle_at(view, at, (origin, axis, u, v))
            {
                return Some(Grab::Around {
                    origin,
                    axis,
                    u,
                    v,
                    last,
                    turned: 0.0,
                });
            }
            // Edge-on, the ring is a line on screen. Its rim nearest the camera moves along
            // `axis × toward the camera` as the angle grows, so a drag that way turns it.
            let length = arm_length(frame, view, arm)?;
            let rim = cross(axis, sight.map(|c| -c));
            let (a, b) = (
                project(view, origin)?,
                project(view, add(origin, rim, length))?,
            );
            let (x, y) = (b.x - a.x, b.y - a.y);
            let length = (x * x + y * y).sqrt();
            if length < 1e-6 {
                return None;
            }
            Some(Grab::AroundScreen {
                tangent: [x / length, y / length],
                from: at,
            })
        }
    }
}

/// The pointer at canvas point `at`, `scale` screen pixels per canvas pixel: how far the
/// grabbed handle has moved the item since the press, in scene pixels along its axis or
/// degrees about it. `grab` keeps a ring's angle as it goes round.
pub fn amount(grab: &mut Grab, view: &CameraView, at: Point, scale: f32) -> Option<f64> {
    match grab {
        Grab::Along { origin, axis, from } => Some(along_at(view, at, *origin, *axis)? - *from),
        Grab::AlongScreen { per_px, from } => Some(f64::from(at.y - from.y) * *per_px),
        Grab::Around {
            origin,
            axis,
            u,
            v,
            last,
            turned,
        } => {
            if let Some(angle) = angle_at(view, at, (*origin, *axis, *u, *v)) {
                let step = (angle - *last + std::f64::consts::PI).rem_euclid(std::f64::consts::TAU)
                    - std::f64::consts::PI;
                *turned += step;
                *last = angle;
            }
            Some(turned.to_degrees())
        }
        Grab::AroundScreen { tangent, from } => {
            let along = (at.x - from.x) * tangent[0] + (at.y - from.y) * tangent[1];
            Some(f64::from(along * scale * RING_DEG_PER_PX))
        }
    }
}

fn wrap(deg: f64) -> f64 {
    let d = deg.rem_euclid(360.0);
    if d > 180.0 { d - 360.0 } else { d }
}

/// `start` moved by `amount` of `handle`: slid that many scene pixels along an arrow's
/// axis, or turned that many degrees by a ring's angle (kept within ±180°). `None` when
/// the result is not a placement the engine draws, or for a turn or tilt of a billboard.
pub fn apply(handle: Handle, start: ItemGeometry, amount: f64) -> Option<ItemGeometry> {
    let mut moved = start;
    match handle {
        Handle::Arrow(axis) => {
            let at = add(origin_of(&start), scene_axis(axis), amount);
            moved.center = Vec2::new(at[0] as f32, at[1] as f32)?;
            moved.depth_px = Finite32::new(at[2] as f32)?;
        }
        Handle::Ring(Axis::X | Axis::Y) if start.billboard => return None,
        Handle::Ring(axis) => {
            let angle = match axis {
                Axis::X => &mut moved.tilt_deg,
                Axis::Y => &mut moved.turn_deg,
                Axis::Z => &mut moved.rotation_deg,
            };
            *angle = Finite32::new(wrap(f64::from(angle.get()) + amount) as f32)?;
        }
    }
    moved.check_drawable().ok()?;
    Some(moved)
}

/// `start`, an object's pose (ADR-0268), moved by `amount` of `handle` on `frame`: its
/// offset slid along an arrow's axis by that many scene pixels, in the model's pixels, or
/// its angle turned that many degrees (kept within ±180°).
pub fn apply_pose(handle: Handle, start: Pose, amount: f64, frame: &Frame) -> Pose {
    use crate::object_poses::Field;
    let value = frame.value_of(handle, amount);
    let field = match handle {
        Handle::Arrow(axis) => Field::Offset(index(axis)),
        Handle::Ring(axis) => Field::Rotation(index(axis)),
    };
    start.with(field, (f64::from(start.get(field)) + value) as f32)
}

/// The readout of a gizmo drag: the axis and how far, or how many degrees.
pub fn readout(handle: Handle, amount: f64) -> String {
    match handle {
        Handle::Arrow(axis) => format!("Move {} {:+.0} px", axis.letter(), amount),
        Handle::Ring(axis) => {
            let name = match axis {
                Axis::X => "Tilt",
                Axis::Y => "Turn",
                Axis::Z => "Roll",
            };
            format!("{name} {:+.1}°", amount)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{Canvas, FitMode, SceneCamera, Size};

    const CANVAS: Canvas = Canvas {
        width: 1920,
        height: 1080,
    };

    fn item(x: f32, y: f32, depth: f32) -> ItemGeometry {
        let mut g = ItemGeometry::try_new(
            Vec2::new(x, y).expect("finite"),
            Size::try_new(200.0, 100.0).expect("positive"),
        )
        .expect("geometry");
        g.fit_mode = FitMode::Stretch;
        g.depth_px = Finite32::new(depth).expect("finite");
        g
    }

    fn framing() -> CameraView {
        SceneCamera::framing(CANVAS).view(CANVAS).expect("valid")
    }

    fn side_view() -> CameraView {
        let mut camera = SceneCamera::framing(CANVAS);
        camera.position = Vec3::new(1700.0, 200.0, 900.0).expect("finite");
        camera.view(CANVAS).expect("valid")
    }

    fn part(gizmo: &Gizmo, handle: Handle) -> &Part {
        gizmo
            .parts
            .iter()
            .find(|p| p.handle == handle)
            .expect("drawn")
    }

    fn near(a: f64, b: f64, tolerance: f64) -> bool {
        (a - b).abs() <= tolerance
    }

    #[test]
    fn the_move_gizmo_points_along_the_scenes_axes() {
        let view = framing();
        let g = item(960.0, 540.0, 0.0);
        let gizmo = gizmo(Kind::Move, &Frame::item(&g, &view), &view, ARM_PX).expect("in front");
        assert!((gizmo.origin.x - 960.0).abs() < 0.05 && (gizmo.origin.y - 540.0).abs() < 0.05);
        let x = part(&gizmo, Handle::Arrow(Axis::X)).tip.expect("tip");
        let y = part(&gizmo, Handle::Arrow(Axis::Y)).tip.expect("tip");
        // On the canvas plane the framing camera draws scene pixels as canvas pixels.
        assert!(
            (x.x - 1050.0).abs() < 0.5 && (x.y - 540.0).abs() < 0.5,
            "{x:?}"
        );
        assert!(
            (y.x - 960.0).abs() < 0.5 && (y.y - 630.0).abs() < 0.5,
            "{y:?}"
        );
        // Z points at the camera, so its tip lands almost on the centre.
        let z = part(&gizmo, Handle::Arrow(Axis::Z)).tip.expect("tip");
        assert!(
            (z.x - 960.0).abs() < 0.5 && (z.y - 540.0).abs() < 0.5,
            "{z:?}"
        );
        let rotate =
            super::gizmo(Kind::Rotate, &Frame::item(&g, &view), &view, ARM_PX).expect("in front");
        assert_eq!(rotate.parts.len(), 3);
    }

    #[test]
    fn a_press_grabs_the_nearest_handle() {
        let view = framing();
        let g = item(960.0, 540.0, 0.0);
        let gizmo = gizmo(Kind::Move, &Frame::item(&g, &view), &view, ARM_PX).expect("in front");
        let on_x = Point {
            x: 1020.0,
            y: 543.0,
        };
        assert_eq!(
            handle_at(&gizmo, on_x, GRAB_PX),
            Some(Handle::Arrow(Axis::X))
        );
        let on_y = Point { x: 958.0, y: 600.0 };
        assert_eq!(
            handle_at(&gizmo, on_y, GRAB_PX),
            Some(Handle::Arrow(Axis::Y))
        );
        let off = Point {
            x: 1100.0,
            y: 700.0,
        };
        assert_eq!(handle_at(&gizmo, off, GRAB_PX), None);
    }

    #[test]
    fn an_arrow_drag_follows_the_pointer_along_its_axis() {
        // From the side, the x arrow drags the item so that its centre stays under the
        // pointer's projection onto the axis.
        let view = side_view();
        let g = item(900.0, 500.0, -200.0);
        // Pressed on the arrow 30 scene pixels out, dropped where 180 out is drawn.
        let on_arrow = project(&view, [930.0, 500.0, -200.0]).expect("in front");
        let mut grabbed = grab(
            Handle::Arrow(Axis::X),
            &Frame::item(&g, &view),
            &view,
            on_arrow,
            ARM_PX,
        )
        .expect("grabs");
        assert!(matches!(grabbed, Grab::Along { .. }));
        let offset = project(&view, [1080.0, 500.0, -200.0]).expect("in front");
        let moved = amount(&mut grabbed, &view, offset, 1.0).expect("moves");
        assert!(near(moved, 150.0, 0.5), "{moved}");
        let placed = apply(Handle::Arrow(Axis::X), g, moved).expect("valid");
        assert!((placed.center.x.get() - 1050.0).abs() < 0.5);
        assert_eq!(placed.center.y, g.center.y);
        assert_eq!(placed.depth_px, g.depth_px);
    }

    #[test]
    fn an_arrow_at_the_camera_drags_on_the_screen() {
        let view = framing();
        let g = item(960.0, 540.0, 0.0);
        let at = Point { x: 960.0, y: 540.0 };
        let mut grabbed = grab(
            Handle::Arrow(Axis::Z),
            &Frame::item(&g, &view),
            &view,
            at,
            ARM_PX,
        )
        .expect("grabs");
        assert!(matches!(grabbed, Grab::AlongScreen { .. }));
        // Down brings it toward the camera, as the Depth tool does.
        let down = amount(&mut grabbed, &view, Point { x: 960.0, y: 640.0 }, 1.0).expect("moves");
        assert!(down > 50.0, "{down}");
        let placed = apply(Handle::Arrow(Axis::Z), g, down).expect("valid");
        assert!(placed.depth_px.get() > 50.0);
        assert_eq!(placed.center, g.center);
    }

    #[test]
    fn a_roll_ring_facing_the_camera_turns_with_the_pointer() {
        let view = framing();
        let g = item(960.0, 540.0, 0.0);
        let right = Point {
            x: 1050.0,
            y: 540.0,
        };
        let mut grabbed = grab(
            Handle::Ring(Axis::Z),
            &Frame::item(&g, &view),
            &view,
            right,
            ARM_PX,
        )
        .expect("grabs");
        assert!(matches!(grabbed, Grab::Around { .. }));
        // A quarter round, from the right to the bottom: clockwise on a y-down canvas,
        // which is positive rotation_deg.
        let quarter = amount(
            &mut grabbed,
            &view,
            Point {
                x: 1010.0,
                y: 600.0,
            },
            1.0,
        );
        let bottom = amount(&mut grabbed, &view, Point { x: 960.0, y: 630.0 }, 1.0);
        assert!(quarter.is_some());
        let turned = bottom.expect("turns");
        assert!(near(turned, 90.0, 0.5), "{turned}");
        let placed = apply(Handle::Ring(Axis::Z), g, turned).expect("valid");
        assert!((placed.rotation_deg.get() - 90.0).abs() < 0.5);
        // Round again past the start keeps counting rather than jumping back.
        for at in [
            (870.0, 540.0),
            (960.0, 450.0),
            (1050.0, 540.0),
            (960.0, 630.0),
        ] {
            amount(&mut grabbed, &view, Point { x: at.0, y: at.1 }, 1.0);
        }
        let twice = amount(&mut grabbed, &view, Point { x: 960.0, y: 630.0 }, 1.0).expect("turns");
        assert!(near(twice, 450.0, 0.5), "{twice}");
    }

    /// Rodrigues: `p` turned by `deg` about unit `axis` through `origin`.
    fn turned(p: V3, origin: V3, axis: V3, deg: f64) -> V3 {
        let (sin, cos) = deg.to_radians().sin_cos();
        let r = add(p, origin, -1.0);
        let k = cross(axis, r);
        let along = dot(axis, r) * (1.0 - cos);
        [0, 1, 2].map(|i| origin[i] + r[i] * cos + k[i] * sin + axis[i] * along)
    }

    #[test]
    fn each_ring_turns_the_item_about_the_axis_it_is_drawn_about() {
        let mut g = item(700.0, 400.0, -150.0);
        g.rotation_deg = Finite32::new(20.0).expect("finite");
        g.turn_deg = Finite32::new(35.0).expect("finite");
        g.tilt_deg = Finite32::new(-25.0).expect("finite");
        for axis in [Axis::X, Axis::Y, Axis::Z] {
            let placed = apply(Handle::Ring(axis), g, 30.0).expect("valid");
            let about = Frame::item(&g, &framing()).ring(axis);
            for (before, after) in g.corners_in_scene().iter().zip(placed.corners_in_scene()) {
                let expected = turned(*before, origin_of(&g), about, 30.0);
                for c in 0..3 {
                    assert!(
                        near(after[c], expected[c], 0.05),
                        "{axis:?}: {after:?} vs {expected:?}"
                    );
                }
            }
        }
    }

    /// `p` turned about z, then y, then x by `deg`, as an object's pose turns it.
    fn posed(p: V3, deg: [f32; 3]) -> V3 {
        let [x, y, z] = deg.map(|d| f64::from(d).to_radians());
        let (sz, cz) = z.sin_cos();
        let p = [p[0] * cz - p[1] * sz, p[0] * sz + p[1] * cz, p[2]];
        let (sy, cy) = y.sin_cos();
        let p = [p[0] * cy + p[2] * sy, p[1], -p[0] * sy + p[2] * cy];
        let (sx, cx) = x.sin_cos();
        [p[0], p[1] * cx - p[2] * sx, p[1] * sx + p[2] * cx]
    }

    #[test]
    fn an_objects_rings_turn_it_about_the_axes_they_are_drawn_about() {
        // A model flipped across x, scaled 1.5 and turned: its axes in the scene.
        let turn = |v: V3| posed(v, [10.0, -40.0, 15.0]);
        let axes = [
            turn([-1.5, 0.0, 0.0]),
            turn([0.0, 1.5, 0.0]),
            turn([0.0, 0.0, 1.5]),
        ];
        let carry = |q: V3| [0, 1, 2].map(|r| (0..3).map(|c| axes[c][r] * q[c]).sum::<f64>());
        let start = Pose {
            offset: [0.0; 3],
            rotation: [-25.0, 35.0, 20.0],
        };
        let frame = Frame::object([0.0; 3], axes, start.rotation).expect("a frame");
        let corner = [12.0, -7.0, 5.0];
        for axis in AXES {
            let moved = apply_pose(Handle::Ring(axis), start, 30.0, &frame);
            let before = carry(posed(corner, start.rotation));
            let after = carry(posed(corner, moved.rotation));
            let expected = turned(before, [0.0; 3], frame.ring(axis), 30.0);
            for c in 0..3 {
                assert!(
                    near(after[c], expected[c], 1e-3),
                    "{axis:?}: {after:?} vs {expected:?}"
                );
            }
        }
    }

    #[test]
    fn an_objects_arrow_moves_its_offset_in_the_models_pixels() {
        let axes = [[2.0, 0.0, 0.0], [0.0, 2.0, 0.0], [0.0, 0.0, 2.0]];
        let frame = Frame::object([960.0, 540.0, 0.0], axes, [0.0; 3]).expect("a frame");
        let moved = apply_pose(Handle::Arrow(Axis::Y), Pose::default(), 100.0, &frame);
        assert_eq!(moved.offset, [0.0, 50.0, 0.0]);
        let gizmo = gizmo(Kind::Move, &frame, &framing(), ARM_PX).expect("in front");
        let y = part(&gizmo, Handle::Arrow(Axis::Y)).tip.expect("tip");
        assert!((y.y - 630.0).abs() < 0.5, "{y:?}");
    }

    #[test]
    fn a_ring_seen_edge_on_turns_along_the_screen() {
        // The tilt ring's axis is the scene's x: from straight ahead its plane is seen
        // edge-on, a vertical line through the centre.
        let view = framing();
        let g = item(960.0, 540.0, 0.0);
        let top = Point { x: 960.0, y: 450.0 };
        let mut grabbed = grab(
            Handle::Ring(Axis::X),
            &Frame::item(&g, &view),
            &view,
            top,
            ARM_PX,
        )
        .expect("grabs");
        let Grab::AroundScreen { tangent, .. } = grabbed else {
            panic!("edge-on: {grabbed:?}");
        };
        let along = Point {
            x: top.x + tangent[0] * 20.0,
            y: top.y + tangent[1] * 20.0,
        };
        let turned = amount(&mut grabbed, &view, along, 1.0).expect("turns");
        assert!(
            near(turned, 20.0 * f64::from(RING_DEG_PER_PX), 1e-3),
            "{turned}"
        );
    }

    #[test]
    fn a_billboard_has_only_its_roll_ring() {
        let view = side_view();
        let mut g = item(900.0, 500.0, 0.0);
        g.billboard = true;
        let gizmo = gizmo(Kind::Rotate, &Frame::item(&g, &view), &view, ARM_PX).expect("in front");
        let handles: Vec<Handle> = gizmo.parts.iter().map(|p| p.handle).collect();
        assert_eq!(handles, vec![Handle::Ring(Axis::Z)]);
        assert_eq!(apply(Handle::Ring(Axis::Y), g, 10.0), None);
    }

    #[test]
    fn an_item_behind_the_camera_has_no_gizmo() {
        let view = framing();
        let camera_z = SceneCamera::framing(CANVAS).position.z.get();
        let g = item(960.0, 540.0, camera_z + 100.0);
        assert_eq!(
            gizmo(Kind::Move, &Frame::item(&g, &view), &view, ARM_PX),
            None
        );
    }

    #[test]
    fn angles_stay_within_half_a_turn() {
        let g = item(960.0, 540.0, 0.0);
        let placed = apply(Handle::Ring(Axis::Y), g, 200.0).expect("valid");
        assert!((placed.turn_deg.get() + 160.0).abs() < 1e-3);
        assert_eq!(readout(Handle::Ring(Axis::Y), 12.34), "Turn +12.3°");
        assert_eq!(readout(Handle::Arrow(Axis::Z), -40.0), "Move Z -40 px");
    }
}
