//! The JStream engine. [`Engine`] owns the collection's scene graph (`jstream-graph`)
//! and executes protocol calls against it: atomic edit batches with `expected_rev` and
//! idempotency keys, per-client undo and redo, queries, and output actions, with every
//! event fanned out to every
//! subscription. [`InProcessControl`] serves it through the `Control` trait in the same
//! process, one session per [`Engine::connect`]. Layer 5.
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
//! # Dependencies
//!
//! `jstream-protocol` (the messages), `jstream-control` (the `Control` trait),
//! `jstream-graph` (the collection and every edit rule), `jstream-media` (frames, the
//! canvas `FrameSize` and the media clock's time base), `jstream-render` (the snapshot and
//! the pipeline compositor), `jstream-platform` (backend traits the host injects, and the
//! capture counters a `stats.tick` reads), `jstream-audio` (the mixer and its drop
//! counters), `jstream-encode` (the H.264 and AAC sessions and their drop counters),
//! `jstream-mux` (FLV and fragmented MP4), `jstream-outputs` (the reconnecting RTMP
//! publisher and the recording file sink), `jstream-sources` (the built-in kinds: their
//! descriptors and the sources that draw them), `jstream-jtunnel` (JTunnel's packets and
//! the playout the JTunnel receiver drives), `jstream-plugin-proto` (the CLAP host
//! supervisor's block and control messages), `jstream-visca` (the VISCA commands, inquiries
//! and replies the PTZ heads exchange), `jstream-plugin-wasm` (the wasmtime host the WASM
//! automation plugins run on; optional, behind the `wasm-plugins` feature, which is on by
//! default), `jstream-cast` (the cast output's HLS window and session states), `serde` (the
//! derives of the installed plugins' file), `jstream-youtube` (Google sign-in and the Live
//! API client behind the YouTube commands and `youtube` outputs), `serde_json` (settings
//! values: the audio filter kinds' defaults, what the mixer kernels read from a filter's
//! settings, and the CLAP kinds' parameter defaults), `socket2` (the JTunnel receiver's
//! mDNS listener, which must set address reuse before it binds port 5353; already in the
//! tree under tokio with the same `all` feature), `png` (encodes the snapshot readback;
//! default features off, deflate stays pure Rust, allowed by), `thiserror`
//! (`SourceFrameError`), `futures-core` (the `Stream` trait of event streams), `arc-swap`
//! (the published render snapshot and the mixer thread's list of bus and source scopes),
//! `blake3` (the digests a quarantine keeps of each blamed shader, and a project's
//! stream-key scope, a hash of its path; already in the tree through `jstream-server`),
//! `jiff` (the local date and time a folder recording's file is named after; already in the
//! tree through `jstream-sources`), `tracing` (see *Logging*) and, on Windows only,
//! `jstream-platform-windows` (`create_private_file` and `check_private_file` for the audit
//! log and the collection file, `src/private_file.rs`; the GPU capture hardware test,
//! `src/tests/windows_gpu.rs`, compiled only with this crate's `hw-tests` feature, uses it
//! too). No async runtime: `output.start` blocks the call until the pipeline is up or has
//! failed, and `video.snapshot` runs on a plain thread. Dev-dependencies:
//! `jstream-control`'s `mock` feature and `jstream-protocol`'s `fixtures` feature (the
//! differential and parity tests), `jstream-platform`'s `fake` feature (the pipeline test
//! and `tests/scenarios.rs`, and the CLAP fake hosts), `jstream-youtube`'s `fake` feature
//! (`src/tests/youtube.rs`), `rusty-opus` (the JTunnel receiver's Opus test codes its
//! stream with its encoder), `jstream-browser`'s `fake` feature (the browser pages in
//! `src/tests/audio.rs`, and the page API's updates in `src/tests/page_api.rs`: a granted
//! page's visibility on program and preview, directly and through a nested scene, the two
//! scenes, only the values its grant covers and a removal, an update held to the next page
//! frame going out as the clock moves on, nothing more once nothing changes, and nothing at
//! all for a page without the grant; and a page given a bus reading `null`, then its levels
//! and bands while an output runs, then `null` again; and a page granted live data reading
//! its sender's keys as they land, and a key that goes as `null`), `jstream-crash` (the
//! crash redaction's `Secrets` fed by the YouTube secret hook, in `src/tests/youtube.rs`),
//! `zune-jpeg` (decoding the preview's JPEG pictures in tests), `insta` (the built-in
//! kinds' snapshot, `schema/kinds.snap`), `wat` (the text-format test plugins of
//! `src/tests/automation.rs`), `jstream-midi` (the MIDI messages `src/reactive.rs`'s tests
//! feed the MIDI modifiers) and `jstream-mcp` (`tests/mcp.rs`); the tests also use
//! `serde_json` for settings values and saved collection files. All of them are in lower
//! layers (R-ARCH-002), and none of the clients depends on this crate.
//!
//! # Logging
//!
//! Spans and events go through `tracing` (R-RS-005); the crate installs no subscriber, the
//! host app does. Each session has an `info` span `session`, which records `client_id` once
//! `hello` succeeds; its `hello`, its calls and its drop are entered in it, and a session
//! created inside another span (the server's `connection`) nests under that one. Each call
//! runs in an `info` span `command` with the command's name (`batch`, or the action's or
//! query's name), `client_id` and the session's `request_id`. The outcome is logged after
//! the engine's lock is released: `info` for an output action (with `output_id`, and the
//! error code when it fails), `debug` for everything else (the new `rev`, or the error
//! code). A refused `hello`, with the client's name and protocol version, and a call before
//! `hello` are `debug`. Only names, IDs, revisions and error codes are logged, never a
//! call's arguments (R-SEC-001). A timeline's cues are not calls, so they log nothing:
//! `timeline.cue_fired` reports each, with its error. A running show's effects aren't calls
//! either and log nothing; `show.changed` reports what the show did. A CLAP scan, at start
//! or from `plugin.clap_rescan`, logs a `warn` for each file it couldn't read (its path and
//! the host's error) and an `info` with how many effects it found. A `tempo.*` value the
//! shared values refuse is a `debug`, and a `jstream-tempo` thread that can't start a
//! `warn`, as is a `jstream-jtunnel-events` thread that can't start (`jtunnel.senders`
//! still answers; only its event is missing), a `jstream-cast-scan` thread that can't start
//! or a scan whose socket fails (`cast.devices` then lists no new devices), and a cast that
//! opens logs an `info` with the device's name and address. A `jstream-values` thread that
//! can't start is a `warn`; the value bindings, channels, MIDI action bindings and data
//! triggers then wait for the next batch or channel action to start it. An action a MIDI
//! binding or a data trigger runs logs as any call does, its failure at `debug` with the
//! error code. A source that can't be started logs a `warn` with its ID, kind and error,
//! which names the file by the path its setting holds, as `source.sizes` reports it; a
//! model that leaves part of its file out logs a `warn` with its path and what it leaves
//! out (`jstream-sources`), and a browser page that didn't load a `warn` with CEF's error
//! code, the HTTP status and the sentence `source.sizes` reports, once each time the reason
//! changes and never with its URL (`jstream-browser`). A video filter's file that fails to
//! load logs a `warn` with its root, path and reason, the sentence `filter.assets` reports.
//! A device starting or stopping to feed a phone camera is an `info` with the source's ID
//! (and the channel when it starts); a `jstream-camera` decoder thread that can't start is
//! a `warn`, as is a decoder that won't open for its pictures, and a picture that doesn't
//! decode is a `debug`. Frames are never logged.
//!
//! Docs: crates/jstream-core/README.md, docs/ARCHITECTURE.md#crate-map

#![forbid(unsafe_code)]

mod action_bindings;
mod activity;
mod activity_log;
mod aim;
mod audio;
mod audio_sources;
mod audio_triggers;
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
mod pilot;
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
