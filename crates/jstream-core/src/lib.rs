//! The JStream engine. [`Engine`] owns the collection's scene graph (`jstream-graph`)
//! and executes protocol calls against it: atomic edit batches with `expected_rev` and
//! idempotency keys, per-client undo and redo, queries, and output actions, with every
//! event fanned out to every
//! subscription. [`InProcessControl`] serves it through the `Control` trait in the same
//! process, one session per [`Engine::connect`] (ADR-0001). Layer 5.
//!
//! Without platform backends, outputs are a placeholder state machine.
//! [`Engine::with_backends`](engine::Engine::with_backends) and
//! [`Engine::with_publish`](engine::Engine::with_publish) (or
//! [`Engine::with_publish_opener`](engine::Engine::with_publish_opener)) run the media pipeline on
//! `output.start` instead. That pipeline registers the drop sources a `stats.tick`
//! sums and emits one about once a second while it runs. With
//! [`Engine::with_audit`](engine::Engine::with_audit), every batch, undo, redo and action
//! is recorded in an [`AuditSink`]. With
//! [`Engine::with_collection_file`](engine::Engine::with_collection_file), the collection
//! is loaded from a file and saved there after every change.
//!
//! Docs: docs/ARCHITECTURE.md#crate-map, crates/jstream-core/README.md#purpose, crates/jstream-core/README.md#contents-engine, crates/jstream-core/README.md#contents-records, crates/jstream-core/README.md#contents-plugins, crates/jstream-core/README.md#contents-sources, crates/jstream-core/README.md#contents-motion, crates/jstream-core/README.md#contents-media, crates/jstream-core/README.md#contents-tests, crates/jstream-core/README.md#design, crates/jstream-core/README.md#timelines, crates/jstream-core/README.md#shows, crates/jstream-core/README.md#keyframe-tracks, crates/jstream-core/README.md#dependencies, crates/jstream-core/README.md#calls, crates/jstream-core/README.md#undo, crates/jstream-core/README.md#live-values, crates/jstream-core/README.md#program-scene, crates/jstream-core/README.md#privacy, crates/jstream-core/README.md#snapshots, crates/jstream-core/README.md#frame-sheets, crates/jstream-core/README.md#preview-streams, crates/jstream-core/README.md#device-cameras, crates/jstream-core/README.md#events, crates/jstream-core/README.md#drop-counts, crates/jstream-core/README.md#engine-load, crates/jstream-core/README.md#output-stats, crates/jstream-core/README.md#audio-routing, crates/jstream-core/README.md#outputs, crates/jstream-core/README.md#wasm-plugins, crates/jstream-core/README.md#locking, crates/jstream-core/README.md#logging, crates/jstream-core/README.md#audit-log, crates/jstream-core/README.md#collection-file, crates/jstream-core/README.md#runtime, docs/adr/0001-library-first-engine.md, docs/adr/0013-command-model.md, docs/adr/0030-studio-state-and-scene-switching.md, docs/adr/0032-live-edits-and-undo.md, crates/jstream-core/README.md#shared-values, docs/security/threat-model.md#lan-inputs

#![forbid(unsafe_code)]

mod action_bindings;
mod activity;
mod activity_log;
mod aim;
mod audio;
mod audio_sources;
mod audit;
mod camera_controls;
mod cameras;
mod cast;
mod chain;
mod channels;
mod clock;
mod codec_downloads;
mod collection;
mod data_triggers;
mod daw;
mod drawn_camera;
mod driven;
mod drops;
mod effect_packs;
mod engine;
mod events;
mod filter_assets;
mod filters;
mod follow;
mod forget;
mod frames;
mod gesture;
mod history;
mod jtunnel;
mod kinds;
mod lan;
mod live;
mod load;
mod model_uploads;
mod motion;
mod output_stats;
mod outputs;
mod pack_source;
mod pack_store;
mod plugins;
mod preview;
mod private_file;
mod profile;
mod projects;
mod ptz;
mod quality;
mod reactive;
mod recordings;
mod rendering_file;
mod resolution;
mod runtime;
mod sequences;
mod session;
mod slot;
mod snapshot;
mod sourced;
mod still;
mod studio;
mod tempo;
#[cfg(test)]
mod tests;
mod timelines;
mod transition;
mod value_bindings;
mod values;
mod warm_file;
mod warm_ready;
mod warp_aim;
mod youtube;

/// The threads whose panics the engine catches and reports itself, for an app's crash
/// hook to leave out of its reports (`jstream_crash::Program::handled`, #999): the
/// effect-pack loads (`jstream_effects::LOAD_THREAD`), where naga may panic on a pack's
/// untrusted WGSL and the pack then counts as one that failed to load.
pub const HANDLED_PANIC_THREADS: &[&str] = &[jstream_effects::LOAD_THREAD];

pub use audit::{
    AUDIT_FILE, AUDIT_FILE_OLD, AuditEntry, AuditFile, AuditMemory, AuditSink,
    DEFAULT_MAX_FILE_BYTES, MAX_CLIENT_NAME_BYTES, QUEUE_ENTRIES,
};
pub use collection::CollectionFileError;
pub use drops::{
    AudioBusDrops, AudioEncodeDrops, AudioInputDrops, DropSnapshot, DropSource, DropSourceId,
    FnDropSource, VideoEncodeDrops, audio_bus_drops, audio_encode_drops, audio_input_drops,
    capture_drops, output_packet_drops, render_tick_drops, video_encode_drops,
};
pub use engine::Engine;
pub use jtunnel::{AcceptedSender, JtunnelSetup, JtunnelStats, MAX_SENDERS};
pub use lan::is_lan;
pub use plugins::kinds::{CLAP_KIND_PREFIX, ClapKind, ClapScan};
pub use plugins::supervisor::{
    HostEvent, HostStatus, HostSupervisor, STOP_GRACE, SupervisorPolicy,
};
pub use projects::{MOVED_SUFFIX, recent_collections, rename_recent_collection};
pub use ptz::controller::{PtzController, PtzControllerSetup, PtzControllerTarget, PtzControllers};
pub use ptz::{PtzCamera, PtzSetup};
pub use runtime::{
    LinkState, LivePublish, OpenPublish, OutputStats, PublishError, RecordingPublish, RtmpPublish,
    connect_rtmp,
};
pub use session::InProcessControl;

pub use snapshot::SourceFrameError;
pub use youtube::{
    DAILY_QUOTA, HEALTH_INTERVAL, SIGN_IN_TIMEOUT, STATS_INTERVAL, STATS_SLOWDOWN, TOKEN_ACCOUNT,
    YoutubeSetup,
};

use std::sync::{Mutex, MutexGuard, PoisonError};

/// Locks `mutex`, ignoring poisoning. Every change under the engine's locks is computed
/// before it is committed (`Graph::apply` works on a copy and replaces the state only on
/// success), so a panic while a lock is held leaves the data consistent.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Why scenes can't be drawn on this machine, when no graphics adapter, hardware or
/// software, is offered: a host logs it at startup, before the first frame is asked for
/// (#1073). On Linux it names the software Vulkan driver to install. `None` when an
/// adapter is offered. It lists adapters without opening a device, which takes a few
/// milliseconds; call it once, not per frame.
pub fn no_adapter_warning() -> Option<String> {
    (!jstream_render::adapter_available()).then(|| {
        if cfg!(target_os = "linux") {
            format!(
                "no graphics adapter, so scenes can't be drawn. {}",
                jstream_render::NO_ADAPTER_HINT
            )
        } else {
            "no graphics adapter, so scenes can't be drawn".to_owned()
        }
    })
}

// The tests below sit at the crate root because RULES.md names them by path:
// `jstream_core::stale_expected_rev_is_rejected` (R-API-004) and
// `jstream_core::secrets_are_redacted` (R-SEC-001).

/// R-API-004: a batch whose `expected_rev` is stale fails with `rev_conflict`, carrying
/// both revisions, and applies nothing; the same batch at the current `rev` applies.
#[cfg(test)]
#[test]
fn stale_expected_rev_is_rejected() {
    tests::check_stale_expected_rev_is_rejected();
}

/// R-SEC-001: a stream key set through the protocol reaches the credential store and
/// nothing else the engine sends or logs.
#[cfg(test)]
#[test]
fn secrets_are_redacted() {
    tests::check_secrets_are_redacted();
}
