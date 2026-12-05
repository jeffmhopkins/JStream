//! Motion modifiers: continuous changes to an item's properties, evaluated as pure
//! functions of the animation time, never stored. An audio modifier also reads an envelope
//! level the evaluator hands in.

use crate::audio::Audio;
use crate::midi::Midi;

/// The most modifiers one item holds.
pub const MAX_MODIFIERS: usize = 32;

/// The property a modifier changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Property {
    /// Horizontal position, in canvas pixels, added.
    X,
    /// Vertical position, in canvas pixels, added.
    Y,
    /// Size about the item's centre: the value `v` multiplies it by `1 + v`.
    Scale,
    /// In-plane rotation, in degrees, added.
    Rotation,
    /// The 3D tilt about the horizontal axis, in degrees, added.
    Tilt,
    /// The 3D turn about the vertical axis, in degrees, added.
    Turn,
    /// The 3D offset along the viewing axis (the wire's `depth_px`), in pixels toward the
    /// viewer, added.
    Depth,
    /// Opacity: the value `v` multiplies it by `1 + v`, clamped to `0..=1` after.
    Opacity,
    /// Source pixels cut off the left edge, added.
    CropLeft,
    /// Source pixels cut off the top edge, added.
    CropTop,
    /// Source pixels cut off the right edge, added.
    CropRight,
    /// Source pixels cut off the bottom edge, added.
    CropBottom,
    /// The box's width alone about its centre: the value `v` multiplies it by `1 + v`.
    Width,
    /// The box's height alone about its centre, as [`Property::Width`].
    Height,
    /// The 3D viewing distance (the wire's `perspective_px`), in pixels, added and kept at
    /// 1 px or more ([`Offsets::perspective_of`]).
    Perspective,
    /// Distance along the item's heading, in pixels, added: where its turn, tilt and
    /// rotation point its front, into the scene when they are all 0. It moves the centre
    /// and depth together, after the angles have their offsets ([`Offsets::heading_of`]).
    Forward,
}

impl Property {
    /// Every property, in wire order.
    pub const ALL: [Property; 16] = [
        Property::X,
        Property::Y,
        Property::Scale,
        Property::Rotation,
        Property::Tilt,
        Property::Turn,
        Property::Depth,
        Property::Opacity,
        Property::CropLeft,
        Property::CropTop,
        Property::CropRight,
        Property::CropBottom,
        Property::Width,
        Property::Height,
        Property::Perspective,
        Property::Forward,
    ];

    /// Its wire name.
    pub fn as_str(self) -> &'static str {
        match self {
            Property::X => "x",
            Property::Y => "y",
            Property::Scale => "scale",
            Property::Rotation => "rotation",
            Property::Tilt => "tilt",
            Property::Turn => "turn",
            Property::Depth => "depth",
            Property::Opacity => "opacity",
            Property::CropLeft => "crop_left",
            Property::CropTop => "crop_top",
            Property::CropRight => "crop_right",
            Property::CropBottom => "crop_bottom",
            Property::Width => "width",
            Property::Height => "height",
            Property::Perspective => "perspective",
            Property::Forward => "forward",
        }
    }

    /// The property with wire name `name`.
    pub fn parse(name: &str) -> Option<Property> {
        Property::ALL.into_iter().find(|p| p.as_str() == name)
    }
}

/// The waveform of an [`Kind::Oscillate`] modifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Shape {
    /// A sine: starts at 0 rising.
    Sine,
    /// A triangle: starts at 0 rising, linear between -1 and 1.
    Triangle,
    /// A square: 1 for the first half of each period, -1 for the second.
    Square,
    /// A sawtooth: rises linearly from -1 to 1 over each period, then jumps back.
    Saw,
}

impl Shape {
    /// The waveform's value in `-1..=1` at `cycle`, the fraction of a period in `0..1`.
    fn at(self, cycle: f64) -> f64 {
        match self {
            Shape::Sine => (cycle * std::f64::consts::TAU).sin(),
            Shape::Triangle => {
                // 0 → 0, 0.25 → 1, 0.75 → -1, 1 → 0.
                let c = (cycle + 0.25).rem_euclid(1.0);
                1.0 - 4.0 * (c - 0.5).abs()
            }
            Shape::Square => {
                if cycle < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            Shape::Saw => 2.0 * cycle - 1.0,
        }
    }
}

/// What a modifier does, with its parameters. More kinds may follow, so code outside this
/// crate matches it with a wildcard arm.
#[derive(Clone, Copy, Debug, PartialEq)]
#[non_exhaustive]
pub enum Kind {
    /// Smooth seeded noise within `-amplitude..=amplitude`. The same seed gives the same
    /// motion on every machine. Each further octave adds detail at twice the frequency
    /// and half the amplitude, and the sum is scaled back to stay within the amplitude.
    Wiggle {
        /// The largest value it reaches.
        amplitude: f64,
        /// About how many turns of direction a second, for the first octave.
        frequency_hz: f64,
        /// Picks the noise.
        seed: u32,
        /// How many octaves, `1..=4`.
        octaves: u8,
    },
    /// A periodic wave within `-amplitude..=amplitude`.
    Oscillate {
        /// Its waveform.
        shape: Shape,
        /// The largest value it reaches.
        amplitude: f64,
        /// One period, in milliseconds.
        period_ms: f64,
        /// Its offset into the period, as a fraction in `0..1`.
        phase: f64,
    },
    /// A constant rate per second, wrapping into `0..wrap` when `wrap` is set.
    Drift {
        /// Units per second, of either sign.
        rate_per_s: f64,
        /// Where it wraps back to 0, if it does.
        wrap: Option<f64>,
    },
    /// A one-shot decaying shake: `amplitude · e^(−decay_per_s·t) · sin(2π·frequency_hz·t)`
    /// for `t` in `0..duration_ms`, and 0 outside it. Usually on the [`Clock::Triggered`]
    /// clock, so an action fires it (#1107).
    Impulse {
        /// Its size at the start of the envelope.
        amplitude: f64,
        /// How many times a second it swings.
        frequency_hz: f64,
        /// How fast it dies away, per second: 0 keeps its size to the end.
        decay_per_s: f64,
        /// How long it lasts, in milliseconds.
        duration_ms: f64,
    },
    /// Follows a measure of a bus or a source, through an [`Envelope`](crate::Envelope) the
    /// evaluator keeps per item and modifier. What it hears is named beside the modifier,
    /// outside this crate.
    Audio(Audio),
    /// Follows a MIDI controller, through a [`Smoothing`](crate::Smoothing) the evaluator
    /// keeps per item and modifier. Which controller it follows is named beside the
    /// modifier, outside this crate. A `data` modifier is one too: what it follows is a
    /// field of live data, read as `0..=1` outside this crate.
    Midi(Midi),
}

/// Where a modifier's time starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Clock {
    /// The animation time: every item with the same parameters moves in step.
    #[default]
    Engine,
    /// From when the item was last shown on program, so it starts fresh each time.
    Shown,
    /// From when an action last fired this modifier (#1107). Before it is ever fired,
    /// the modifier contributes nothing.
    Triggered,
}

/// One motion modifier on an item.
#[derive(Clone, Debug, PartialEq)]
pub struct Modifier {
    /// Unique within the item's list.
    pub id: String,
    /// What it changes.
    pub property: Property,
    /// What it does.
    pub kind: Kind,
    /// Where its time starts.
    pub clock: Clock,
    /// Whether it applies. A disabled modifier contributes nothing.
    pub enabled: bool,
    /// Whether its value replaces the property's own rather than adding to it: see
    /// [`Offsets::set`].
    pub replace: bool,
}

/// Why a modifier, or an item's list of them, is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum InvalidModifier {
    /// The list holds more than [`MAX_MODIFIERS`].
    TooMany,
    /// Two modifiers share this ID.
    DuplicateId(String),
    /// A modifier's ID is empty.
    EmptyId,
    /// The parameter, by wire name, of the modifier with this ID is out of range or
    /// not finite.
    Parameter {
        /// The modifier.
        id: String,
        /// The parameter's wire name.
        param: &'static str,
    },
}

/// The largest amplitude or wrap any modifier may have, in its property's unit.
const MAX_MAGNITUDE: f64 = 100_000.0;
/// The highest wiggle frequency, in hertz.
const MAX_FREQUENCY_HZ: f64 = 60.0;
/// The fastest impulse decay, per second.
const MAX_DECAY_PER_S: f64 = 1000.0;
/// The longest oscillator period, in milliseconds: one hour.
const MAX_PERIOD_MS: f64 = 3_600_000.0;

impl Modifier {
    /// The first parameter that is out of range, by wire name, or `None` when all are
    /// valid.
    pub fn problem(&self) -> Option<&'static str> {
        let magnitude = |v: f64| v.is_finite() && (0.0..=MAX_MAGNITUDE).contains(&v);
        match self.kind {
            Kind::Wiggle {
                amplitude,
                frequency_hz,
                octaves,
                ..
            } => {
                if !magnitude(amplitude) {
                    Some("amplitude")
                } else if !(frequency_hz.is_finite()
                    && frequency_hz > 0.0
                    && frequency_hz <= MAX_FREQUENCY_HZ)
                {
                    Some("frequency_hz")
                } else if !(1..=4).contains(&octaves) {
                    Some("octaves")
                } else {
                    None
                }
            }
            Kind::Oscillate {
                amplitude,
                period_ms,
                phase,
                ..
            } => {
                if !magnitude(amplitude) {
                    Some("amplitude")
                } else if !((1.0..=MAX_PERIOD_MS).contains(&period_ms)) {
                    Some("period_ms")
                } else if !(phase.is_finite() && (0.0..1.0).contains(&phase)) {
                    Some("phase")
                } else {
                    None
                }
            }
            Kind::Audio(audio) => audio.problem(MAX_MAGNITUDE),
            Kind::Midi(midi) => midi.problem(MAX_MAGNITUDE),
            Kind::Drift { rate_per_s, wrap } => {
                if !(rate_per_s.is_finite() && rate_per_s.abs() <= MAX_MAGNITUDE) {
                    Some("rate_per_s")
                } else if wrap.is_some_and(|w| !(magnitude(w) && w > 0.0)) {
                    Some("wrap")
                } else {
                    None
                }
            }
            Kind::Impulse {
                amplitude,
                frequency_hz,
                decay_per_s,
                duration_ms,
            } => {
                if !magnitude(amplitude) {
                    Some("amplitude")
                } else if !(frequency_hz.is_finite()
                    && frequency_hz > 0.0
                    && frequency_hz <= MAX_FREQUENCY_HZ)
                {
                    Some("frequency_hz")
                } else if !(decay_per_s.is_finite()
                    && (0.0..=MAX_DECAY_PER_S).contains(&decay_per_s))
                {
                    Some("decay_per_s")
                } else if !(duration_ms.is_finite() && (1.0..=MAX_PERIOD_MS).contains(&duration_ms))
                {
                    Some("duration_ms")
                } else {
                    None
                }
            }
        }
    }

    /// Its value at `seconds` on its clock, before it is applied to the property. A
    /// disabled modifier is 0. An audio modifier reads as silence here: its `from`
    /// ([`Modifier::value_heard`] takes its envelope).
    pub fn value_at(&self, seconds: f64) -> f64 {
        self.value_heard(seconds, 0.0)
    }

    /// Its value at `seconds` on its clock, with `envelope` (`0..=1`) as an audio
    /// modifier's envelope level. Every other kind ignores `envelope`. A disabled
    /// modifier is 0.
    pub fn value_heard(&self, seconds: f64, envelope: f32) -> f64 {
        if !self.enabled {
            return 0.0;
        }
        // `check_list` refuses every parameter that could make this non-finite (a period
        // under 1 ms, a zero wrap, a NaN); for unchecked input, any non-finite value is 0,
        // so nothing the render thread draws from it is NaN or infinite.
        let v = match self.kind {
            Kind::Wiggle {
                amplitude,
                frequency_hz,
                seed,
                octaves,
            } => amplitude * fractal_noise(seed, seconds * frequency_hz, octaves),
            Kind::Oscillate {
                shape,
                amplitude,
                period_ms,
                phase,
            } => {
                // A period that isn't positive has no cycle.
                if period_ms.is_nan() || period_ms <= 0.0 {
                    return 0.0;
                }
                let cycle = (seconds * 1000.0 / period_ms + phase).rem_euclid(1.0);
                amplitude * shape.at(cycle)
            }
            Kind::Drift { rate_per_s, wrap } => {
                let travelled = rate_per_s * seconds;
                match wrap {
                    Some(w) => travelled.rem_euclid(w),
                    None => travelled,
                }
            }
            Kind::Impulse {
                amplitude,
                frequency_hz,
                decay_per_s,
                duration_ms,
            } => {
                // Outside its envelope, or with unchecked parameters, it is still.
                if !(seconds >= 0.0 && seconds * 1000.0 < duration_ms) {
                    return 0.0;
                }
                let v = amplitude
                    * (-decay_per_s * seconds).exp()
                    * (std::f64::consts::TAU * frequency_hz * seconds).sin();
                if v.is_finite() { v } else { 0.0 }
            }
            Kind::Audio(audio) => audio.value(envelope),
            Kind::Midi(midi) => midi.value(envelope),
        };
        if v.is_finite() { v } else { 0.0 }
    }
}

/// Checks an item's whole list: at most [`MAX_MODIFIERS`], unique non-empty IDs, every
/// parameter in range. Returns the first problem.
pub fn check_list(modifiers: &[Modifier]) -> Result<(), InvalidModifier> {
    if modifiers.len() > MAX_MODIFIERS {
        return Err(InvalidModifier::TooMany);
    }
    for (i, m) in modifiers.iter().enumerate() {
        if m.id.is_empty() {
            return Err(InvalidModifier::EmptyId);
        }
        if modifiers[..i].iter().any(|other| other.id == m.id) {
            return Err(InvalidModifier::DuplicateId(m.id.clone()));
        }
        if let Some(param) = m.problem() {
            return Err(InvalidModifier::Parameter {
                id: m.id.clone(),
                param,
            });
        }
    }
    Ok(())
}

/// What an item's modifiers add to it at one moment: an offset per additive property and
/// a factor per multiplied one. [`Offsets::IDENTITY`] changes nothing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Offsets {
    /// Added to x, in canvas pixels.
    pub x: f32,
    /// Added to y, in canvas pixels.
    pub y: f32,
    /// Multiplies the size about the centre.
    pub scale: f32,
    /// Added to the rotation, in degrees.
    pub rotation: f32,
    /// Added to the tilt, in degrees.
    pub tilt: f32,
    /// Added to the turn, in degrees.
    pub turn: f32,
    /// Added to the depth, in pixels toward the viewer.
    pub depth: f32,
    /// Multiplies the opacity, which is then clamped to `0..=1` ([`Offsets::opacity_of`]).
    pub opacity: f32,
    /// Added to each crop edge, in source pixels: left, top, right, bottom.
    pub crop: [f32; 4],
    /// Multiplies the width and the height alone, after `scale`.
    pub size: [f32; 2],
    /// Added to the perspective, in pixels.
    pub perspective: f32,
    /// Added to the distance along the heading, in pixels.
    pub forward: f32,
    /// What a `replace` modifier sets each property to, by [`Property::ALL`]'s order,
    /// before the offsets above add to it: the value, and how far toward it from the item's
    /// own value it goes (its amount, 1 for all the way). The value is the property itself:
    /// x, y, the angles, depth, crops, perspective and forward distance in their own units, the opacity from 0 to 1, and
    /// the scale, width and height as the factor itself. The last one in the list wins.
    pub set: [Option<(f32, f32)>; 16],
}

impl Offsets {
    /// No change.
    pub const IDENTITY: Offsets = Offsets {
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        rotation: 0.0,
        tilt: 0.0,
        turn: 0.0,
        depth: 0.0,
        opacity: 1.0,
        crop: [0.0; 4],
        size: [1.0; 2],
        perspective: 0.0,
        forward: 0.0,
        set: [None; 16],
    };

    /// Whether it changes nothing.
    pub fn is_identity(&self) -> bool {
        *self == Offsets::IDENTITY
    }

    /// Applies one modifier's `value` to its property.
    fn add(&mut self, property: Property, value: f64) {
        let v = value as f32;
        let slot = match property {
            Property::X => &mut self.x,
            Property::Y => &mut self.y,
            Property::Scale => &mut self.scale,
            Property::Rotation => &mut self.rotation,
            Property::Tilt => &mut self.tilt,
            Property::Turn => &mut self.turn,
            Property::Depth => &mut self.depth,
            Property::Opacity => &mut self.opacity,
            Property::CropLeft => &mut self.crop[0],
            Property::CropTop => &mut self.crop[1],
            Property::CropRight => &mut self.crop[2],
            Property::CropBottom => &mut self.crop[3],
            Property::Width => &mut self.size[0],
            Property::Height => &mut self.size[1],
            Property::Perspective => &mut self.perspective,
            Property::Forward => &mut self.forward,
        };
        let next = match property {
            Property::Scale | Property::Opacity | Property::Width | Property::Height => {
                *slot * (1.0 + v)
            }
            _ => *slot + v,
        };
        // Unchecked values near the float range can overflow the sum (or the cast to
        // `f32`); a step that would leave the offsets non-finite is skipped instead.
        if next.is_finite() {
            *slot = next;
        }
    }

    /// `own`, the property's own value, as a `replace` modifier sets it ([`Self::set`]),
    /// or `own` when none does.
    pub fn base(&self, property: Property, own: f32) -> f32 {
        match self.set[property as usize] {
            Some((value, weight)) => {
                let v = own + (value - own) * weight;
                if v.is_finite() { v } else { own }
            }
            None => own,
        }
    }

    /// An additive property's value `own` with these offsets applied: its [`Self::base`]
    /// plus what the `add` modifiers add. For x, y, the angles, depth, the crops, the
    /// perspective and the forward distance (whose own value is 0).
    pub fn on(&self, property: Property, own: f32) -> f32 {
        let add = match property {
            Property::X => self.x,
            Property::Y => self.y,
            Property::Rotation => self.rotation,
            Property::Tilt => self.tilt,
            Property::Turn => self.turn,
            Property::Depth => self.depth,
            Property::CropLeft => self.crop[0],
            Property::CropTop => self.crop[1],
            Property::CropRight => self.crop[2],
            Property::CropBottom => self.crop[3],
            Property::Perspective => self.perspective,
            Property::Forward => self.forward,
            Property::Scale | Property::Opacity | Property::Width | Property::Height => 0.0,
        };
        self.base(property, own) + add
    }

    /// An item's `perspective_px` with these offsets applied, at least 1 px. An item with
    /// none, drawn orthographic, takes a `replace` modifier's value as its own and is
    /// otherwise left without one, whatever the `add` modifiers add.
    pub fn perspective_of(&self, perspective: Option<f32>) -> Option<f32> {
        let own = match (perspective, self.set[Property::Perspective as usize]) {
            (Some(own), _) => self.base(Property::Perspective, own),
            (None, Some((value, _))) => value,
            (None, None) => return None,
        };
        let moved = own + self.perspective;
        moved.is_finite().then_some(moved.max(1.0))
    }

    /// How far these offsets move an item along its heading, in pixels: a `replace`
    /// modifier sets the distance from 0, and the `add` modifiers add to it.
    pub fn heading_of(&self) -> f32 {
        self.on(Property::Forward, 0.0)
    }

    /// An item's `opacity` with these offsets applied, clamped to `0..=1`.
    pub fn opacity_of(&self, opacity: f32) -> f32 {
        (self.base(Property::Opacity, opacity) * self.opacity).clamp(0.0, 1.0)
    }

    /// An item's scale with these offsets applied, never negative. A `replace` modifier
    /// sets the factor it is multiplied by, which is otherwise 1.
    pub fn scale_of(&self, scale: f32) -> f32 {
        (scale * self.base(Property::Scale, 1.0) * self.scale).max(0.0)
    }

    /// A box's width and height with these offsets applied: `scale`, then each alone,
    /// never negative.
    pub fn size_of(&self, width: f32, height: f32) -> [f32; 2] {
        [
            (self.scale_of(width) * self.base(Property::Width, 1.0) * self.size[0]).max(0.0),
            (self.scale_of(height) * self.base(Property::Height, 1.0) * self.size[1]).max(0.0),
        ]
    }

    /// The blend from `self` (progress 0) to `to` (progress 1) at `progress`, which a
    /// spring may take past 1. During a Move between keyframes the item evaluates both
    /// sides' modifiers and blends their outputs, so every wave keeps its phase.
    pub fn blend(&self, to: &Offsets, progress: f32) -> Offsets {
        let lerp = |a: f32, b: f32| a + (b - a) * progress;
        Offsets {
            x: lerp(self.x, to.x),
            y: lerp(self.y, to.y),
            scale: lerp(self.scale, to.scale),
            rotation: lerp(self.rotation, to.rotation),
            tilt: lerp(self.tilt, to.tilt),
            turn: lerp(self.turn, to.turn),
            depth: lerp(self.depth, to.depth),
            opacity: lerp(self.opacity, to.opacity),
            crop: [
                lerp(self.crop[0], to.crop[0]),
                lerp(self.crop[1], to.crop[1]),
                lerp(self.crop[2], to.crop[2]),
                lerp(self.crop[3], to.crop[3]),
            ],
            size: [
                lerp(self.size[0], to.size[0]),
                lerp(self.size[1], to.size[1]),
            ],
            perspective: lerp(self.perspective, to.perspective),
            forward: lerp(self.forward, to.forward),
            // A property both sides set blends; one only one side sets switches halfway.
            set: std::array::from_fn(|i| match (self.set[i], to.set[i]) {
                (Some((a, wa)), Some((b, wb))) => Some((lerp(a, b), lerp(wa, wb))),
                (from, to) => {
                    if progress < 0.5 {
                        from
                    } else {
                        to
                    }
                }
            }),
        }
    }
}

/// Evaluates an item's modifiers at one moment, in list order, with no
/// [`Clock::Triggered`] modifier fired and every audio modifier silent: see
/// [`evaluate_with`].
pub fn evaluate(modifiers: &[Modifier], engine_s: f64, shown_s: Option<f64>) -> Offsets {
    evaluate_with(modifiers, engine_s, shown_s, |_| None, |_| None)
}

/// Evaluates an item's modifiers at one moment, in list order. The list should have
/// passed [`check_list`]; unchecked input never panics or loops, and an oscillator with
/// a period that isn't positive contributes 0. `engine_s` is the animation time in
/// seconds; `shown_s` is the time since the item was last shown on program, `None` when
/// it isn't shown, in which case [`Clock::Shown`] modifiers are at their start;
/// `triggered` gives, by modifier ID, the time since a [`Clock::Triggered`] modifier was
/// last fired, and a modifier never fired contributes nothing; `heard` gives each audio
/// modifier's envelope level (`0..=1`) by modifier ID: the evaluator's
/// [`Envelope`](crate::Envelope) for that item and modifier, and an audio modifier
/// `heard` has no level for reads as silence. Allocates nothing, so the render thread
/// calls it per item per frame.
pub fn evaluate_with(
    modifiers: &[Modifier],
    engine_s: f64,
    shown_s: Option<f64>,
    triggered: impl Fn(&str) -> Option<f64>,
    heard: impl Fn(&str) -> Option<f32>,
) -> Offsets {
    evaluate_scaled(modifiers, engine_s, shown_s, triggered, heard, |_| 1.0)
}

/// As [`evaluate_with`], with each modifier's value multiplied by `amount` of its ID before
/// it is applied: what an `amount` channel sets. An amount of 1 applies it as it is, 0 not
/// at all.
pub fn evaluate_scaled(
    modifiers: &[Modifier],
    engine_s: f64,
    shown_s: Option<f64>,
    triggered: impl Fn(&str) -> Option<f64>,
    heard: impl Fn(&str) -> Option<f32>,
    amount: impl Fn(&str) -> f32,
) -> Offsets {
    let mut out = Offsets::IDENTITY;
    for m in modifiers {
        let t = match m.clock {
            Clock::Engine => engine_s,
            Clock::Shown => shown_s.unwrap_or(0.0),
            Clock::Triggered => match triggered(&m.id) {
                Some(t) => t,
                None => continue,
            },
        };
        let envelope = match m.kind {
            Kind::Audio(_) | Kind::Midi(_) => heard(&m.id).unwrap_or(0.0),
            _ => 0.0,
        };
        let scale = f64::from(amount(&m.id));
        let value = m.value_heard(t, envelope);
        if m.replace {
            if m.enabled && value.is_finite() {
                let weight = if scale.is_finite() { scale as f32 } else { 1.0 };
                out.set[m.property as usize] = Some((value as f32, weight));
            }
            continue;
        }
        out.add(
            m.property,
            if scale == 1.0 || !scale.is_finite() {
                value
            } else {
                value * scale
            },
        );
    }
    out
}

/// A 32-bit integer hash (lowbias32), for lattice values of the noise.
fn hash(mut x: u32) -> u32 {
    x ^= x >> 16;
    x = x.wrapping_mul(0x7feb_352d);
    x ^= x >> 15;
    x = x.wrapping_mul(0x846c_a68b);
    x ^= x >> 16;
    x
}

/// The noise's value at integer `lattice` for `seed`, in `-1..=1`.
fn lattice(seed: u32, lattice: i64) -> f64 {
    let folded = (lattice as u64 ^ ((lattice as u64) >> 32)) as u32;
    let h = hash(seed ^ hash(folded.wrapping_add(0x9e37_79b9)));
    f64::from(h) / f64::from(u32::MAX) * 2.0 - 1.0
}

/// Smooth 1D value noise at `x` in `-1..=1`: the lattice values eased together with a
/// quintic, so its slope is continuous.
fn value_noise(seed: u32, x: f64) -> f64 {
    let floor = x.floor();
    let i = floor as i64;
    let f = x - floor;
    let ease = f * f * f * (f * (f * 6.0 - 15.0) + 10.0);
    let a = lattice(seed, i);
    let b = lattice(seed, i.wrapping_add(1));
    a + (b - a) * ease
}

/// `octaves` of value noise, each twice the frequency and half the weight of the last,
/// scaled back to `-1..=1`.
fn fractal_noise(seed: u32, x: f64, octaves: u8) -> f64 {
    let mut sum = 0.0;
    let mut weight = 1.0;
    let mut total = 0.0;
    let mut freq = 1.0;
    for octave in 0..octaves.max(1) {
        sum += weight * value_noise(seed.wrapping_add(u32::from(octave)), x * freq);
        total += weight;
        weight *= 0.5;
        freq *= 2.0;
    }
    sum / total
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modifier(id: &str, property: Property, kind: Kind) -> Modifier {
        Modifier {
            id: id.into(),
            property,
            kind,
            clock: Clock::Engine,
            enabled: true,
            replace: false,
        }
    }

    fn sine(amplitude: f64, period_ms: f64) -> Kind {
        Kind::Oscillate {
            shape: Shape::Sine,
            amplitude,
            period_ms,
            phase: 0.0,
        }
    }

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn wire_names_round_trip() {
        for p in Property::ALL {
            assert_eq!(Property::parse(p.as_str()), Some(p));
        }
        assert_eq!(Property::parse("skew"), None);
    }

    #[test]
    fn each_shape_hits_its_landmarks() {
        let at = |shape: Shape, cycle: f64| shape.at(cycle);
        assert!(close(at(Shape::Sine, 0.0), 0.0));
        assert!(close(at(Shape::Sine, 0.25), 1.0));
        assert!(close(at(Shape::Triangle, 0.0), 0.0));
        assert!(close(at(Shape::Triangle, 0.25), 1.0));
        assert!(close(at(Shape::Triangle, 0.5), 0.0));
        assert!(close(at(Shape::Triangle, 0.75), -1.0));
        assert!(close(at(Shape::Square, 0.1), 1.0));
        assert!(close(at(Shape::Square, 0.6), -1.0));
        assert!(close(at(Shape::Saw, 0.0), -1.0));
        assert!(close(at(Shape::Saw, 0.5), 0.0));
    }

    #[test]
    fn an_oscillator_repeats_with_its_period_and_phase() {
        let m = modifier("osc", Property::X, sine(3.0, 4000.0));
        assert!(close(m.value_at(1.0), 3.0), "a quarter period in");
        assert!(close(m.value_at(5.0), 3.0), "one period later");
        let shifted = Modifier {
            kind: Kind::Oscillate {
                shape: Shape::Sine,
                amplitude: 3.0,
                period_ms: 4000.0,
                phase: 0.25,
            },
            ..m.clone()
        };
        assert!(close(shifted.value_at(0.0), m.value_at(1.0)));
    }

    #[test]
    fn a_drift_wraps_and_runs_backwards() {
        let wrap = modifier(
            "drift",
            Property::X,
            Kind::Drift {
                rate_per_s: 10.0,
                wrap: Some(100.0),
            },
        );
        assert!(close(wrap.value_at(3.0), 30.0));
        assert!(close(wrap.value_at(12.0), 20.0));
        let back = modifier(
            "drift",
            Property::X,
            Kind::Drift {
                rate_per_s: -10.0,
                wrap: Some(100.0),
            },
        );
        assert!(close(back.value_at(3.0), 70.0), "wraps into 0..wrap");
        let open = modifier(
            "drift",
            Property::X,
            Kind::Drift {
                rate_per_s: 2.5,
                wrap: None,
            },
        );
        assert!(close(open.value_at(4.0), 10.0));
    }

    #[test]
    fn a_wiggle_is_seeded_bounded_and_smooth() {
        let wiggle = |seed| {
            modifier(
                "w",
                Property::Rotation,
                Kind::Wiggle {
                    amplitude: 0.1,
                    frequency_hz: 0.5,
                    seed,
                    octaves: 3,
                },
            )
        };
        let a = wiggle(7);
        let b = wiggle(8);
        let mut differs = false;
        let mut last = a.value_at(0.0);
        for step in 1..20_000 {
            let t = f64::from(step) * 0.005;
            let v = a.value_at(t);
            assert!(v.abs() <= 0.1 + 1e-12, "within its amplitude at {t}");
            assert_eq!(
                v,
                wiggle(7).value_at(t),
                "the same seed gives the same value"
            );
            assert!((v - last).abs() < 0.01, "no jump between frames at {t}");
            differs |= (v - b.value_at(t)).abs() > 1e-6;
            last = v;
        }
        assert!(differs, "another seed gives other motion");
    }

    #[test]
    fn a_wiggle_stays_precise_after_days() {
        let m = modifier(
            "w",
            Property::X,
            Kind::Wiggle {
                amplitude: 3.0,
                frequency_hz: 1.0,
                seed: 1,
                octaves: 1,
            },
        );
        let day = 86_400.0 * 3.0;
        let frame = 1.0 / 60.0;
        // One octave of amplitude 3 at 1 Hz moves at most 3 × 2 × 1.875 per second
        // (the quintic's steepest slope), so about 0.19 a frame.
        let step = (m.value_at(day + frame) - m.value_at(day)).abs();
        assert!(
            step < 0.2,
            "a frame's change stays small three days in: {step}"
        );
        // Three days is a whole number of 4 s periods, so an oscillator is back where it
        // was after 1 s, to well under a millionth.
        let osc = modifier("o", Property::X, sine(3.0, 4000.0));
        let drift = (osc.value_at(day + 1.0) - osc.value_at(1.0)).abs();
        assert!(drift < 1e-6, "no precision lost three days in: {drift}");
    }

    #[test]
    fn an_impulse_decays_inside_its_envelope_and_waits_for_its_trigger() {
        let shake = Modifier {
            clock: Clock::Triggered,
            ..modifier(
                "jolt",
                Property::X,
                Kind::Impulse {
                    amplitude: 10.0,
                    frequency_hz: 1.0,
                    decay_per_s: 2.0,
                    duration_ms: 700.0,
                },
            )
        };
        assert!(
            close(shake.value_at(0.25), 10.0 * (-0.5f64).exp()),
            "a quarter swing in"
        );
        assert_eq!(shake.value_at(0.7), 0.0, "ends at its duration");
        assert_eq!(shake.value_at(-0.1), 0.0, "nothing before it starts");
        let mods = [shake];
        assert_eq!(evaluate(&mods, 100.0, None).x, 0.0, "never fired: still");
        let fired = evaluate_with(
            &mods,
            100.0,
            None,
            |id| (id == "jolt").then_some(0.25),
            |_| None,
        );
        assert!((f64::from(fired.x) - 10.0 * (-0.5f64).exp()).abs() < 1e-5);
        assert_eq!(
            check_list(&[Modifier {
                kind: Kind::Impulse {
                    amplitude: 1.0,
                    frequency_hz: 1.0,
                    decay_per_s: -1.0,
                    duration_ms: 100.0,
                },
                ..mods[0].clone()
            }]),
            Err(InvalidModifier::Parameter {
                id: "jolt".into(),
                param: "decay_per_s"
            })
        );
    }

    #[test]
    fn unchecked_bad_periods_give_zero_not_nan() {
        for period_ms in [0.0, -5.0, f64::NAN] {
            let m = modifier("o", Property::Opacity, sine(1.0, period_ms));
            assert_eq!(m.value_at(2.0), 0.0, "{period_ms}");
            assert!(evaluate(&[m], 2.0, None).opacity_of(1.0).is_finite());
        }
    }

    #[test]
    fn any_unchecked_input_gives_a_finite_value() {
        let bad = [
            // Positive but subnormal: 2 s over it is infinite.
            sine(1.0, 1e-310),
            sine(f64::NAN, 1000.0),
            Kind::Oscillate {
                shape: Shape::Sine,
                amplitude: 1.0,
                period_ms: 1000.0,
                phase: f64::NAN,
            },
            Kind::Wiggle {
                amplitude: 1.0,
                frequency_hz: f64::NAN,
                seed: 1,
                octaves: 1,
            },
            Kind::Drift {
                rate_per_s: 1.0,
                wrap: Some(0.0),
            },
            Kind::Drift {
                rate_per_s: f64::INFINITY,
                wrap: None,
            },
        ];
        let huge = modifier("h", Property::X, sine(f64::MAX, 1000.0));
        let summed = evaluate(&[huge.clone(), huge], 0.6, None);
        assert!(summed.x.is_finite());
        for kind in bad {
            let m = modifier("x", Property::Opacity, kind);
            assert!(check_list(std::slice::from_ref(&m)).is_err(), "{kind:?}");
            assert_eq!(m.value_at(2.0), 0.0, "{kind:?}");
            assert!(evaluate(&[m], 2.0, None).opacity_of(1.0).is_finite());
        }
    }

    #[test]
    fn evaluate_adds_multiplies_and_skips_disabled() {
        let mods = [
            modifier(
                "a",
                Property::X,
                Kind::Drift {
                    rate_per_s: 2.0,
                    wrap: None,
                },
            ),
            modifier(
                "b",
                Property::X,
                Kind::Drift {
                    rate_per_s: 1.0,
                    wrap: None,
                },
            ),
            modifier(
                "c",
                Property::Scale,
                Kind::Drift {
                    rate_per_s: 0.5,
                    wrap: None,
                },
            ),
            modifier(
                "d",
                Property::Opacity,
                Kind::Drift {
                    rate_per_s: -0.25,
                    wrap: None,
                },
            ),
            Modifier {
                enabled: false,
                replace: false,
                ..modifier(
                    "e",
                    Property::Y,
                    Kind::Drift {
                        rate_per_s: 9.0,
                        wrap: None,
                    },
                )
            },
        ];
        let out = evaluate(&mods, 2.0, None);
        assert_eq!(out.x, 6.0);
        assert_eq!(out.y, 0.0, "a disabled modifier adds nothing");
        assert_eq!(out.scale, 2.0);
        assert_eq!(out.opacity, 0.5);
        assert_eq!(out.opacity_of(0.8), 0.4);
        assert_eq!(evaluate(&[], 5.0, None), Offsets::IDENTITY);
    }

    #[test]
    fn an_audio_modifier_reads_its_envelope_by_id() {
        use crate::{Envelope, Measure};
        let pulse = Audio {
            from: -0.6,
            to: 0.0,
            ..Audio::default()
        };
        let push = Audio {
            measure: Measure::Band {
                low_hz: 40.0,
                high_hz: 120.0,
            },
            from: 0.0,
            to: 6.0,
            ..Audio::default()
        };
        let mods = [
            modifier("light", Property::Opacity, Kind::Audio(pulse)),
            modifier("bass", Property::X, Kind::Audio(push)),
            modifier("sway", Property::X, sine(2.0, 1000.0)),
        ];
        assert_eq!(check_list(&mods), Ok(()));
        // Unheard, each reads as silence: its `from`.
        let silent = evaluate(&mods, 0.25, None);
        assert!((silent.opacity - 0.4).abs() < 1e-6);
        assert!((silent.x - 2.0).abs() < 1e-6);
        // Heard: full on the light, half on the bass, the sine added as before.
        let out = evaluate_with(
            &mods,
            0.25,
            None,
            |_| None,
            |id| match id {
                "light" => Some(1.0),
                "bass" => Some(0.5),
                _ => None,
            },
        );
        assert!((out.opacity - 1.0).abs() < 1e-6);
        assert!((out.x - 5.0).abs() < 1e-6);
        // An envelope fed full scale drives it to the top of its range.
        let mut env = Envelope::default();
        for _ in 0..60 {
            env.advance(&pulse, 1.0, 1.0 / 60.0);
        }
        let lit = evaluate_with(&mods[..1], 0.0, None, |_| None, |_| Some(env.level()));
        assert!((lit.opacity_of(1.0) - 1.0).abs() < 1e-4);
        // A disabled audio modifier adds nothing, heard or not.
        let off = Modifier {
            enabled: false,
            replace: false,
            ..mods[1].clone()
        };
        assert_eq!(
            evaluate_with(&[off], 0.0, None, |_| None, |_| Some(1.0)),
            Offsets::IDENTITY
        );
    }

    #[test]
    fn a_bad_audio_parameter_is_refused_by_name() {
        let bad = Audio {
            attack_ms: f32::NAN,
            ..Audio::default()
        };
        let m = modifier("a", Property::Opacity, Kind::Audio(bad));
        assert_eq!(
            check_list(std::slice::from_ref(&m)),
            Err(InvalidModifier::Parameter {
                id: "a".into(),
                param: "attack_ms"
            })
        );
        let huge = Audio {
            to: 1e9,
            ..Audio::default()
        };
        let m = modifier("b", Property::X, Kind::Audio(huge));
        assert!(check_list(std::slice::from_ref(&m)).is_err());
    }

    #[test]
    fn opacity_and_scale_are_clamped_when_applied() {
        let up = Offsets {
            opacity: 1.5,
            scale: -0.5,
            ..Offsets::IDENTITY
        };
        assert_eq!(up.opacity_of(0.9), 1.0);
        assert_eq!(up.scale_of(1.0), 0.0);
    }

    #[test]
    fn an_amount_scales_each_modifier_by_its_id() {
        let mods = [
            modifier("a", Property::X, sine(4.0, 4000.0)),
            modifier("b", Property::Y, sine(4.0, 4000.0)),
        ];
        let half = |id: &str| if id == "a" { 0.5 } else { 1.0 };
        let out = evaluate_scaled(&mods, 1.0, None, |_| None, |_| None, half);
        assert!(close(f64::from(out.x), 2.0), "a at half: {}", out.x);
        assert!(close(f64::from(out.y), 4.0), "b as it is: {}", out.y);
        let off = evaluate_scaled(&mods, 1.0, None, |_| None, |_| None, |_| 0.0);
        assert_eq!((off.x, off.y), (0.0, 0.0));
    }

    #[test]
    fn a_shown_clock_starts_when_the_item_is_shown() {
        let m = Modifier {
            clock: Clock::Shown,
            ..modifier(
                "p",
                Property::X,
                Kind::Drift {
                    rate_per_s: 10.0,
                    wrap: None,
                },
            )
        };
        let mods = [m];
        assert_eq!(evaluate(&mods, 1000.0, Some(1.5)).x, 15.0);
        assert_eq!(
            evaluate(&mods, 1000.0, None).x,
            0.0,
            "at its start while hidden"
        );
    }

    #[test]
    fn perspective_is_added_kept_above_a_pixel_and_set_on_an_orthographic_item() {
        let closer = Offsets {
            perspective: -300.0,
            ..Offsets::IDENTITY
        };
        assert_eq!(closer.perspective_of(Some(1200.0)), Some(900.0));
        assert_eq!(
            closer.perspective_of(Some(100.0)),
            Some(1.0),
            "never below 1 px"
        );
        assert_eq!(closer.perspective_of(None), None, "orthographic stays so");
        let mut set = closer;
        set.set[Property::Perspective as usize] = Some((800.0, 1.0));
        assert_eq!(set.perspective_of(Some(1200.0)), Some(500.0));
        assert_eq!(
            set.perspective_of(None),
            Some(500.0),
            "a replace gives it one"
        );
        assert_eq!(Property::parse("perspective"), Some(Property::Perspective));
        assert_eq!(Offsets::IDENTITY.perspective_of(Some(1200.0)), Some(1200.0));
    }

    #[test]
    fn forward_adds_from_nothing_and_a_replace_sets_the_distance() {
        let ahead = Offsets {
            forward: 150.0,
            ..Offsets::IDENTITY
        };
        assert_eq!(ahead.heading_of(), 150.0);
        let mut set = ahead;
        set.set[Property::Forward as usize] = Some((400.0, 0.5));
        assert_eq!(set.heading_of(), 350.0, "halfway to 400 from 0, then added");
        assert_eq!(Offsets::IDENTITY.heading_of(), 0.0);
        assert_eq!(Property::parse("forward"), Some(Property::Forward));
    }

    #[test]
    fn blending_is_continuous_and_ends_on_each_side() {
        let a = Offsets {
            x: 2.0,
            rotation: 0.1,
            ..Offsets::IDENTITY
        };
        let b = Offsets {
            x: -4.0,
            opacity: 0.5,
            ..Offsets::IDENTITY
        };
        assert_eq!(a.blend(&b, 0.0), a);
        assert_eq!(a.blend(&b, 1.0), b);
        let mid = a.blend(&b, 0.5);
        assert_eq!(mid.x, -1.0);
        assert_eq!(mid.opacity, 0.75);
        assert!(a.blend(&b, 1.1).x < b.x, "a spring overshoots");
    }

    #[test]
    fn check_list_refuses_each_problem() {
        let ok = modifier("a", Property::X, sine(3.0, 4000.0));
        assert_eq!(check_list(std::slice::from_ref(&ok)), Ok(()));
        let many: Vec<_> = (0..=MAX_MODIFIERS)
            .map(|i| modifier(&i.to_string(), Property::X, sine(1.0, 100.0)))
            .collect();
        assert_eq!(check_list(&many), Err(InvalidModifier::TooMany));
        assert_eq!(
            check_list(&[ok.clone(), ok.clone()]),
            Err(InvalidModifier::DuplicateId("a".into()))
        );
        assert_eq!(
            check_list(&[modifier("", Property::X, sine(1.0, 100.0))]),
            Err(InvalidModifier::EmptyId)
        );
        let bad = |kind, param| {
            assert_eq!(
                check_list(&[modifier("m", Property::X, kind)]),
                Err(InvalidModifier::Parameter {
                    id: "m".into(),
                    param
                }),
                "{param}"
            );
        };
        bad(sine(f64::NAN, 100.0), "amplitude");
        bad(sine(-1.0, 100.0), "amplitude");
        bad(sine(1.0, 0.5), "period_ms");
        bad(
            Kind::Oscillate {
                shape: Shape::Saw,
                amplitude: 1.0,
                period_ms: 100.0,
                phase: 1.0,
            },
            "phase",
        );
        bad(
            Kind::Wiggle {
                amplitude: 1.0,
                frequency_hz: 0.0,
                seed: 0,
                octaves: 1,
            },
            "frequency_hz",
        );
        bad(
            Kind::Wiggle {
                amplitude: 1.0,
                frequency_hz: 1.0,
                seed: 0,
                octaves: 5,
            },
            "octaves",
        );
        bad(
            Kind::Drift {
                rate_per_s: f64::INFINITY,
                wrap: None,
            },
            "rate_per_s",
        );
        bad(
            Kind::Drift {
                rate_per_s: 1.0,
                wrap: Some(0.0),
            },
            "wrap",
        );
    }

    #[test]
    fn a_replace_modifier_sets_the_property_and_the_adds_go_on_top() {
        let fader = |id: &str, property, from: f64, to: f64, replace| Modifier {
            replace,
            ..modifier(
                id,
                property,
                Kind::Midi(Midi {
                    smoothing_ms: 0.0,
                    from,
                    to,
                    ..Midi::default()
                }),
            )
        };
        let list = [
            fader("push", Property::X, 0.0, 10.0, false),
            fader("first", Property::X, 0.0, 100.0, true),
            fader("last", Property::X, 0.0, 400.0, true),
            fader("fade", Property::Opacity, 0.0, 1.0, true),
            fader("big", Property::Scale, 0.0, 2.0, true),
        ];
        let by = evaluate_with(&list, 0.0, None, |_| None, |_| Some(0.5));
        // The last replace in the list wins, and the add adds to it.
        assert_eq!(by.on(Property::X, 30.0), 205.0);
        assert_eq!(by.on(Property::Y, 30.0), 30.0, "nothing sets y");
        assert_eq!(by.opacity_of(0.2), 0.5);
        assert_eq!(by.scale_of(3.0), 3.0, "the factor is 1");
        assert_eq!(by.size_of(10.0, 20.0), [10.0, 20.0]);
        // Its amount pulls it toward the item's own value.
        let half = evaluate_scaled(&list, 0.0, None, |_| None, |_| Some(0.5), |_| 0.5);
        assert_eq!(half.on(Property::X, 0.0), 102.5);
        // A bypassed replace sets nothing.
        let off = [Modifier {
            enabled: false,
            ..fader("last", Property::X, 0.0, 400.0, true)
        }];
        assert!(evaluate_with(&off, 0.0, None, |_| None, |_| Some(1.0)).is_identity());
        // During a Move, both sides' replaces blend; one side's switches halfway.
        let to = evaluate_with(&list[..3], 0.0, None, |_| None, |_| Some(1.0));
        assert_eq!(by.blend(&to, 0.25).on(Property::X, 0.0), 250.0 + 6.25);
        assert_eq!(by.blend(&to, 0.25).opacity_of(1.0), 0.5);
        assert_eq!(by.blend(&to, 0.75).opacity_of(1.0), 1.0);
    }
}
