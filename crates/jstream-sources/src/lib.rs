//! Source kinds (ADR-0140, ADR-0025). A [`Registry`] holds every kind by ID: its
//! [`KindDescriptor`](jstream_protocol::KindDescriptor), which the engine reports through
//! `kind.list` and `kind.describe` and validates settings against, and how to create its
//! sources. A [`Source`] produces video frames on request, for snapshots and tests.
//!
//! Built so far: `color` (a solid RGBA colour of a given size), `image` (PNG, JPEG,
//! WebP and GIF, animated GIF and WebP included, decoded with pure-Rust crates), `text`
//! (a string drawn with a TrueType or OpenType font, read with `skrifa`), `media` (a
//! video file, demuxed and decoded by the platform's [`MediaDecoders`] from
//! [`Context::media`]), `waveform` and `spectrum` (the latest audio of an
//! [`AudioScope`]: the program mix's, a bus's or another source's, found through
//! [`AudioScopes`]), `browser` (a web page rendered off screen by the injected
//! [`BrowserBackend`] from [`Context::browser`], its frames on the GPU and its audio a
//! [`SourceAudio`]), with its `youtube_chat` preset (a live video's public popout chat
//! page, no sign-in), `chat_message` (the featured live chat message, ADR-0041 §2,
//! which the host sets through the context's [`ChatFeature`]), `timer` (a countdown,
//! stopwatch or clock, drawn as text in a box of one size), and `display`, `window`
//! and `webcam` (a webcam or capture card), which say what the platform captures
//! ([`CaptureSpec`]). `midi_keyboard`, `midi_piano_roll`, `midi_pads`, `midi_particles`
//! and `midi_cc` (ADR-0137) draw a MIDI input's notes and controllers, and `midi_beat` its clock's
//! beat, from the [`MidiInputs`] in [`Context::midi`]. The audio-only kinds (`audio_input`, `desktop_audio`, `network_audio` and
//! `app_audio`) make no frames: the engine records the [`AudioTarget`] their settings
//! name. `jstream-core` drives sources from its `jstream-sources` thread
//! through [`Registry::create`], [`Source::frame`], [`Source::next_change`],
//! [`Source::show`], [`Source::painter`] and [`Source::capture`].
//!
//! [`MediaDecoders`]: jstream_platform::MediaDecoders
//!
//! Docs: docs/ARCHITECTURE.md#crate-map, crates/jstream-sources/README.md#purpose, docs/adr/0140-source-types-and-decoding-scope-v3.md, docs/adr/0025-typed-settings-kind-descriptors.md, docs/adr/0137-midi-visualization-sources.md, docs/security/threat-model.md#browser

#![forbid(unsafe_code)]

mod audio;
mod backdrop;
mod browser;
mod capture;
mod channels;
mod chat;
mod color;
pub mod data;
mod describe;
mod error;
mod fog_card;
mod fonts;
mod grid;
mod image;
mod light;
mod media;
mod midi;
mod model;
mod page_api;
mod probe;
mod registry;
mod remote_camera;
mod scope;
mod shape;
mod source;
mod still;
mod text;
mod timer;
mod youtube_chat;

pub use audio::{AudioTarget, LATENCY_MS, MAX_SENDER_NAME, Transport};
pub use browser::opens_browser;
pub use capture::{
    CameraControlSetting, CaptureSpec, DeviceFormatWant, SpoutAlpha, fps_centi, webcam_controls,
    webcam_device, webcam_keeps_open,
};
pub use channels::{ChannelCell, ChannelLevels, MAX_CHANNEL_CELLS};
pub use chat::{ChatFeature, FeaturedMessage, MAX_CHAT_LABEL, MAX_CHAT_TEXT};
pub use data::{
    DataCell, DataReading, DataWatch, LiveData, Refused as DataRefused, STALE_MS as DATA_STALE_MS,
    field as data_field, reading as data_reading, text_hash,
};
pub use error::SourceError;
pub use fonts::{InstalledFont, installed_fonts, system_font_dirs};
pub use image::{StillImage, decode_still};
/// The browser engine seam `browser` sources open their pages through, which the host
/// injects into the engine (ADR-0021).
pub use jstream_browser::BrowserBackend;
pub use light::{GroundSurface, LightType, ShownEnvironment, ShownGround, ShownLight, WarpAim};
pub use media::MediaAudio;
pub use midi::{
    CLOCK_TIMEOUT_MS, ControlEvent, ControlKind, DEFAULT_BAR, MAX_INPUTS, MIDI_REACH, MidiFeed,
    MidiInputs, MidiState, NoteEvent, TempoReading,
};
pub use model::ModelKind;
pub use page_api::{BusLevels, PageView};
pub use probe::{MAX_REFRESH_FRAMES, ShownProbe};
pub use registry::Registry;
pub use remote_camera::{CameraSound, REMOTE_CAMERA, remote_camera_controls, remote_camera_format};
pub use scope::{
    AudioMeter, AudioScope, AudioScopes, METER_BANDS, Metered, RawMeasure, drawn_source,
    heard_scope, heard_source,
};
pub use source::{
    AssetRoots, Context, Limits, MAX_LIVE_TEXTURES, Painter, ShownModel, ShownTexture, Source,
    SourceAudio, SourceKind, needs_restart,
};
pub use still::Still;
pub use text::MAX_DENSITY;
pub use youtube_chat::YOUTUBE_CHAT_CSS;
