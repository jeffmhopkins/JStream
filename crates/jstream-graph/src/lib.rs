//! The JStream scene graph: the canvas, sources, scenes and the items that place sources
//! in scenes, the audio buses and sends, and the outputs' configuration with the encoder
//! profiles and video mixes they use.
//! [`Graph::apply`] applies a batch of protocol edits atomically, increments the revision
//! by one, and returns the inverse batch that undoes it. [`Graph::to_collection_json`] and
//! [`Graph::with_collection_json`] save and load the collection as versioned JSON. Layer 2:
//! plain data, no GPU, no I/O.
//!
//! Docs: docs/ARCHITECTURE.md#crate-map, docs/ARCHITECTURE.md#data-model, docs/ARCHITECTURE.md#persistence, crates/jstream-graph/README.md#purpose, docs/adr/0013-command-model.md, docs/adr/0022-item-transform-and-canvas.md, docs/adr/0026-source-filter-chains.md

#![forbid(unsafe_code)]

mod apply;
mod audio;
mod camera;
mod channel;
mod deps;
mod devices;
mod encoder;
mod filter;
mod hotkey;
mod keyframe;
mod mix;
mod model;
mod motion;
mod organise;
mod persist;
mod plan;
mod read;
mod record;
mod show;
mod target;
mod timeline;
mod touched;
mod transition;
mod value;

pub use apply::Applied;
pub use devices::{AUDIO_ONLY_KINDS, DEFAULT_AUDIO};
pub use filter::Upgraded;
pub use model::{
    Bus, Chains, Encoder, Filter, Folder, Graph, Item, Label, MAX_BUSES, MAX_CANVAS_EDGE,
    MAX_CHAIN_FILTERS, MotionList, Output, Overrides, Placement, Preset, Scene, Source, State,
    VideoMix,
};
pub use motion::{
    anim_modifiers, camera_anim_modifiers, effect_anim_modifiers, source_anim_modifiers,
};
pub use persist::{LoadError, SCHEMA_VERSION};
pub use record::{DEFAULT_RECORDING, default_recording_kind};
pub use touched::Touched;
pub use value::{ValueRange, value_edit};

#[cfg(test)]
mod tests;
