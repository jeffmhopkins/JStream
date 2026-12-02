//! The keyframe-scene model: what a variant of a scene (a keyframe) stores, what its items
//! look like, and what a switch between two keyframes of one scene animates. Layer 0: no
//! dependencies, no `unsafe`, no I/O, so the graph, the engine and a client previewing a
//! keyframe share one definition.
//!
//! - [`Keyframe`] is a variant's override set: per item, an [`Override`] of some of the
//!   five override fields ([`Field`]): the four keyable ones and the effects list, which
//!   replaces the parent's whole and never animates. Writing and clearing a field return
//!   the edit that undoes it ([`Inverse`]); dropping overrides returns what restores them.
//! - [`Keyframe::effective`] computes an item's values in the variant from the
//!   **parent's current values**: an overridden field takes the override, every other
//!   field follows the parent live.
//! - [`plan_switch`] classifies each item of a switch between two members of a family
//!   (a parent and its variants) and gives its two ends ([`Step`]). Interpolation and
//!   easing are the engine's transition sampler's; the plan only supplies the ends.
//!
//! - Motion: [`Modifier`]s that wiggle, oscillate or drift an item's properties,
//!   [`evaluate`]d as pure functions of the animation time into [`Offsets`], which
//!   [`Offsets::blend`] mixes across a keyframe move; and [`Timeline`]s of timed [`Cue`]s,
//!   whose [`Timeline::due`] gives each cue's exact fire time on the animation clock.
//! - Audio-reactive modifiers: [`Kind::Audio`] follows a measure of a bus or a source
//!   through an [`Envelope`] the evaluator keeps, and [`evaluate_with`] takes each one's
//!   level.
//! - MIDI-driven modifiers: [`Kind::Midi`] follows a controller through a [`Smoothing`] the
//!   evaluator keeps, and [`evaluate_with`] takes its value as it takes an audio modifier's
//!   level. A `data` modifier is one too: its evaluator reads a field of live data as
//!   `0..=1` instead of a controller.
//!
//! The geometry, crop and effects types are type parameters, so this crate doesn't
//! depend on `jstream-protocol`: the graph instantiates it with the protocol's
//! `ItemGeometry` and `Crop`, and its own filter chains.

#![forbid(unsafe_code)]

mod audio;
mod keyframe;
mod midi;
mod modifier;
pub mod show;
mod switch;
mod timeline;

pub use audio::{Audio, Curve, Envelope, HIGH_HZ, LOW_HZ, MAX_ENVELOPE_MS, MIN_DB, Measure};
pub use keyframe::{
    Field, InvalidValue, Inverse, Keyframe, MAX_OPACITY, Override, Props, RestoreConflict, Value,
};
pub use midi::{Midi, Smoothing};
pub use modifier::{
    Clock, InvalidModifier, Kind, MAX_MODIFIERS, Modifier, Offsets, Property, Shape, check_list,
    evaluate, evaluate_scaled, evaluate_with,
};
pub use switch::{Motion, Step, plan_switch};
pub use timeline::{
    Cue, CueAction, Fire, InvalidTimeline, Looping, MAX_CUES, MAX_DURATION_MS, Position, Timeline,
};
