//! What a pilot collides with: the scene as drawn.
//!
//! A scene's ground (its environment light's ground plane) is a level floor, and each
//! model the family's passes draw is its surface, placed as it is drawn now: through its
//! 3D groups, with its motion. Only the triangles near the pilot are taken, through the
//! model's bounding volume hierarchy, so a big model costs what its part around the
//! pilot costs; a walker can stand on terrain, and walk inside a room or a hangar by its
//! real walls. A rigged model collides in its rest pose. Until a model's hierarchy is
//! built (on a thread of its own, the first time it is asked) the model is an oriented
//! box around its bounds instead, except a box the pilot is inside, which it isn't pushed
//! out of. Flat items (cards, captures, text)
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
    /// The triangles of the models near the pilot, in the scene: what it walks on and
    /// into where a model's surface is known.
    pub(crate) triangles: Vec<Triangle>,
}

/// A triangle of a model's surface, its corners in the scene.
pub(crate) type Triangle = [[f64; 3]; 3];

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

/// The point of triangle `t` nearest `p` (Ericson, Real-Time Collision Detection 5.1.5).
fn nearest_on(t: &Triangle, p: [f64; 3]) -> [f64; 3] {
    let [a, b, c] = *t;
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        return add(a, scale(ab, d1 / (d1 - d3)));
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        return add(a, scale(ac, d2 / (d2 - d6)));
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        return add(b, scale(sub(c, b), (d4 - d3) / ((d4 - d3) + (d5 - d6))));
    }
    let denom = va + vb + vc;
    if denom.abs() < 1e-18 {
        return a;
    }
    let (v, w) = (vb / denom, vc / denom);
    add(a, add(scale(ab, v), scale(ac, w)))
}

/// How a sphere at `point` of radius `radius` overlaps triangle `t`: the unit direction
/// from the triangle to the sphere's centre, either side of it, and how deep. `None`
/// when it doesn't, or the centre lies on the triangle.
pub(crate) fn triangle_push(t: &Triangle, point: [f64; 3], radius: f64) -> Option<([f64; 3], f64)> {
    let out = sub(point, nearest_on(t, point));
    let d = length(out);
    if d >= radius || d < 1e-9 {
        return None;
    }
    Some((scale(out, 1.0 / d), radius - d))
}

/// Where a line straight down from `origin` first meets triangle `t`, from either side,
/// within `reach`: how far down, and the triangle's normal turned to face up. `None`
/// when it doesn't.
pub(crate) fn triangle_down_hit(
    t: &Triangle,
    origin: [f64; 3],
    reach: f64,
) -> Option<(f64, [f64; 3])> {
    let [a, b, c] = *t;
    let (e1, e2) = (sub(b, a), sub(c, a));
    let dir = [0.0, 1.0, 0.0];
    let p = cross(dir, e2);
    let det = dot(e1, p);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(origin, a);
    let u = dot(s, p) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = cross(s, e1);
    let v = dot(dir, q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let along = dot(e2, q) * inv;
    if !(0.0..=reach).contains(&along) {
        return None;
    }
    let n = cross(e1, e2);
    let len = length(n);
    if len < 1e-12 {
        return None;
    }
    // Up is -y: the normal that faces the line coming down.
    let n = scale(n, if n[1] > 0.0 { -1.0 } else { 1.0 } / len);
    Some((along, n))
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

    /// How far along the ray from `origin` in the unit direction `dir` it first meets
    /// the box, within `reach`: 0 from inside it. `None` when it doesn't.
    pub(crate) fn ray_enter(&self, origin: [f64; 3], dir: [f64; 3], reach: f64) -> Option<f64> {
        let rel = sub(origin, self.centre);
        let (mut near, mut far) = (0.0f64, reach);
        for i in 0..3 {
            let o = dot(rel, self.axes[i]);
            let d = dot(dir, self.axes[i]);
            if d.abs() < 1e-12 {
                if o.abs() > self.half[i] {
                    return None;
                }
                continue;
            }
            let (a, b) = ((-self.half[i] - o) / d, (self.half[i] - o) / d);
            near = near.max(a.min(b));
            far = far.min(a.max(b));
            if near > far {
                return None;
            }
        }
        Some(near)
    }

    /// Whether it could reach into the box `min`..`max`: a quick test of the box
    /// around it.
    pub(crate) fn overlaps(&self, (min, max): ([f64; 3], [f64; 3])) -> bool {
        (0..3).all(|i| {
            let extent: f64 = (0..3).map(|k| (self.axes[k][i] * self.half[k]).abs()).sum();
            self.centre[i] - extent <= max[i] && self.centre[i] + extent >= min[i]
        })
    }

    /// Whether a sphere at `point` of radius `radius` could touch it: a quick test
    /// against the sphere around the box.
    pub(crate) fn near(&self, point: [f64; 3], radius: f64) -> bool {
        let reach = length(self.half) + radius;
        let rel = sub(point, self.centre);
        dot(rel, rel) <= reach * reach
    }
}
