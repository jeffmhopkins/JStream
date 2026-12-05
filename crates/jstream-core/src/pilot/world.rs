//! What a pilot collides with: the scene as drawn, made into simple solids.
//!
//! A scene's ground (its environment light's ground plane) is a level floor, and each
//! model the family's passes draw is an oriented box around its bounds, placed as it is
//! drawn now: through its 3D groups, with its motion. Flat items (cards, captures, text)
//! don't block, so a backdrop or a screen never walls a pilot in. A scene with no ground
//! gets a floor where the pilot started, so a pilot never falls for ever.
//!
//! The body is a column of spheres from the feet to the head. Collision is resolved by
//! pushing each sphere out of what it overlaps, a few times a step, and taking away the
//! velocity into what it was pushed off; a push upward off a surface no steeper than
//! the slope limit stands the body on it.

/// An oriented box: a centre, three unit axes and the half size along each, in scene
/// pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Solid {
    pub(crate) centre: [f64; 3],
    pub(crate) axes: [[f64; 3]; 3],
    pub(crate) half: [f64; 3],
}

/// The solids near a pilot, and its floor.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct World {
    /// The height of the scene's ground (`y`, which grows downward), if it has one.
    pub(crate) ground: Option<f64>,
    pub(crate) solids: Vec<Solid>,
}

pub(crate) fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub(crate) fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

pub(crate) fn add(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

pub(crate) fn scale(a: [f64; 3], k: f64) -> [f64; 3] {
    [a[0] * k, a[1] * k, a[2] * k]
}

pub(crate) fn length(a: [f64; 3]) -> f64 {
    dot(a, a).sqrt()
}

impl Solid {
    /// The box `map` makes of the model-space box from `min` to `max`, where `map`
    /// takes a model point to the scene. `None` for a box `map` flattens.
    pub(crate) fn of(
        min: [f32; 3],
        max: [f32; 3],
        map: impl Fn([f64; 3]) -> [f64; 3],
    ) -> Option<Self> {
        let min = min.map(f64::from);
        let max = max.map(f64::from);
        let mid = [0, 1, 2].map(|i| (min[i] + max[i]) / 2.0);
        let centre = map(mid);
        let mut axes = [[0.0; 3]; 3];
        let mut half = [0.0; 3];
        for i in 0..3 {
            let mut to = mid;
            to[i] = max[i];
            let edge = sub(map(to), centre);
            let l = length(edge);
            if !l.is_finite() {
                return None;
            }
            if l < 1e-9 {
                // A flat box on this axis: any unit axis square to the others serves,
                // with no thickness.
                axes[i] = [0.0; 3];
                half[i] = 0.0;
            } else {
                axes[i] = scale(edge, 1.0 / l);
                half[i] = l;
            }
        }
        // A box flat on two axes or more has no inside to walk into.
        if half.iter().filter(|h| **h == 0.0).count() > 1 {
            return None;
        }
        if let Some(i) = half.iter().position(|h| *h == 0.0) {
            let (a, b) = (axes[(i + 1) % 3], axes[(i + 2) % 3]);
            let n = [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ];
            let l = length(n);
            if l < 1e-9 {
                return None;
            }
            axes[i] = scale(n, 1.0 / l);
        }
        Some(Self { centre, axes, half })
    }

    /// How a sphere at `point` of radius `radius` overlaps it: the unit direction out of
    /// the box and how deep, or `None` when it doesn't.
    pub(crate) fn push(&self, point: [f64; 3], radius: f64) -> Option<([f64; 3], f64)> {
        let rel = sub(point, self.centre);
        let local = [0, 1, 2].map(|i| dot(rel, self.axes[i]));
        let clamped = [0, 1, 2].map(|i| local[i].clamp(-self.half[i], self.half[i]));
        let inside = (0..3).all(|i| local[i].abs() <= self.half[i]);
        if inside {
            // The centre is inside: out through the nearest face.
            let (axis, room) = (0..3)
                .map(|i| (i, self.half[i] - local[i].abs()))
                .min_by(|a, b| a.1.total_cmp(&b.1))?;
            let sign = if local[axis] >= 0.0 { 1.0 } else { -1.0 };
            return Some((scale(self.axes[axis], sign), room + radius));
        }
        let near = (0..3).fold(self.centre, |p, i| add(p, scale(self.axes[i], clamped[i])));
        let out = sub(point, near);
        let d = length(out);
        if d >= radius || d < 1e-12 {
            return None;
        }
        Some((scale(out, 1.0 / d), radius - d))
    }

    /// Where a line straight down from `origin` first enters it within `reach`: how far
    /// down, and the outward normal of the face it enters by. `None` when it doesn't,
    /// or `origin` is inside it.
    pub(crate) fn down_hit(&self, origin: [f64; 3], reach: f64) -> Option<(f64, [f64; 3])> {
        let rel = sub(origin, self.centre);
        let mut near = f64::NEG_INFINITY;
        let mut far = f64::INFINITY;
        let mut face = None;
        for i in 0..3 {
            let o = dot(rel, self.axes[i]);
            // The downward direction (+y) along this axis.
            let d = self.axes[i][1];
            if d.abs() < 1e-12 {
                if o.abs() > self.half[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((-self.half[i] - o) / d, (self.half[i] - o) / d);
            let (enter, leave) = (a.min(b), a.max(b));
            if enter > near {
                near = enter;
                face = Some(scale(self.axes[i], -d.signum()));
            }
            far = far.min(leave);
        }
        if near > far || near < 0.0 || near > reach {
            return None;
        }
        Some((near, face?))
    }

    /// Whether a sphere at `point` of radius `radius` could touch it: a quick test
    /// against the sphere around the box.
    pub(crate) fn near(&self, point: [f64; 3], radius: f64) -> bool {
        let reach = length(self.half) + radius;
        let rel = sub(point, self.centre);
        dot(rel, rel) <= reach * reach
    }
}
