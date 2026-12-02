//! A model's rig (ADR-0151 decision 7): its node tree, its skins' joints and its
//! animation clips, which pose it at a time.
//!
//! A rigged model's vertices are in bind space: a vertex names up to four palette slots
//! with weights, and the renderer places it at the weighted sum of those slots' matrices
//! times its position. A slot is a node's world matrix, times a skin joint's inverse
//! bind matrix for a skinned mesh. [`Rig::pose`] works the palette out for a clip at a
//! time, and [`Rig::rest`] for the rest pose, which is what a model's bounds are taken in.
//! Both are in the scene's axes (x right, y down, z toward the viewer): the rig is kept
//! in glTF's (y up), and each slot's matrix is turned by the flip on both sides.
//!
//! A rig may also hold morph weights a clip moves (ADR-0278): each [`MorphWeights`] is
//! one node's weights, which its primitives' morph targets are blended by. The palette
//! holds them after its slots, sixteen to a matrix, in order ([`Rig::weight_base`] is
//! where the first is, counted in floats from the palette's start).

use thiserror::Error;

/// A column-major 4x4 matrix, as glTF stores them and the GPU reads them.
pub type Mat4 = [f32; 16];

/// The most joints a skin may have (ADR-0151 decision 7).
pub const MAX_JOINTS: usize = 256;
/// The most slots a palette may have: every mesh node's, and every skin's joints.
pub const MAX_SLOTS: usize = 4096;
/// The most nodes a rig may have.
pub const MAX_NODES: usize = 4096;
/// The most keyframe values a rig's clips may hold in all.
pub const MAX_KEY_VALUES: usize = 16 * 1024 * 1024;
/// The most morph targets one node's animated weights may move (ADR-0278).
pub const MAX_MORPH_TARGETS: usize = 64;
/// The most morph weights a rig may hold in all.
pub const MAX_MORPH_WEIGHTS: usize = 16 * 1024;

/// Why a rig can't be built.
#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum RigError {
    /// A node's parent comes after it, or doesn't exist.
    #[error("node {node} has parent {parent}, which isn't before it")]
    Parent {
        /// The node.
        node: usize,
        /// Its parent.
        parent: usize,
    },
    /// A slot or channel names a node the rig doesn't have.
    #[error("{what} names node {node} of {nodes}")]
    Node {
        /// What names it.
        what: &'static str,
        /// The node.
        node: usize,
        /// How many nodes the rig has.
        nodes: usize,
    },
    /// A channel's keyframes don't match its times, or its times aren't ascending and
    /// finite.
    #[error("channel {channel} of clip `{clip}` has keyframes that don't match its times")]
    Keys {
        /// The clip.
        clip: String,
        /// The channel.
        channel: usize,
    },
    /// A weights channel moves a node with no morph weights, or a node has two sets.
    #[error("{what} node {node}'s morph weights")]
    Weights {
        /// What is wrong.
        what: &'static str,
        /// The node.
        node: usize,
    },
    /// The rig is past one of its caps.
    #[error("the rig has {got} {what}, more than the {limit} a rig may have")]
    TooLarge {
        /// What is counted.
        what: &'static str,
        /// How many it has.
        got: usize,
        /// The cap.
        limit: usize,
    },
}

/// A node's own transform when no clip moves it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rest {
    /// A matrix, which no clip moves (glTF's rule).
    Matrix([f64; 16]),
    /// A translation, a unit quaternion rotation (x, y, z, w) and a scale.
    Trs {
        /// Translation.
        translation: [f64; 3],
        /// Rotation.
        rotation: [f64; 4],
        /// Scale.
        scale: [f64; 3],
    },
}

/// One node of the tree, in glTF's axes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RigNode {
    /// Its parent, which comes before it, or `None` for a root.
    pub parent: Option<usize>,
    /// Its own transform at rest.
    pub rest: Rest,
}

/// One palette slot: a node's world matrix, times an inverse bind matrix (the identity
/// for a mesh node's own slot).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Slot {
    /// The node.
    pub node: usize,
    /// The inverse bind matrix, column-major.
    pub inverse_bind: [f64; 16],
}

/// What a channel moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// The node's translation (3 values a key).
    Translation,
    /// Its rotation (a quaternion, 4 values a key).
    Rotation,
    /// Its scale (3 values a key).
    Scale,
    /// Its morph weights (ADR-0278): as many values a key as its [`MorphWeights`] has.
    Weights,
}

/// One node's morph weights, which its primitives' targets are blended by (ADR-0278).
#[derive(Clone, Debug, PartialEq)]
pub struct MorphWeights {
    /// The node.
    pub node: usize,
    /// Each weight when no clip moves it: the node's own, else its mesh's.
    pub rest: Vec<f32>,
}

/// How a channel goes from one key to the next (glTF's sampler interpolation).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interpolation {
    /// Holds each key until the next.
    Step,
    /// Straight between keys; a rotation is slerped.
    Linear,
    /// A cubic Hermite spline: each key holds an in-tangent, a value and an
    /// out-tangent.
    CubicSpline,
}

/// One animated property of one node.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    /// The node it moves.
    pub node: usize,
    /// What it moves.
    pub path: Path,
    /// How it interpolates.
    pub interpolation: Interpolation,
    /// Key times in seconds, ascending.
    pub times: Vec<f32>,
    /// The keys' values: the path's width each, or three times that for a cubic spline.
    pub values: Vec<f32>,
}

/// A named animation.
#[derive(Clone, Debug, PartialEq)]
pub struct Clip {
    /// Its name, which the `animation` setting picks it by.
    pub name: String,
    /// Its channels.
    pub channels: Vec<Channel>,
    /// Its length in seconds: its last key.
    pub duration: f64,
}

/// A checked rig.
#[derive(Clone, Debug, PartialEq)]
pub struct Rig {
    nodes: Vec<RigNode>,
    slots: Vec<Slot>,
    clips: Vec<Clip>,
    morphs: Vec<MorphWeights>,
    /// Where each of `morphs` starts among all the weights.
    morph_at: Vec<usize>,
}

impl Rig {
    /// Checks and builds a rig. Every clip's duration is set from its last key.
    ///
    /// # Errors
    /// A [`RigError`] naming the first problem: a parent that isn't before its child, a
    /// node out of range, keys that don't match their times, or a cap.
    pub fn new(nodes: Vec<RigNode>, slots: Vec<Slot>, clips: Vec<Clip>) -> Result<Self, RigError> {
        Self::with_morphs(nodes, slots, Vec::new(), clips)
    }

    /// [`Self::new`] with morph weights a clip's [`Path::Weights`] channels move
    /// (ADR-0278): at most one set a node, each of at most [`MAX_MORPH_TARGETS`] finite
    /// weights, and a weights channel only on a node with a set.
    ///
    /// # Errors
    /// What [`Self::new`] refuses, and a [`RigError::Weights`] for a set or channel that
    /// doesn't fit.
    pub fn with_morphs(
        nodes: Vec<RigNode>,
        slots: Vec<Slot>,
        morphs: Vec<MorphWeights>,
        mut clips: Vec<Clip>,
    ) -> Result<Self, RigError> {
        let large = |what, got, limit| RigError::TooLarge { what, got, limit };
        if nodes.len() > MAX_NODES {
            return Err(large("nodes", nodes.len(), MAX_NODES));
        }
        if slots.len() > MAX_SLOTS {
            return Err(large("palette slots", slots.len(), MAX_SLOTS));
        }
        for (node, n) in nodes.iter().enumerate() {
            if let Some(parent) = n.parent
                && parent >= node
            {
                return Err(RigError::Parent { node, parent });
            }
        }
        let in_range = |what, node: usize| {
            if node < nodes.len() {
                Ok(())
            } else {
                Err(RigError::Node {
                    what,
                    node,
                    nodes: nodes.len(),
                })
            }
        };
        for slot in &slots {
            in_range("a palette slot", slot.node)?;
        }
        let mut morph_at = Vec::with_capacity(morphs.len());
        let mut weights = 0usize;
        for (i, m) in morphs.iter().enumerate() {
            in_range("morph weights", m.node)?;
            if morphs[..i].iter().any(|o| o.node == m.node) {
                return Err(RigError::Weights {
                    what: "a second set of",
                    node: m.node,
                });
            }
            if m.rest.len() > MAX_MORPH_TARGETS {
                return Err(large(
                    "morph targets on a node",
                    m.rest.len(),
                    MAX_MORPH_TARGETS,
                ));
            }
            if m.rest.iter().any(|w| !w.is_finite()) {
                return Err(RigError::Weights {
                    what: "a weight that isn't finite in",
                    node: m.node,
                });
            }
            morph_at.push(weights);
            weights += m.rest.len();
        }
        if weights > MAX_MORPH_WEIGHTS {
            return Err(large("morph weights", weights, MAX_MORPH_WEIGHTS));
        }
        let mut values = 0usize;
        for clip in &mut clips {
            let mut duration = 0.0f64;
            for (channel, c) in clip.channels.iter().enumerate() {
                in_range("a channel", c.node)?;
                let width = match c.path {
                    Path::Weights => morphs
                        .iter()
                        .find(|m| m.node == c.node)
                        .map(|m| m.rest.len())
                        .ok_or(RigError::Weights {
                            what: "a weights channel moves no",
                            node: c.node,
                        })?,
                    path => path_width(path),
                };
                let per_key = width
                    * if c.interpolation == Interpolation::CubicSpline {
                        3
                    } else {
                        1
                    };
                let ascending = c.times.windows(2).all(|w| w[0] <= w[1]);
                let finite = c.times.iter().chain(&c.values).all(|v| v.is_finite());
                if c.times.is_empty()
                    || width == 0
                    || c.values.len() != c.times.len() * per_key
                    || !ascending
                    || !finite
                {
                    return Err(RigError::Keys {
                        clip: clip.name.clone(),
                        channel,
                    });
                }
                values = values.saturating_add(c.values.len() + c.times.len());
                duration = duration.max(f64::from(*c.times.last().unwrap_or(&0.0)));
            }
            clip.duration = duration;
        }
        if values > MAX_KEY_VALUES {
            return Err(large("keyframe values", values, MAX_KEY_VALUES));
        }
        Ok(Self {
            nodes,
            slots,
            clips,
            morphs,
            morph_at,
        })
    }

    /// How many palette slots it has: the matrices that place vertices, which the
    /// palette's morph weights follow.
    pub fn slots(&self) -> usize {
        self.slots.len()
    }

    /// The length of [`Self::rest`] and [`Self::pose`]: its slots, then its morph
    /// weights sixteen to a matrix.
    pub fn palette_len(&self) -> usize {
        self.slots.len() + self.weight_count().div_ceil(16)
    }

    /// Its morph weights in all.
    pub fn weight_count(&self) -> usize {
        self.morphs.iter().map(|m| m.rest.len()).sum()
    }

    /// Where the weights of morph set `set` (its index among those the rig was built
    /// with) start in a palette, counted in floats from its start: the slots' sixteen
    /// floats each come first. `None` for a set it doesn't have.
    pub fn weight_base(&self, set: usize) -> Option<usize> {
        self.morph_at.get(set).map(|at| self.slots.len() * 16 + at)
    }

    /// Its morph weight sets.
    pub fn morphs(&self) -> &[MorphWeights] {
        &self.morphs
    }

    /// Its clips.
    pub fn clips(&self) -> &[Clip] {
        &self.clips
    }

    /// The clip named `name`.
    pub fn clip(&self, name: &str) -> Option<usize> {
        self.clips.iter().position(|c| c.name == name)
    }

    /// The palette at rest.
    pub fn rest(&self) -> Vec<Mat4> {
        let mut out = Vec::new();
        self.rest_into(&mut Posing::default(), &mut out);
        out
    }

    /// The palette for clip `clip` at `seconds` into it, which the caller has looped or
    /// held: a time before the first key takes the first, one after the last the last.
    /// A clip out of range poses the rest.
    pub fn pose(&self, clip: usize, seconds: f64) -> Vec<Mat4> {
        let mut out = Vec::new();
        self.pose_into(clip, seconds, &mut Posing::default(), &mut out);
        out
    }

    /// [`Self::pose`] into `out`, working in `posing`: kept from one pose to the next,
    /// the two allocate nothing once they have grown to the rig (#2054).
    pub fn pose_into(&self, clip: usize, seconds: f64, posing: &mut Posing, out: &mut Vec<Mat4>) {
        let Some(clip) = self.clips.get(clip) else {
            return self.rest_into(posing, out);
        };
        let Posing {
            trs,
            locals,
            weights,
            values,
            ..
        } = posing;
        trs.clear();
        trs.extend(self.nodes.iter().map(|n| match n.rest {
            Rest::Matrix(_) => None,
            Rest::Trs {
                translation,
                rotation,
                scale,
            } => Some(Trs {
                translation,
                rotation,
                scale,
            }),
        }));
        weights.clear();
        weights.extend(self.morphs.iter().flat_map(|m| m.rest.iter().copied()));
        for c in &clip.channels {
            if c.path == Path::Weights {
                // Checked at build: every weights channel's node has a set.
                if let Some(set) = self.morphs.iter().position(|m| m.node == c.node) {
                    let (at, width) = (self.morph_at[set], self.morphs[set].rest.len());
                    values.clear();
                    values.resize(width, 0.0);
                    sample(c, seconds, values);
                    for (w, v) in weights[at..at + width].iter_mut().zip(values.iter()) {
                        *w = *v as f32;
                    }
                }
                continue;
            }
            let Some(Some(node)) = trs.get_mut(c.node) else {
                continue;
            };
            let mut value = [0.0; 4];
            sample(c, seconds, &mut value[..path_width(c.path)]);
            match c.path {
                Path::Translation => node.translation = [value[0], value[1], value[2]],
                Path::Rotation => node.rotation = unit(value),
                Path::Scale => node.scale = [value[0], value[1], value[2]],
                Path::Weights => {}
            }
        }
        locals.clear();
        locals.extend(self.nodes.iter().zip(trs.iter()).map(|(n, t)| match t {
            Some(t) => compose(t.translation, t.rotation, t.scale),
            None => rest_local(&n.rest),
        }));
        self.palette(posing, out);
    }

    /// [`Self::rest`] into `out`, working in `posing`.
    fn rest_into(&self, posing: &mut Posing, out: &mut Vec<Mat4>) {
        posing.locals.clear();
        posing
            .locals
            .extend(self.nodes.iter().map(|n| rest_local(&n.rest)));
        posing.weights.clear();
        posing
            .weights
            .extend(self.morphs.iter().flat_map(|m| m.rest.iter().copied()));
        self.palette(posing, out);
    }

    /// The palette of `posing`'s node locals and morph weights, into `out`.
    fn palette(&self, posing: &mut Posing, out: &mut Vec<Mat4>) {
        let Posing {
            locals,
            worlds,
            weights,
            ..
        } = posing;
        worlds.clear();
        for (n, local) in self.nodes.iter().zip(locals.iter()) {
            let world = match n.parent {
                Some(parent) => multiply(&worlds[parent], local),
                None => *local,
            };
            worlds.push(world);
        }
        out.clear();
        out.extend(self.slots.iter().map(|s| {
            let m = multiply(&worlds[s.node], &s.inverse_bind);
            // y up to y down on both sides: negate row 1 and column 1.
            std::array::from_fn(|i| {
                let (c, r) = (i / 4, i % 4);
                let sign = if (c == 1) != (r == 1) { -1.0 } else { 1.0 };
                (m[i] * sign) as f32
            })
        }));
        for chunk in weights.chunks(16) {
            let mut m = [0.0f32; 16];
            m[..chunk.len()].copy_from_slice(chunk);
            out.push(m);
        }
    }
}

/// What [`Rig::pose_into`] works in: each node's transform and matrices, and the morph
/// weights, kept by whoever poses a rig frame after frame so a pose allocates nothing
/// once they have grown to it (#2054).
#[derive(Clone, Debug, Default)]
pub struct Posing {
    trs: Vec<Option<Trs>>,
    locals: Vec<[f64; 16]>,
    worlds: Vec<[f64; 16]>,
    weights: Vec<f32>,
    /// One weights channel's values.
    values: Vec<f64>,
}

/// The weight at float `index` of `palette` (ADR-0278), as [`Rig::weight_base`] counts
/// them: 0 past its end.
pub fn weight(palette: &[Mat4], index: usize) -> f32 {
    palette.get(index / 16).map_or(0.0, |m| m[index % 16])
}

fn path_width(path: Path) -> usize {
    match path {
        Path::Rotation => 4,
        Path::Translation | Path::Scale => 3,
        // A weights channel's width is its node's set's, which the rig knows.
        Path::Weights => 0,
    }
}

/// Where a vertex stands under `palette`: the weighted sum of its slots' matrices times
/// its position, or the position itself with no weight.
pub fn skin(palette: &[Mat4], joints: [u16; 4], weights: [f32; 4], p: [f32; 3]) -> [f32; 3] {
    if weights.iter().all(|&w| w == 0.0) {
        return p;
    }
    let mut out = [0.0f32; 3];
    for (j, w) in joints.into_iter().zip(weights) {
        if w == 0.0 {
            continue;
        }
        let Some(m) = palette.get(usize::from(j)) else {
            continue;
        };
        for (r, o) in out.iter_mut().enumerate() {
            *o += w * (m[r] * p[0] + m[4 + r] * p[1] + m[8 + r] * p[2] + m[12 + r]);
        }
    }
    out
}

#[derive(Clone, Copy, Debug)]
struct Trs {
    translation: [f64; 3],
    rotation: [f64; 4],
    scale: [f64; 3],
}

fn rest_local(rest: &Rest) -> [f64; 16] {
    match *rest {
        Rest::Matrix(m) => m,
        Rest::Trs {
            translation,
            rotation,
            scale,
        } => compose(translation, rotation, scale),
    }
}

/// T × R × S, column-major.
pub fn compose(t: [f64; 3], q: [f64; 4], s: [f64; 3]) -> [f64; 16] {
    let [x, y, z, w] = q;
    let r = [
        1.0 - 2.0 * (y * y + z * z),
        2.0 * (x * y + z * w),
        2.0 * (x * z - y * w),
        2.0 * (x * y - z * w),
        1.0 - 2.0 * (x * x + z * z),
        2.0 * (y * z + x * w),
        2.0 * (x * z + y * w),
        2.0 * (y * z - x * w),
        1.0 - 2.0 * (x * x + y * y),
    ];
    [
        r[0] * s[0],
        r[1] * s[0],
        r[2] * s[0],
        0.0,
        r[3] * s[1],
        r[4] * s[1],
        r[5] * s[1],
        0.0,
        r[6] * s[2],
        r[7] * s[2],
        r[8] * s[2],
        0.0,
        t[0],
        t[1],
        t[2],
        1.0,
    ]
}

/// `a × b`, column-major.
pub fn multiply(a: &[f64; 16], b: &[f64; 16]) -> [f64; 16] {
    std::array::from_fn(|i| {
        let (c, r) = (i / 4, i % 4);
        (0..4).map(|k| a[k * 4 + r] * b[c * 4 + k]).sum()
    })
}

fn unit(q: [f64; 4]) -> [f64; 4] {
    let length = q.iter().map(|c| c * c).sum::<f64>().sqrt();
    if length < 1e-12 || !length.is_finite() {
        return [0.0, 0.0, 0.0, 1.0];
    }
    q.map(|c| c / length)
}

/// A channel's value at `t` seconds, as `f64`s, into `out`: as many as a key holds.
fn sample(c: &Channel, t: f64, out: &mut [f64]) {
    let width = out.len();
    let cubic = c.interpolation == Interpolation::CubicSpline;
    // Float `i` of part `p` of key `k`; a cubic spline's key holds three parts, else one.
    let part = |k: usize, p: usize, i: usize| -> f64 {
        let at = if cubic {
            k * 3 * width + p * width
        } else {
            k * width
        };
        f64::from(c.values[at + i])
    };
    // Float `i` of key `k`'s value: the middle of its three parts for a cubic spline.
    let value = |k: usize, i: usize| part(k, usize::from(cubic), i);
    let held = |k: usize, out: &mut [f64]| {
        for (i, o) in out.iter_mut().enumerate() {
            *o = value(k, i);
        }
    };
    let last = c.times.len() - 1;
    let first_time = f64::from(c.times[0]);
    if t <= first_time || last == 0 {
        return held(0, out);
    }
    if t >= f64::from(c.times[last]) {
        return held(last, out);
    }
    // The key at or before `t`: the last whose time isn't past it.
    let k = c
        .times
        .partition_point(|&k| f64::from(k) <= t)
        .saturating_sub(1)
        .min(last - 1);
    let (t0, t1) = (f64::from(c.times[k]), f64::from(c.times[k + 1]));
    let span = t1 - t0;
    let s = if span > 0.0 { (t - t0) / span } else { 0.0 };
    let rotation = c.path == Path::Rotation && width == 4;
    match c.interpolation {
        Interpolation::Step => held(k, out),
        Interpolation::Linear if rotation => {
            let q = slerp(
                std::array::from_fn(|i| value(k, i)),
                std::array::from_fn(|i| value(k + 1, i)),
                s,
            );
            out.copy_from_slice(&q);
        }
        Interpolation::Linear => {
            for (i, o) in out.iter_mut().enumerate() {
                let (a, b) = (value(k, i), value(k + 1, i));
                *o = a + (b - a) * s;
            }
        }
        Interpolation::CubicSpline => {
            let (s2, s3) = (s * s, s * s * s);
            let h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
            let h10 = s3 - 2.0 * s2 + s;
            let h01 = -2.0 * s3 + 3.0 * s2;
            let h11 = s3 - s2;
            for (i, o) in out.iter_mut().enumerate() {
                let (v0, out0) = (part(k, 1, i), part(k, 2, i));
                let (in1, v1) = (part(k + 1, 0, i), part(k + 1, 1, i));
                *o = h00 * v0 + h10 * span * out0 + h01 * v1 + h11 * span * in1;
            }
            if rotation {
                let q = unit([out[0], out[1], out[2], out[3]]);
                out.copy_from_slice(&q);
            }
        }
    }
}

/// Spherical interpolation between two unit quaternions, the short way round.
fn slerp(a: [f64; 4], b: [f64; 4], s: f64) -> [f64; 4] {
    let a = unit(a);
    let mut b = unit(b);
    let mut dot: f64 = (0..4).map(|i| a[i] * b[i]).sum();
    if dot < 0.0 {
        b = b.map(|c| -c);
        dot = -dot;
    }
    if dot > 0.9995 {
        return unit(std::array::from_fn(|i| a[i] + (b[i] - a[i]) * s));
    }
    let theta = dot.clamp(-1.0, 1.0).acos();
    let sin = theta.sin();
    let (wa, wb) = (((1.0 - s) * theta).sin() / sin, (s * theta).sin() / sin);
    std::array::from_fn(|i| a[i] * wa + b[i] * wb)
}

#[cfg(test)]
mod tests;
