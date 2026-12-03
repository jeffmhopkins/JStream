//! Each running output's live stats for `stats.tick` (protocol 0.57): what it has sent
//! and lost since its start, its bitrate over the last few seconds, and its health.
//!
//! The output thread counts what it hands its muxer into [`SentCounters`], and the
//! pipeline registers one [`OutputMeter`] per running output, whose `read` gathers that
//! with the output's drop counters. Like a [`DropSource`](crate::DropSource), `read`
//! only loads atomics or takes locks no real-time thread waits on. The engine's stats
//! thread samples every meter about once a second, outside the collection lock, and
//! keeps the last ten seconds of samples here to work out `kbps` and `health`.
//!
//! # Output stats
//!
//! Each tick also lists every running output's live stats (`output_stats.rs`). The output
//! thread counts each packet the muxer takes while the publish link is `active` into its
//! `SentCounters` (two relaxed atomic adds: the bytes, and a frame for video), so a link
//! that is down sends nothing and its tags count as the link's drops instead. A link that
//! came back but isn't stable yet is still `reconnecting`: its packets reach the server,
//! but they aren't counted as sent either. A video frame handed over while the link isn't
//! `active` also adds to a third counter, which only the health reads, so a flapping server
//! stays `poor`. The link state is the one the output thread's previous pass read, so a
//! pass's packets count by the link before it changed, in both directions: every packet of
//! the pass in which the link drops, video and audio, counts as sent, and the video frame
//! of the pass in which it becomes `active` again counts as lost, though it reached the
//! server. `output.start` registers an `OutputMeter` for the run once it is armed, with its
//! uptime counted from when the engine received the `output.start` (before the start waits
//! for an earlier one, opens the destination and starts the program stage), whose read
//! gathers those counts with the output's drops: its video encode session's queue-full and
//! busy drops counted from when the meter was armed (a shared session may have dropped
//! frames for an earlier output), and the video subscriber's losses, for `dropped_frames`;
//! the audio subscriber's losses, the output thread's own drops and the publish link's, for
//! `dropped_packets`. The meters are on their own lock, which the stats thread takes after
//! the drop ledger and before the collection lock, and never with it. Each meter keeps the
//! samples of the last ten seconds: `kbps` is the bytes since the newest sample at least
//! four seconds old (`RATE_WINDOW`, or the oldest kept while the run is younger) over the
//! time between them, so a keyframe's burst doesn't swing a steady stream's rate, and
//! `health` compares the newest sample with the one at the window's start (`waiting` until
//! a video frame was sent, `good` with nothing new lost, `poor` with 2% or more of the
//! video frames lost, `fair` otherwise). Lost video frames there are the `dropped_frames`
//! and the frames handed over while the link isn't `active`, so an outage keeps the output
//! `poor` until it leaves the window, not just while it reconnects. Under the collection
//! lock the engine then makes an output that is `reconnecting` `poor`. The stop drops the
//! meter with the output's drop guard, so the next tick leaves the output out. A virtual
//! camera output has no meter yet.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jstream_protocol::{OutputHealth, OutputId, OutputStatsInfo};

use crate::lock;

/// How far back `health` looks.
const WINDOW: Duration = Duration::from_secs(10);

/// How far back `kbps` looks: two keyframe intervals at the usual 2 s, so a keyframe's
/// burst doesn't swing a steady stream's rate from one tick to the next (#1693).
const RATE_WINDOW: Duration = Duration::from_secs(4);

/// The share of video frames lost over [`WINDOW`], in parts per ten thousand, at and
/// above which an output is `poor`: 2%.
const POOR_PER_10K: u64 = 200;

/// What the output thread has handed its muxer this run while the link was up, and the
/// video frames it handed it while the link was not active: dropped by the publish
/// target, or delivered on a link that isn't stable yet.
#[derive(Debug, Default)]
pub(crate) struct SentCounters {
    bytes: AtomicU64,
    frames: AtomicU64,
    link_lost_frames: AtomicU64,
}

impl SentCounters {
    /// Counts one packet of `bytes` the muxer took: a video frame when `video`.
    pub(crate) fn add(&self, bytes: usize, video: bool) {
        let bytes = u64::try_from(bytes).unwrap_or(u64::MAX);
        self.bytes.fetch_add(bytes, Ordering::Relaxed);
        if video {
            self.frames.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Counts one video frame the muxer took while the link was not active: dropped by
    /// the publish target, and so already in the link's dropped packets, or delivered
    /// on a link that came back but isn't stable yet, which keeps a flapping server
    /// `poor`. This is for the health, which weighs lost video frames (#994).
    pub(crate) fn lose_on_link(&self) {
        self.link_lost_frames.fetch_add(1, Ordering::Relaxed);
    }

    /// The bytes and video frames sent so far, and the video frames lost on the link.
    pub(crate) fn read(&self) -> (u64, u64, u64) {
        (
            self.bytes.load(Ordering::Relaxed),
            self.frames.load(Ordering::Relaxed),
            self.link_lost_frames.load(Ordering::Relaxed),
        )
    }
}

/// One reading of a running output's counters: running totals for this run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct OutputSample {
    pub(crate) bytes: u64,
    pub(crate) frames: u64,
    pub(crate) dropped_frames: u64,
    pub(crate) dropped_packets: u64,
    /// Video frames handed over while the link was not active, counted as lost frames
    /// by the health only: those the publish target dropped are also in
    /// `dropped_packets`, and those it delivered on a link not yet stable are in neither.
    pub(crate) link_lost_frames: u64,
}

/// Reads one running output's counters.
pub(crate) type ReadSample = Box<dyn Fn() -> OutputSample + Send + Sync>;

/// One running output's meter and its recent samples.
struct OutputMeter {
    output_id: OutputId,
    started: Instant,
    read: ReadSample,
    /// The samples of the last [`WINDOW`], oldest first, and the one just before it.
    history: VecDeque<(Instant, OutputSample)>,
}

impl OutputMeter {
    /// Reads the counters at `now`, keeps the sample, and reports them.
    fn sample(&mut self, now: Instant) -> OutputStatsInfo {
        let sample = (self.read)();
        // The rate's base: the newest sample at least `RATE_WINDOW` old, else the
        // oldest kept, else the run's start, which counts from zero.
        let since = self
            .history
            .iter()
            .rev()
            .find(|(at, _)| now.saturating_duration_since(*at) >= RATE_WINDOW)
            .or_else(|| self.history.front())
            .copied();
        self.history.push_back((now, sample));
        // Keep one sample at or before the window's start, so the window has a base.
        while self.history.len() > 2
            && self
                .history
                .get(1)
                .is_some_and(|(at, _)| now.saturating_duration_since(*at) >= WINDOW)
        {
            self.history.pop_front();
        }
        let (since, base) = since.unwrap_or((self.started, OutputSample::default()));
        let kbps = kbps(sample.bytes.saturating_sub(base.bytes), now - since);
        // The window's base: the first sample of a run counts from zero.
        let oldest = match self.history.front() {
            Some((_, oldest)) if self.history.len() > 1 => *oldest,
            _ => OutputSample::default(),
        };
        OutputStatsInfo {
            output_id: self.output_id.clone(),
            uptime_ms: millis(now.saturating_duration_since(self.started)),
            bytes: sample.bytes,
            frames: sample.frames,
            kbps,
            dropped_frames: sample.dropped_frames,
            dropped_packets: sample.dropped_packets,
            health: health(&oldest, &sample),
        }
    }
}

/// Every running output's meter, on its own lock: taken by the stats thread before the
/// collection lock and never with it, and by the pipeline to add or remove a meter.
#[derive(Default)]
pub(crate) struct OutputMeters {
    next_id: u64,
    meters: BTreeMap<u64, OutputMeter>,
}

impl OutputMeters {
    /// Starts metering `output_id`'s run, which began at `started`.
    pub(crate) fn add(&mut self, output_id: OutputId, started: Instant, read: ReadSample) -> u64 {
        self.next_id = self.next_id.saturating_add(1);
        self.meters.insert(
            self.next_id,
            OutputMeter {
                output_id,
                started,
                read,
                history: VecDeque::new(),
            },
        );
        self.next_id
    }

    /// Stops metering. An unknown id does nothing.
    pub(crate) fn remove(&mut self, id: u64) {
        self.meters.remove(&id);
    }

    /// Samples every running output at `now`, by output ID.
    pub(crate) fn sample(&mut self, now: Instant) -> Vec<OutputStatsInfo> {
        let mut outputs: Vec<_> = self
            .meters
            .values_mut()
            .map(|meter| meter.sample(now))
            .collect();
        outputs.sort_by(|a, b| a.output_id.cmp(&b.output_id));
        outputs
    }
}

/// Removes its meter when dropped: held by the running output.
pub(crate) struct MeterGuard {
    meters: Arc<Mutex<OutputMeters>>,
    id: u64,
}

impl MeterGuard {
    pub(crate) fn new(meters: Arc<Mutex<OutputMeters>>, id: u64) -> Self {
        Self { meters, id }
    }
}

impl Drop for MeterGuard {
    fn drop(&mut self) {
        lock(&self.meters).remove(self.id);
    }
}

/// `bytes` over `elapsed` in kilobits a second, rounded to the nearest, or 0 over no
/// time.
fn kbps(bytes: u64, elapsed: Duration) -> u32 {
    let ms = elapsed.as_millis();
    if ms == 0 {
        return 0;
    }
    // bits / ms = kbit / s.
    let kbps = (u128::from(bytes) * 8 + ms / 2) / ms;
    u32::try_from(kbps).unwrap_or(u32::MAX)
}

/// The output's health from its counters at the window's start and now. The engine
/// makes a running output `poor` while its link reconnects, which this doesn't see.
/// Video frames lost while the link was down count as lost frames, so an outage keeps
/// the output `poor` until it leaves the window, not just while it lasts (#994).
fn health(start: &OutputSample, now: &OutputSample) -> OutputHealth {
    if now.frames == 0 {
        return OutputHealth::Waiting;
    }
    let lost = now
        .dropped_frames
        .saturating_sub(start.dropped_frames)
        .saturating_add(now.link_lost_frames.saturating_sub(start.link_lost_frames));
    let other = now.dropped_packets.saturating_sub(start.dropped_packets);
    let sent = now.frames.saturating_sub(start.frames);
    if lost == 0 && other == 0 {
        return OutputHealth::Good;
    }
    let total = sent.saturating_add(lost);
    if lost > 0 && lost.saturating_mul(10_000) >= total.saturating_mul(POOR_PER_10K) {
        OutputHealth::Poor
    } else {
        OutputHealth::Fair
    }
}

fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::{OutputMeters, OutputSample, SentCounters, health, kbps};
    use jstream_protocol::{OutputHealth, OutputId};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    fn sample(frames: u64, dropped_frames: u64, dropped_packets: u64) -> OutputSample {
        OutputSample {
            bytes: 0,
            frames,
            dropped_frames,
            dropped_packets,
            link_lost_frames: 0,
        }
    }

    #[test]
    fn kbps_is_bits_over_milliseconds() {
        assert_eq!(kbps(750_000, Duration::from_secs(1)), 6_000);
        assert_eq!(kbps(1_000, Duration::from_millis(1_500)), 5);
        assert_eq!(kbps(1_000, Duration::ZERO), 0);
    }

    #[test]
    fn health_follows_the_windows_losses() {
        let start = sample(1_000, 4, 2);
        // No video frame yet.
        assert_eq!(
            health(&sample(0, 0, 0), &sample(0, 0, 0)),
            OutputHealth::Waiting
        );
        // Nothing new lost in the window, though earlier drops are in the totals.
        assert_eq!(health(&start, &sample(1_600, 4, 2)), OutputHealth::Good);
        // One audio packet lost.
        assert_eq!(health(&start, &sample(1_600, 4, 3)), OutputHealth::Fair);
        // 11 of 600 frames: under 2%.
        assert_eq!(health(&start, &sample(1_589, 15, 2)), OutputHealth::Fair);
        // 12 of 600: 2%.
        assert_eq!(health(&start, &sample(1_588, 16, 2)), OutputHealth::Poor);
        // Everything lost: nothing sent in the window.
        assert_eq!(health(&start, &sample(1_000, 64, 2)), OutputHealth::Poor);
    }

    /// Video frames the publish target dropped while its link was down count toward
    /// the health like encoder drops, though `dropped_frames` leaves them out: a
    /// two-second outage keeps the output `poor` after it reconnects, until the outage
    /// leaves the window (#994).
    #[test]
    fn video_lost_on_the_link_counts_toward_the_health() {
        let start = sample(1_000, 0, 0);
        let outage = |frames, lost| OutputSample {
            link_lost_frames: lost,
            ..sample(frames, 0, lost)
        };
        // 60 of 300 frames lost on the link: poor, though no frame was dropped before
        // the muxer.
        assert_eq!(health(&start, &outage(1_240, 60)), OutputHealth::Poor);
        // 5 of 300: under 2%, so fair.
        assert_eq!(health(&start, &outage(1_295, 5)), OutputHealth::Fair);
        // Lost before the window: good again.
        let earlier = OutputSample {
            link_lost_frames: 60,
            ..sample(1_000, 0, 60)
        };
        assert_eq!(health(&earlier, &outage(1_300, 60)), OutputHealth::Good);
    }

    /// The meter reports running totals, the bitrate since the previous sample, and a
    /// health that forgets losses older than the window.
    #[test]
    fn a_meter_reports_rate_and_a_ten_second_health() {
        let sent = Arc::new(SentCounters::default());
        let dropped = Arc::new(Mutex::new(0u64));
        let mut meters = OutputMeters::default();
        let started = Instant::now();
        let read = {
            let (sent, dropped) = (Arc::clone(&sent), Arc::clone(&dropped));
            Box::new(move || {
                let (bytes, frames, link_lost_frames) = sent.read();
                OutputSample {
                    bytes,
                    frames,
                    dropped_frames: *dropped.lock().expect("lock"),
                    dropped_packets: link_lost_frames,
                    link_lost_frames,
                }
            })
        };
        let id = meters.add(OutputId::new("out_1"), started, read);
        let at = |s: u64| started + Duration::from_secs(s);

        let first = meters.sample(at(1));
        assert_eq!(first.len(), 1);
        assert_eq!(first[0].uptime_ms, 1_000);
        assert_eq!(first[0].kbps, 0);
        assert_eq!(first[0].health, OutputHealth::Waiting);

        // 60 frames of 12,500 bytes a second: 6 Mbps.
        let send = |frames: u64| {
            for _ in 0..frames {
                sent.add(12_500, true);
            }
        };
        send(60);
        let second = &meters.sample(at(2))[0];
        assert_eq!(second.kbps, 6_000);
        assert_eq!(second.frames, 60);
        assert_eq!(second.health, OutputHealth::Good);

        // A burst of drops, then ten clean seconds.
        send(30);
        *dropped.lock().expect("lock") = 30;
        assert_eq!(meters.sample(at(3))[0].health, OutputHealth::Poor);
        for s in 4..13 {
            send(60);
            assert_eq!(meters.sample(at(s))[0].health, OutputHealth::Poor, "{s}s");
        }
        send(60);
        let clean = &meters.sample(at(13))[0];
        assert_eq!(clean.health, OutputHealth::Good);
        assert_eq!(clean.dropped_frames, 30);
        assert_eq!(clean.uptime_ms, 13_000);

        meters.remove(id);
        assert!(meters.sample(at(14)).is_empty());
    }

    /// A steady 8 Mbps stream with a keyframe every 2 s sends unevenly from one second
    /// to the next; its rate is taken over four seconds, so it reads 8 Mbps every tick
    /// once four have passed (#1693).
    #[test]
    fn a_steady_streams_rate_doesnt_swing_with_its_keyframes() {
        let sent = Arc::new(SentCounters::default());
        let mut meters = OutputMeters::default();
        let started = Instant::now();
        let read = {
            let sent = Arc::clone(&sent);
            Box::new(move || {
                let (bytes, frames, _) = sent.read();
                OutputSample {
                    bytes,
                    frames,
                    ..sample(0, 0, 0)
                }
            })
        };
        meters.add(OutputId::new("out_1"), started, read);
        let mut rates = Vec::new();
        for s in 1..=12_u64 {
            // 2 Mbit in each 2 s: 1.25 Mbit in the keyframe's second, 0.75 in the other.
            let bytes = if s % 2 == 1 { 1_250_000 } else { 750_000 };
            sent.add(bytes, true);
            rates.push(meters.sample(started + Duration::from_secs(s))[0].kbps);
        }
        // Over each tick alone it would swing between 10 and 6 Mbps.
        assert!(rates[4..].iter().all(|&kbps| kbps == 8_000), "{rates:?}");
    }
}
