//! Drop counters for `stats.tick` (R-RT-004).
//!
//! Each stage already counts its own drops. This module does not count again: a
//! [`DropSource`] reads a stage's running total, and [`Engine::emit_stats_tick`](crate::Engine::emit_stats_tick)
//! sums the sources into one event. The media pipeline registers a source per stage
//! when it builds the chain. Until then a host, or a test, can register the same
//! sources against the stages and fakes that exist now.
//!
//! A source's `drops` runs on the control thread. It must only load atomics (or take
//! locks no real-time thread waits on), must not call back into the engine, and must
//! not panic.
//!
//! # Drop counts
//!
//! R-RT-004 says overload drops are counted and reported in `stats.tick`. The stages
//! already count. The engine does not count a second time. The `output.start` or preview
//! stream (see Preview streams) that opens the program stage registers its sources
//! (capture, render, mixer inputs, mix bus) and starts a sampler thread, `jstream-stats`,
//! that calls [`Engine::emit_stats_tick`](src/engine.rs) about once a second. Each encoder
//! session registers its two sources (input and subscriber drops) when it opens, and each
//! output its own (muxer, stop drain, publish link) when it starts, so a tick sums every
//! running output. The sampler is not a real-time thread. Removing a source latches its
//! last totals so the next tick does not shrink. When the last output stops, the program
//! stage joins the sampler and emits one final tick, so the run's last drops are reported
//! when it stops (before `stopped`, or after `failed`). `seq` starts at 1. Registering two
//! sources for the same drop adds it twice.
//!
//! A source reports running totals. The tick is the sum, so a client subtracts the previous
//! tick.
//!
//! A mixer input's source also reports its own counters (`DropSource::audio_input`), so
//! `profile.get`'s `mixer` sums the inputs' underruns and drops, removed inputs' latched
//! with the rest.
//!
//! What each stage contributes:
//!
//! | Stage | Read from | Fields |
//! |---|---|---|
//! | Capture mailbox | the frames a stream replaced (`CaptureStats::frames_skipped`) beside a read that took no new frame (`Pace` in [`runtime/captures.rs`](src/runtime/captures.rs)), a device's once across its captures, published by the render thread | `capture_frames` |
//! | Render loop | ticks skipped to catch up with the media clock, and frames an output's or a virtual camera's readback missed, published by the render thread; a picture only preview streams take counts in `profile.get`'s `preview_skipped` instead, as no output missed it | `render_ticks` |
//! | Mixer input | overrun and late frames, each input while it records | `audio_frames` |
//! | Mix bus | frames skipped when the mixer falls behind the clock | `audio_frames` |
//! | Encode ring | frames dropped for the GPU encoder sessions because a queued or encoding frame still holds every encode target, or because the GPU has not finished the conversions of two earlier ticks, one per such session, published by the render thread | `encode_frames` |
//! | Video encode session | input drops (`dropped_queue_full` + `dropped_encoder_busy`) | `encode_frames` |
//! | Audio encode session | the same input drops | `encode_blocks` |
//! | Encode subscriber queue | `subscriber_drops` | `output_packets` |
//! | Muxer | a packet the FLV tagger rejects | `output_packets` |
//! | Stop drain | packets still queued when a stop's drain deadline passes, or when a send fails while stopping, dropped by the output thread, or by the stop when it leaves that thread behind | `output_packets` |
//! | Publish link | tags the publish target dropped while its link was down (`LivePublish::dropped`; for RTMP, `ReconnectStats::dropped`), published by the output thread | `output_packets` |
//!
//! A render tick that falls a whole period or more behind the clock is not drawn late: the
//! loop skips to the current tick, stamps the frame with it and counts the skipped ticks in
//! `render_ticks`, so video stays on the clock that stamps audio (R-RT-004). Both
//! render-thread counters count base ticks (1/30 s by default, 1/60 s when the collection
//! opts into it), whatever the video mixes' rates: `render_ticks` counts every skipped base
//! tick, including ones on which no mix was due. The ticks a mix's first draw runs over are
//! the exception when nothing but preview pictures was drawn beside it on that tick: no
//! output had been owed a frame, so none was dropped, and the next tick is drawn at the
//! clock (Runtime, `Frames::only_primed`). The capture mailbox is read only on ticks that
//! draw, and a frame a capture replaced between two reads counts in `capture_frames` only
//! when a read beside it took no new frame, so the canvas repeated a frame it could have
//! shown. A capture faster than the canvas (a 60 fps webcam on a 30 fps canvas), or than
//! mixes that all have a divisor above 1, replaces frames no tick could show, and those are
//! not drops. Captures of one device in different formats read the same frames, so a drop
//! of the device counts once. There is no separate output queue in front of the network.
//! Underruns, device gaps and encoder gap-fill silence are not drops: the mixer plays
//! silence for them, and the late or overwritten frames are already in `audio_frames`. A
//! late plugin block is the same kind of audio drop; the mixer does not count it yet, and
//! when it does that total belongs in `audio_frames`. The capture cell is a
//! [`DropSnapshot`](src/drops.rs) (atomics only, R-RT-003). Encode sessions and mixer
//! handles are shared, and their sources load the counters those handles expose. `drops`
//! runs on the sampler thread and must not call back into the engine. The fake capture
//! generates a frame when it is read, so it does not simulate mailbox skips.

use crate::lock;
use crate::profile::InputTotals;
use jstream_audio::{BusControl, BusStats, InputControl, InputStats};
use jstream_encode::{AudioSession, SessionStats, VideoSession};
use jstream_protocol::DropCounts;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Reads one stage's running drop totals.
///
/// Called on the control thread when a `stats.tick` is taken. The pipeline registers
/// one source per stage; two sources that report the same drop would add it twice.
pub trait DropSource: Send + Sync {
    /// Running totals since this stage started. Fields it does not count stay 0.
    fn drops(&self) -> DropCounts;

    /// An audio input's own counters, for `profile.get`'s mixer (protocol 0.92):
    /// `None` for every other stage.
    fn audio_input(&self) -> Option<InputStats> {
        None
    }
}

/// A [`DropSource`] built from a closure, for a stage whose handle the pipeline owns.
pub struct FnDropSource<F>(F);

impl<F> FnDropSource<F>
where
    F: Fn() -> DropCounts + Send + Sync,
{
    /// A source that reports whatever `read` returns.
    pub fn new(read: F) -> Self {
        Self(read)
    }
}

impl<F> DropSource for FnDropSource<F>
where
    F: Fn() -> DropCounts + Send + Sync,
{
    fn drops(&self) -> DropCounts {
        self.0()
    }
}

/// Identifies a source registered with an engine, so the pipeline can remove it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DropSourceId(u64);

/// The sources registered with one engine, and the totals of sources that were removed.
#[derive(Default)]
pub(crate) struct DropLedger {
    next_id: u64,
    sources: BTreeMap<u64, Arc<dyn DropSource>>,
    /// Last sample of every source that has been removed. Removing a finished stage
    /// must not make the running total fall.
    residual: DropCounts,
    /// The same for the audio inputs' own counters.
    residual_inputs: InputTotals,
}

impl DropLedger {
    pub(crate) fn add(&mut self, source: impl DropSource + 'static) -> DropSourceId {
        self.next_id = self.next_id.saturating_add(1);
        let id = DropSourceId(self.next_id);
        self.sources.insert(id.0, Arc::new(source));
        id
    }

    /// Forgets `id`, keeping the total it reported. An unknown id does nothing.
    pub(crate) fn remove(&mut self, id: DropSourceId) {
        if let Some(source) = self.sources.remove(&id.0) {
            self.residual = self.residual.saturating_add(source.drops());
            if let Some(stats) = source.audio_input() {
                self.residual_inputs = add_input(self.residual_inputs, stats);
            }
        }
    }

    /// The audio inputs' running totals: every input's, removed ones included.
    pub(crate) fn input_totals(&self) -> InputTotals {
        self.sources
            .values()
            .filter_map(|source| source.audio_input())
            .fold(self.residual_inputs, add_input)
    }

    pub(crate) fn sample(&self) -> DropCounts {
        self.sources.values().fold(self.residual, |total, source| {
            total.saturating_add(source.drops())
        })
    }
}

fn add_input(totals: InputTotals, stats: InputStats) -> InputTotals {
    InputTotals {
        underrun_frames: totals.underrun_frames.saturating_add(stats.underrun_frames),
        dropped_frames: totals
            .dropped_frames
            .saturating_add(stats.overrun_frames.saturating_add(stats.late_frames)),
    }
}

/// Lock-free cell a real-time thread publishes its running totals into.
///
/// Capture streams, the render loop and the output queue are not shared with the
/// control thread. The thread that owns them copies its counters here once per tick;
/// the control thread reads the cell when it emits `stats.tick`. [`publish`](Self::publish)
/// only stores atomics, so it never waits on the control plane (R-RT-003). A reader can
/// observe a mix of two publishes. Each field is a running total, so when the publisher
/// only increases them the mix lies between the two samples.
#[derive(Clone, Debug, Default)]
pub struct DropSnapshot {
    inner: Arc<Snapshot>,
}

#[derive(Debug, Default)]
struct Snapshot {
    capture_frames: AtomicU64,
    audio_frames: AtomicU64,
    render_ticks: AtomicU64,
    encode_frames: AtomicU64,
    encode_blocks: AtomicU64,
    output_packets: AtomicU64,
}

impl DropSnapshot {
    /// A cell whose totals are all zero.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces the published totals with `drops`.
    pub fn publish(&self, drops: DropCounts) {
        let store = |slot: &AtomicU64, value: u64| slot.store(value, Ordering::Relaxed);
        store(&self.inner.capture_frames, drops.capture_frames);
        store(&self.inner.audio_frames, drops.audio_frames);
        store(&self.inner.render_ticks, drops.render_ticks);
        store(&self.inner.encode_frames, drops.encode_frames);
        store(&self.inner.encode_blocks, drops.encode_blocks);
        store(&self.inner.output_packets, drops.output_packets);
    }
}

impl DropSource for DropSnapshot {
    fn drops(&self) -> DropCounts {
        let load = |slot: &AtomicU64| slot.load(Ordering::Relaxed);
        DropCounts {
            capture_frames: load(&self.inner.capture_frames),
            audio_frames: load(&self.inner.audio_frames),
            render_ticks: load(&self.inner.render_ticks),
            encode_frames: load(&self.inner.encode_frames),
            encode_blocks: load(&self.inner.encode_blocks),
            output_packets: load(&self.inner.output_packets),
        }
    }
}

/// Capture frames dropped: frames a capture replaced that the canvas could have shown,
/// because it repeated the capture's last frame beside them. A capture faster than the
/// canvas replaces frames the canvas could never show; those are not drops (#1555).
#[must_use]
pub fn capture_drops(frames: u64) -> DropCounts {
    DropCounts {
        capture_frames: frames,
        ..DropCounts::default()
    }
}

/// Video frames an encoder session dropped on the way in, and packets its subscribers lost.
///
/// `dropped_queue_full` and `dropped_encoder_busy` are input drops. `subscriber_drops`
/// are output drops: each subscriber is one output's packet queue. Silence is not a
/// drop; a video session has none.
#[must_use]
pub fn video_encode_drops(stats: SessionStats) -> DropCounts {
    DropCounts {
        encode_frames: stats
            .dropped_queue_full
            .saturating_add(stats.dropped_encoder_busy),
        output_packets: stats.subscriber_drops,
        ..DropCounts::default()
    }
}

/// Audio blocks an encoder session dropped on the way in, and packets its subscribers lost.
///
/// Gap-fill silence (`silence_frames`) covers a drop so the stream stays in time. It is
/// not itself a drop.
#[must_use]
pub fn audio_encode_drops(stats: SessionStats) -> DropCounts {
    DropCounts {
        encode_blocks: stats
            .dropped_queue_full
            .saturating_add(stats.dropped_encoder_busy),
        output_packets: stats.subscriber_drops,
        ..DropCounts::default()
    }
}

/// Audio frames an input dropped by overwriting its ring or by arriving too late.
///
/// Underruns, device gaps and frames dropped before the input anchored are silence the
/// mixer plays, not frames it threw away, so they are not included.
#[must_use]
pub fn audio_input_drops(stats: InputStats) -> DropCounts {
    DropCounts {
        audio_frames: stats.overrun_frames.saturating_add(stats.late_frames),
        ..DropCounts::default()
    }
}

/// Engine frames the mixer skipped because it fell behind the clock.
#[must_use]
pub fn audio_bus_drops(stats: BusStats) -> DropCounts {
    DropCounts {
        audio_frames: stats.skipped_frames,
        ..DropCounts::default()
    }
}

/// Render ticks skipped because the render loop fell a whole period or more behind
/// the media clock (a slow composite, or the thread not being scheduled).
///
/// The pipeline's render loop skips to the current tick and publishes this running
/// total, beside the capture mailbox's skips, through its [`DropSnapshot`].
#[must_use]
pub fn render_tick_drops(ticks: u64) -> DropCounts {
    DropCounts {
        render_ticks: ticks,
        ..DropCounts::default()
    }
}

/// Video frames the render thread dropped for the GPU encoder sessions because a queued
/// or encoding frame still held every encode target, or because the GPU had not
/// finished the conversions of two earlier ticks.
#[must_use]
pub fn encode_frame_drops(frames: u64) -> DropCounts {
    DropCounts {
        encode_frames: frames,
        ..DropCounts::default()
    }
}

/// Packets an output's own queue dropped.
///
/// Distinct from [`video_encode_drops`] / [`audio_encode_drops`], which already count
/// the encoder fan-out's subscriber queue. The output queue in front of the network
/// is not built yet; the output thread will publish this count.
#[must_use]
pub fn output_packet_drops(packets: u64) -> DropCounts {
    DropCounts {
        output_packets: packets,
        ..DropCounts::default()
    }
}

/// A video encode session's counters, read without stopping its thread.
pub struct VideoEncodeDrops {
    session: Arc<VideoSession>,
}

impl VideoEncodeDrops {
    /// Reports `session`'s counters. The session is shared (`Arc`) with every output
    /// that uses it.
    #[must_use]
    pub fn new(session: Arc<VideoSession>) -> Self {
        Self { session }
    }
}

impl DropSource for VideoEncodeDrops {
    fn drops(&self) -> DropCounts {
        video_encode_drops(self.session.stats())
    }
}

/// An audio encode session's counters, read without stopping its thread.
pub struct AudioEncodeDrops {
    session: Arc<AudioSession>,
}

impl AudioEncodeDrops {
    /// Reports `session`'s counters.
    #[must_use]
    pub fn new(session: Arc<AudioSession>) -> Self {
        Self { session }
    }
}

impl DropSource for AudioEncodeDrops {
    fn drops(&self) -> DropCounts {
        audio_encode_drops(self.session.stats())
    }
}

/// One mixer input's overrun and late frames.
pub struct AudioInputDrops {
    input: InputControl,
}

impl AudioInputDrops {
    /// Reports `input`'s counters. The handle is cheap to clone; the audio thread is
    /// not disturbed.
    #[must_use]
    pub fn new(input: InputControl) -> Self {
        Self { input }
    }
}

impl DropSource for AudioInputDrops {
    fn drops(&self) -> DropCounts {
        audio_input_drops(self.input.stats())
    }

    fn audio_input(&self) -> Option<InputStats> {
        Some(self.input.stats())
    }
}

/// The mix bus's skipped frames.
pub struct AudioBusDrops {
    bus: BusControl,
}

impl AudioBusDrops {
    /// Reports `bus`'s counters.
    #[must_use]
    pub fn new(bus: BusControl) -> Self {
        Self { bus }
    }
}

impl DropSource for AudioBusDrops {
    fn drops(&self) -> DropCounts {
        audio_bus_drops(self.bus.stats())
    }
}

/// Removes its sources when the pipeline stops, latching their last totals.
pub(crate) struct DropGuard {
    ledger: Arc<Mutex<DropLedger>>,
    ids: Vec<DropSourceId>,
}

impl DropGuard {
    pub(crate) fn new(ledger: Arc<Mutex<DropLedger>>, ids: Vec<DropSourceId>) -> Self {
        Self { ledger, ids }
    }
}

impl Drop for DropGuard {
    fn drop(&mut self) {
        let mut ledger = lock_ledger(&self.ledger);
        for id in self.ids.drain(..) {
            ledger.remove(id);
        }
    }
}

/// The engine's ledger. Separate from the engine lock: sampling a source must not run
/// while that lock is held, and a source must not need it.
pub(crate) type Ledger = Mutex<DropLedger>;

/// Locks the ledger the way the engine locks its state.
pub(crate) fn lock_ledger(ledger: &Ledger) -> std::sync::MutexGuard<'_, DropLedger> {
    lock(ledger)
}

#[cfg(test)]
mod tests {
    use super::{
        audio_encode_drops, capture_drops, output_packet_drops, render_tick_drops,
        video_encode_drops,
    };
    use jstream_encode::SessionStats;
    use jstream_protocol::DropCounts;

    #[test]
    fn stage_counters_map_onto_distinct_fields() {
        let capture = capture_drops(4);
        let video = video_encode_drops(SessionStats {
            dropped_queue_full: 2,
            dropped_encoder_busy: 3,
            subscriber_drops: 5,
            silence_frames: 100,
            ..SessionStats::default()
        });
        let audio = audio_encode_drops(SessionStats {
            dropped_queue_full: 1,
            subscriber_drops: 2,
            silence_frames: 48,
            ..SessionStats::default()
        });
        let sum = capture
            .saturating_add(video)
            .saturating_add(audio)
            .saturating_add(render_tick_drops(2))
            .saturating_add(output_packet_drops(9));
        assert_eq!(
            sum,
            DropCounts {
                capture_frames: 4,
                audio_frames: 0,
                render_ticks: 2,
                encode_frames: 5,
                encode_blocks: 1,
                output_packets: 16,
            }
        );
        assert_eq!(video.encode_blocks, 0);
        assert_eq!(audio.encode_frames, 0);
    }
}
