//! Holding a stream's frames until they're due, in order.
//!
//! Frames arrive early, late, twice (redundancy) or never. [`Playout`] keeps the frames
//! ahead of the next one due by sequence number, in room for the lead and
//! [`HEADROOM_NS`] more of the stream's frames (at least [`SLOTS`]), and gives them back
//! in order once each is due: the time its last
//! sample arrives with no jitter (from [`SenderClock`]) plus the stream's lead, the
//! buffer that covers jitter. A frame not here when it is due is given back concealed
//! (silent) and counted lost, and one that arrives after its turn is dropped and counted
//! late. What comes out is what the mixer's input takes from a device: samples, the
//! stream position of the first sample, and a media-clock time for it, smooth because
//! it comes from the clock estimate and not from the arrivals.

use crate::clock::SenderClock;
use crate::wire::{
    self, AudioHeader, CHANNELS, Event, Frame, MAX_EVENT_BYTES, MAX_EVENTS_PER_FRAME,
    MAX_FRAME_SAMPLES,
};

/// The fewest frames the playout holds ahead of the next one due.
pub const SLOTS: usize = 64;
/// The most: room for the longest lead a source takes (500 ms) and the headroom in the
/// shortest frames a sender may send (96 PCM samples at 384 kHz, a quarter of a
/// millisecond).
pub const MAX_SLOTS: usize = 4096;
/// How much more than the lead the playout has room for: what a frame may arrive ahead
/// of the clock estimate's floor while that estimate settles, and a sender's bursts. A
/// frame beyond the room is taken as the stream outrunning the playout, and the frames
/// it skips are concealed, so the room must cover the lead in the stream's own frames:
/// 64 frames are 64 ms of PCM at 96 kHz, less than a 40 ms lead with jitter on top.
pub const HEADROOM_NS: u64 = 100_000_000;
const MAX_SAMPLES: usize = MAX_FRAME_SAMPLES as usize * CHANNELS as usize;

#[derive(Clone, Copy, Debug)]
struct StoredEvent {
    offset: u16,
    len: u8,
    bytes: [u8; MAX_EVENT_BYTES],
}

#[derive(Clone)]
struct Slot {
    /// The frame's index in the stream, from 0 at its first frame; `None` if empty.
    index: Option<u64>,
    samples: [f32; MAX_SAMPLES],
    events: [StoredEvent; MAX_EVENTS_PER_FRAME],
    event_count: usize,
}

impl Slot {
    fn empty() -> Self {
        Self {
            index: None,
            samples: [0.0; MAX_SAMPLES],
            events: [StoredEvent {
                offset: 0,
                len: 0,
                bytes: [0; MAX_EVENT_BYTES],
            }; MAX_EVENTS_PER_FRAME],
            event_count: 0,
        }
    }
}

/// What happened to a frame given to [`Playout::push`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pushed {
    /// Kept until it's due.
    Stored,
    /// The first frame of a new stream (the sender started or restarted): everything
    /// held was dropped, and the next frame out is marked as a discontinuity.
    Restarted,
    /// Already held, or already played: a redundant copy.
    Repeat,
    /// Its turn has passed: dropped.
    Late,
}

/// The counters a playout keeps, for `profile.get` and the source's stats.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PlayoutStats {
    /// Frames given back with their audio.
    pub played: u64,
    /// Frames given back concealed because they never came in time.
    pub concealed: u64,
    /// Frames that came after their turn.
    pub late: u64,
    /// Redundant copies and repeated datagrams.
    pub repeats: u64,
    /// Times the stream restarted.
    pub restarts: u64,
}

/// A frame given back by [`Playout::pop`].
#[derive(Clone, Copy, Debug)]
pub struct Due<'a> {
    /// The stream position of the frame's first sample, in the sender's samples.
    pub position: u64,
    /// The media-clock time, in nanoseconds, the first sample plays at.
    pub time_ns: u64,
    /// Its samples, interleaved stereo; silence when `concealed`.
    pub samples: &'a [f32],
    /// The frame never came; `samples` is silence.
    pub concealed: bool,
    /// The first frame after a restart: not continuous with what came before.
    pub discontinuity: bool,
    events: &'a [StoredEvent],
}

impl<'a> Due<'a> {
    /// The frame's events, each with its offset in samples from the frame's start.
    pub fn events(&self) -> impl Iterator<Item = (u16, Event<'a>)> + 'a {
        self.events
            .iter()
            .filter_map(|e| Some((e.offset, wire::decode(&e.bytes[..usize::from(e.len)])?)))
    }
}

/// How far ahead of the next frame due, in stream time, a frame may be before the
/// playout takes it as the stream starting again: 2 s.
pub const MAX_JUMP_NS: u64 = 2_000_000_000;

/// The most a frame's start moves toward the clock estimate, as a share of a frame:
/// 0.5%, which no listener hears and which closes a millisecond in a fifth of a second.
pub const SLEW: f64 = 0.005;
/// An error between the frames' times and the clock estimate past which the times jump,
/// marking a discontinuity, instead of slewing: 50 ms.
pub const SNAP_NS: f64 = 50e6;

/// One stream's frames, held until they're due.
///
/// Every buffer is allocated when it is made, so pushing and popping never allocate.
pub struct Playout {
    lead_ns: u64,
    stream: Option<u32>,
    /// The stream this one replaced: its datagrams, reordered past the restart, are late.
    replaced: Option<u32>,
    first_seq: u32,
    frame_samples: u64,
    sample_rate: u32,
    clock: SenderClock,
    slots: Box<[Slot]>,
    /// The index of the next frame due, once the stream has a first frame.
    next: Option<u64>,
    discontinuity: bool,
    /// When the next frame starts on the media clock, ns: the times handed out run
    /// on from each other, and slew toward the clock estimate rather than jump to it.
    timeline: Option<f64>,
    silence: Box<[f32]>,
    stats: PlayoutStats,
}

impl std::fmt::Debug for Playout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Playout")
            .field("lead_ns", &self.lead_ns)
            .field("stream", &self.stream)
            .field("next", &self.next)
            .field("stats", &self.stats)
            .finish_non_exhaustive()
    }
}

impl Playout {
    /// A playout holding frames `lead_ns` past the time they'd arrive with no jitter.
    #[must_use]
    pub fn new(lead_ns: u64) -> Self {
        Self {
            lead_ns,
            stream: None,
            replaced: None,
            first_seq: 0,
            frame_samples: 1,
            sample_rate: 48_000,
            clock: SenderClock::new(48_000),
            slots: vec![Slot::empty(); SLOTS].into_boxed_slice(),
            next: None,
            discontinuity: false,
            timeline: None,
            silence: vec![0.0; MAX_SAMPLES].into_boxed_slice(),
            stats: PlayoutStats::default(),
        }
    }

    /// Changes the lead, as an automatic buffer does after a dropout, making room for it
    /// in the stream's frames.
    pub fn set_lead_ns(&mut self, lead_ns: u64) {
        self.lead_ns = lead_ns;
        self.make_room();
    }

    /// How many frames the playout holds ahead of the next one due.
    #[must_use]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// The frames the lead and [`HEADROOM_NS`] take in this stream's frames, within
    /// [`SLOTS`] and [`MAX_SLOTS`].
    fn room(&self) -> usize {
        let frame_ns = self.frame_samples as f64 / f64::from(self.sample_rate.max(1)) * 1e9;
        let span = (self.lead_ns + HEADROOM_NS) as f64;
        let frames = (span / frame_ns.max(1.0)).ceil() as usize + 2;
        frames.clamp(SLOTS, MAX_SLOTS)
    }

    /// Grows the slots to [`room`](Self::room), keeping what they hold, so a longer lead
    /// or shorter frames never leave a held frame without a slot. They never shrink, so
    /// a stream at the size it had before allocates nothing. Only a stream's first frame
    /// or a new lead grows them, never a frame of a running stream.
    fn make_room(&mut self) {
        let room = self.room();
        let old = self.slots.len();
        if room <= old {
            return;
        }
        let mut slots = vec![Slot::empty(); room].into_boxed_slice();
        for slot in self.slots.iter_mut() {
            if let Some(index) = slot.index {
                slots[(index % room as u64) as usize] = slot.clone();
            }
        }
        self.slots = slots;
    }

    /// The slot frame `index` is held in.
    fn slot_of(&self, index: u64) -> usize {
        (index % self.slots.len() as u64) as usize
    }

    /// The lead.
    #[must_use]
    pub const fn lead_ns(&self) -> u64 {
        self.lead_ns
    }

    /// The counters so far.
    #[must_use]
    pub const fn stats(&self) -> PlayoutStats {
        self.stats
    }

    /// The clock estimate, for its drift.
    #[must_use]
    pub const fn clock(&self) -> &SenderClock {
        &self.clock
    }

    /// Takes one frame of a parsed audio packet, with its audio decoded to interleaved
    /// stereo `samples` (empty for a MIDI-only stream, held as silence), arrived at
    /// `arrival_ns`. Give a packet's frames oldest first.
    pub fn push(
        &mut self,
        header: &AudioHeader,
        frame: &Frame<'_>,
        samples: &[f32],
        arrival_ns: u64,
    ) -> Pushed {
        if self.stream.is_some() && self.replaced == Some(header.stream_id) {
            // A datagram of the stream this one replaced, reordered past the restart.
            self.stats.late += 1;
            return Pushed::Late;
        }
        let mut restarted = self.stream != Some(header.stream_id)
            || u64::from(header.frame_samples) != self.frame_samples
            || header.sample_rate != self.sample_rate;
        if restarted {
            self.restart(header, frame.seq);
        }
        let mut index =
            match u64::try_from(i64::from(frame.seq.wrapping_sub(self.first_seq) as i32)) {
                Ok(i) => i,
                // Before the stream's first frame: older than anything played.
                Err(_) => {
                    self.stats.late += 1;
                    return Pushed::Late;
                }
            };
        // A frame further ahead than a sender runs in [`MAX_JUMP_NS`] is a new start
        // (a long gap, or a corrupt sequence number), not a stream to wait for: its
        // position would poison the clock, and skipping to it would take a step per
        // frame.
        if let Some(next) = self.next
            && index > next + self.max_jump()
        {
            self.restart(header, frame.seq);
            restarted = true;
            index = 0;
        }
        let end = (index + 1) * self.frame_samples;
        self.clock.observe(end, arrival_ns);
        let next = *self.next.get_or_insert(index);
        if index < next {
            // Already played, or its turn passed while it was missing.
            self.stats.late += 1;
            return Pushed::Late;
        }
        let held = self.slots.len() as u64;
        if index >= next + held {
            // Far ahead of what's due: the stream outran the playout. Skip what can't
            // be held, concealing it.
            let skip = index + 1 - held;
            if skip - next >= held {
                // Every slot is skipped: clear them in one step.
                for slot in self.slots.iter_mut() {
                    slot.index = None;
                }
            } else {
                for i in next..skip {
                    let at = self.slot_of(i);
                    let slot = &mut self.slots[at];
                    if slot.index == Some(i) {
                        slot.index = None;
                    }
                }
            }
            self.stats.concealed += skip - next;
            self.next = Some(skip);
        }
        let at = self.slot_of(index);
        let slot = &mut self.slots[at];
        if slot.index == Some(index) {
            self.stats.repeats += 1;
            return Pushed::Repeat;
        }
        slot.index = Some(index);
        let n = samples.len().min(MAX_SAMPLES);
        slot.samples[..n].copy_from_slice(&samples[..n]);
        slot.samples[n..].fill(0.0);
        slot.event_count = 0;
        for (offset, raw) in frame.raw_events() {
            let e = &mut slot.events[slot.event_count];
            e.offset = offset;
            e.len = raw.len() as u8;
            e.bytes[..raw.len()].copy_from_slice(raw);
            slot.event_count += 1;
        }
        if restarted {
            Pushed::Restarted
        } else {
            Pushed::Stored
        }
    }

    /// The most frames a stream may jump ahead of the next due before it counts as a new
    /// start: [`MAX_JUMP_NS`] of frames, and never fewer than the slots hold.
    fn max_jump(&self) -> u64 {
        let frames =
            MAX_JUMP_NS * u64::from(self.sample_rate.max(1)) / 1_000_000_000 / self.frame_samples;
        frames.max(self.slots.len() as u64)
    }

    fn restart(&mut self, header: &AudioHeader, seq: u32) {
        if let Some(old) = self.stream {
            self.stats.restarts += 1;
            if old != header.stream_id {
                self.replaced = Some(old);
            }
        }
        self.stream = Some(header.stream_id);
        self.first_seq = seq;
        self.frame_samples = u64::from(header.frame_samples.max(1));
        self.sample_rate = header.sample_rate;
        self.clock.reset(header.sample_rate);
        for s in self.slots.iter_mut() {
            s.index = None;
        }
        self.next = None;
        self.timeline = None;
        self.discontinuity = true;
        self.make_room();
    }

    /// One frame's length on the media clock, ns, with the drift once it's known.
    fn frame_ns(&self) -> f64 {
        let drift = self.clock.drift_ppm().unwrap_or(0.0) / 1e6;
        self.frame_samples as f64 / f64::from(self.sample_rate.max(1)) * 1e9 * (1.0 + drift)
    }

    /// When the next frame starts on the media clock, ns, and whether that is a jump.
    /// The estimate moves (as the lowest arrival improves, and once the drift is known),
    /// so the start runs on from the last frame's end and moves toward the estimate by
    /// at most [`SLEW`] of a frame at a time. Only an error past [`SNAP_NS`] jumps.
    fn next_start(&self) -> Option<(f64, bool)> {
        let next = self.next?;
        let target = self.clock.arrival_of(next * self.frame_samples)? as f64 + self.lead_ns as f64;
        Some(match self.timeline {
            Some(t) if (target - t).abs() <= SNAP_NS => {
                let step = self.frame_ns() * SLEW;
                (t + (target - t).clamp(-step, step), false)
            }
            Some(_) => (target, true),
            None => (target, false),
        })
    }

    /// When the next frame is due, in media-clock nanoseconds: when its last sample
    /// arrives with no jitter, plus the lead.
    #[must_use]
    pub fn next_due_ns(&self) -> Option<u64> {
        let (start, _) = self.next_start()?;
        let due = start + self.frame_ns();
        (due.is_finite() && due >= 0.0).then(|| due.round() as u64)
    }

    /// Gives back the next frame if it is due at `now_ns`: with its audio, or concealed
    /// if it never came. Call it until it gives `None`.
    pub fn pop(&mut self, now_ns: u64) -> Option<Due<'_>> {
        let due = self.next_due_ns()?;
        if due > now_ns {
            return None;
        }
        let (start, jumped) = self.next_start()?;
        let index = self.next?;
        self.next = Some(index + 1);
        self.timeline = Some(start + self.frame_ns());
        let position = index * self.frame_samples;
        let time_ns = start.max(0.0).round() as u64;
        if jumped {
            self.discontinuity = true;
        }
        let discontinuity = std::mem::take(&mut self.discontinuity);
        let len = (self.frame_samples as usize * usize::from(CHANNELS)).min(MAX_SAMPLES);
        let at = self.slot_of(index);
        let slot = &mut self.slots[at];
        if slot.index == Some(index) {
            slot.index = None;
            self.stats.played += 1;
            let slot = &self.slots[at];
            Some(Due {
                position,
                time_ns,
                samples: &slot.samples[..len],
                concealed: false,
                discontinuity,
                events: &slot.events[..slot.event_count],
            })
        } else {
            self.stats.concealed += 1;
            Some(Due {
                position,
                time_ns,
                samples: &self.silence[..len],
                concealed: true,
                discontinuity,
                events: &[],
            })
        }
    }

    /// How far ahead of `now_ns` the newest held audio reaches, in nanoseconds: what
    /// JTunnel shows as LATENCY. Zero when nothing is held.
    #[must_use]
    pub fn held_ns(&self, now_ns: u64) -> u64 {
        let newest = self.slots.iter().filter_map(|s| s.index).max();
        newest
            .and_then(|i| self.clock.arrival_of((i + 1) * self.frame_samples))
            .map_or(0, |t| (t + self.lead_ns).saturating_sub(now_ns))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::{Codec, FrameOut, Packet, write_audio};

    fn header(seq: u32, stream_id: u32) -> AudioHeader {
        AudioHeader {
            stream_id,
            seq,
            sample_rate: 48_000,
            codec: Codec::None,
            frame_samples: 48,
        }
    }

    /// Pushes frame `seq` (MIDI only, one CC carrying `seq` as its value) at `t`.
    fn push(p: &mut Playout, seq: u32, stream: u32, t: u64) -> Pushed {
        let value = [0xB0, 1, (seq % 128) as u8];
        let events: [(u16, &[u8]); 1] = [(3, &value)];
        let mut buf = [0; 64];
        let h = header(seq, stream);
        let n = write_audio(
            &mut buf,
            &h,
            &[FrameOut {
                events: &events,
                audio: &[],
            }],
        )
        .unwrap_or(0);
        let Ok(Packet::Audio {
            header,
            frames: [Some(f), _],
        }) = wire::parse(&buf[..n])
        else {
            panic!("bad packet");
        };
        p.push(&header, &f, &[], t)
    }

    const MS: u64 = 1_000_000;

    #[test]
    fn frames_come_out_in_order_when_due_and_gaps_are_concealed() {
        let mut p = Playout::new(5 * MS);
        // 1 ms frames: frame k ends at (k + 1) ms; the path takes 2 ms.
        let arrive = |k: u64| (k + 1) * MS + 2 * MS;
        assert_eq!(push(&mut p, 100, 1, arrive(0)), Pushed::Restarted);
        assert_eq!(push(&mut p, 102, 1, arrive(2) + MS), Pushed::Stored);
        assert_eq!(push(&mut p, 101, 1, arrive(1) + 3 * MS), Pushed::Stored);
        assert_eq!(push(&mut p, 101, 1, arrive(1) + 3 * MS), Pushed::Repeat);
        // Frame 0 is due at 1 ms + 2 ms + 5 ms lead.
        assert!(p.pop(7 * MS).is_none());
        let first = p
            .pop(8 * MS)
            .map(|d| (d.position, d.concealed, d.discontinuity));
        assert_eq!(first, Some((0, false, true)));
        let d = p
            .pop(10 * MS)
            .map(|d| (d.position, d.events().collect::<Vec<_>>()));
        assert!(matches!(
            d,
            Some((48, ref e)) if matches!(e[..], [(3, Event::Midi(jstream_midi::Message::ControlChange { value: 101, .. }))])
        ));
        assert_eq!(p.pop(10 * MS).map(|d| d.position), Some(96));
        // Frame 3 never comes: at its time it's concealed.
        let gap = p.pop(11 * MS).map(|d| (d.position, d.concealed));
        assert_eq!(gap, Some((144, true)));
        // And arriving after that, it's late.
        assert_eq!(push(&mut p, 103, 1, 12 * MS), Pushed::Late);
        let s = p.stats();
        assert_eq!((s.played, s.concealed, s.late, s.repeats), (3, 1, 1, 1));
    }

    #[test]
    fn a_restart_drops_what_was_held_and_marks_a_discontinuity() {
        let mut p = Playout::new(0);
        push(&mut p, 5, 1, MS);
        push(&mut p, 6, 1, 2 * MS);
        assert_eq!(push(&mut p, 900, 2, 3 * MS), Pushed::Restarted);
        assert_eq!(p.stats().restarts, 1);
        let d = p.pop(u64::MAX / 2).map(|d| (d.position, d.discontinuity));
        assert_eq!(d, Some((0, true)));
        assert!(p.held_ns(0) == 0);
    }

    #[test]
    fn a_stream_far_ahead_skips_what_cannot_be_held() {
        let mut p = Playout::new(0);
        push(&mut p, 0, 1, MS);
        assert_eq!(push(&mut p, 200, 1, 202 * MS), Pushed::Stored);
        // With no lead, 1 ms frames have room for the 100 ms headroom and two more:
        // frames 0..=98 can't be held beside 200.
        assert_eq!(p.capacity(), 102);
        assert_eq!(p.stats().concealed, 99);
        assert_eq!(p.pop(u64::MAX / 2).map(|d| d.position), Some(99 * 48));
    }

    /// A sequence number billions of frames ahead (a corrupt or hostile datagram) is a
    /// new start: one cheap step, and the clock forgets the old stream rather than
    /// taking the far position as its floor (review of #1280).
    #[test]
    fn a_frame_far_beyond_the_stream_starts_it_again() {
        let mut p = Playout::new(0);
        push(&mut p, 0, 1, MS);
        push(&mut p, 1, 1, 2 * MS);
        let started = std::time::Instant::now();
        let far = 0x7FFF_FFFF;
        assert_eq!(push(&mut p, far, 1, 3 * MS), Pushed::Restarted);
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(p.stats().restarts, 1);
        // The frames after it play from it, with times from their own arrivals.
        assert_eq!(push(&mut p, far + 1, 1, 4 * MS), Pushed::Stored);
        let d = p
            .pop(10 * MS)
            .map(|d| (d.position, d.discontinuity, d.time_ns));
        assert_eq!(d, Some((0, true, 2 * MS)));
        assert_eq!(p.pop(10 * MS).map(|d| d.position), Some(48));
        // A jump within 2 s is a gap to conceal, cheaply, however many frames it skips.
        let mut p = Playout::new(0);
        push(&mut p, 0, 1, MS);
        assert_eq!(push(&mut p, 1_999, 1, 2 * MS), Pushed::Stored);
        assert_eq!(p.stats().concealed, 1_999 + 1 - p.capacity() as u64);
    }

    /// A reordered datagram of the stream a restart replaced is late; it doesn't restart
    /// the playout back to the old stream.
    #[test]
    fn the_replaced_stream_does_not_come_back() {
        let mut p = Playout::new(0);
        push(&mut p, 5, 1, MS);
        assert_eq!(push(&mut p, 900, 2, 2 * MS), Pushed::Restarted);
        assert_eq!(push(&mut p, 6, 1, 3 * MS), Pushed::Late);
        assert_eq!(push(&mut p, 901, 2, 4 * MS), Pushed::Stored);
        assert_eq!(p.stats().restarts, 1);
    }

    /// Pushes a MIDI-only frame `seq` of `frame_samples` at `rate`, arrived at `t`.
    fn push_sized(p: &mut Playout, seq: u32, frame_samples: u16, rate: u32, t: u64) -> Pushed {
        let mut buf = [0; 64];
        let h = AudioHeader {
            stream_id: 7,
            seq,
            sample_rate: rate,
            codec: Codec::None,
            frame_samples,
        };
        let n = write_audio(
            &mut buf,
            &h,
            &[FrameOut {
                events: &[],
                audio: &[],
            }],
        )
        .unwrap_or(0);
        let Ok(Packet::Audio {
            header,
            frames: [Some(f), _],
        }) = wire::parse(&buf[..n])
        else {
            panic!("bad packet");
        };
        p.push(&header, &f, &[], t)
    }

    /// A small deterministic generator, so a soak's jitter is the same on every run.
    struct Lcg(u64);

    impl Lcg {
        /// A number in `0.0..1.0`.
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }
    }

    /// A simulated sender and the path its frames take.
    struct Sender {
        rate: u32,
        frame_samples: u16,
        drift_ppm: f64,
        jitter_ms: f64,
        spike_ms: f64,
    }

    /// One soak: `seconds` of a sender at `rate` in frames of `frame_samples`, its clock
    /// `drift_ppm` fast, over a path of 2 ms plus up to `jitter_ms` of jitter (and one
    /// frame in a hundred up to `spike_ms` late), each frame sent twice as JTunnel's
    /// redundancy does (again with the next frame), against a lead of `lead_ms`. The
    /// receiver plays out on every arrival and at least every millisecond. Gives the
    /// stats, and the largest step between one frame's time and the next's end, in ns.
    fn soak(sender: Sender, lead_ms: u64, seconds: u64, seed: u64) -> (PlayoutStats, u64, usize) {
        let Sender {
            rate,
            frame_samples,
            drift_ppm,
            jitter_ms,
            spike_ms,
        } = sender;
        let mut rng = Lcg(seed);
        let frame_s = f64::from(frame_samples) / f64::from(rate);
        let frames = (seconds as f64 / frame_s) as u64;
        // Each copy of each frame, as (arrival ns, seq).
        let mut arrivals: Vec<(u64, u32)> = Vec::with_capacity(frames as usize * 2);
        for k in 0..frames {
            let sent = (k + 1) as f64 * frame_s * (1.0 + drift_ppm / 1e6);
            for copy in 0..2 {
                let spike = rng.next() < 0.01;
                let late = if spike { spike_ms } else { jitter_ms } * rng.next();
                // The redundant copy goes with the next frame.
                let at = sent + copy as f64 * frame_s + 0.002 + late / 1e3;
                arrivals.push(((at * 1e9) as u64 + 1_000_000_000, k as u32));
            }
        }
        arrivals.sort_unstable();
        let mut p = Playout::new(lead_ms * MS);
        let mut last_end: Option<u64> = None;
        let mut worst_step = 0_u64;
        let mut first = true;
        let mut check = |p: &mut Playout, now: u64| {
            while let Some(d) = p.pop(now) {
                assert!(
                    first || !d.discontinuity,
                    "a discontinuity at {} after the first frame",
                    d.position
                );
                first = false;
                if let Some(end) = last_end {
                    worst_step = worst_step.max(d.time_ns.abs_diff(end));
                }
                last_end = Some(d.time_ns + (frame_s * 1e9) as u64);
            }
        };
        let mut now = 0;
        let mut settled: Option<PlayoutStats> = None;
        for (at, seq) in arrivals {
            // A frame reordered past the stream's first is late before anything plays;
            // what counts is what happens once it plays.
            if settled.is_none() && at > 2_000_000_000 {
                settled = Some(p.stats());
            }
            while now + MS < at {
                now += MS;
                check(&mut p, now);
            }
            now = at;
            push_sized(&mut p, seq, frame_samples, rate, at);
            check(&mut p, now);
        }
        let end = p.stats();
        let start = settled.unwrap_or_default();
        let stats = PlayoutStats {
            played: end.played - start.played,
            concealed: end.concealed - start.concealed,
            late: end.late - start.late,
            repeats: end.repeats - start.repeats,
            restarts: end.restarts - start.restarts,
        };
        assert_eq!(
            start.concealed, 0,
            "a frame concealed as the stream started"
        );
        (stats, worst_step, p.capacity())
    }

    /// Jitter that stays inside the lead never conceals a frame or breaks the timeline,
    /// at every rate and frame size a sender sends, with its clock drifting: what a
    /// listener hears as no dropout at all. 64 slots used to hold only 64 frames, which
    /// at 96 kHz PCM (1 ms frames) is less than a 40 ms lead plus its jitter, and at
    /// 192 kHz less than the lead alone, so such a sender dropped out all the time.
    #[test]
    fn jitter_inside_the_lead_never_drops_out() {
        let cases: [(u32, u16, f64, u64); 6] = [
            // Opus: 48 kHz in 5 ms frames.
            (48_000, 240, 80.0, 40),
            // PCM at the DAW's rate in 96-sample frames.
            (44_100, 96, -120.0, 40),
            (48_000, 96, 50.0, 40),
            (96_000, 96, -60.0, 40),
            (192_000, 96, 100.0, 40),
            // A long lead the source's setting allows.
            (96_000, 96, 30.0, 300),
        ];
        for (i, (rate, frame, drift, lead)) in cases.into_iter().enumerate() {
            // A LAN's jitter, as much as fits in the lead: a long lead is there for
            // the room it takes, not for more jitter.
            let jitter = 0.6 * lead.min(40) as f64;
            let spike = 0.85 * lead.min(40) as f64;
            let sender = Sender {
                rate,
                frame_samples: frame,
                drift_ppm: drift,
                jitter_ms: jitter,
                spike_ms: spike,
            };
            let (stats, step, capacity) = soak(sender, lead, 40, 0x5eed + i as u64);
            let ctx = format!("{rate} Hz, {frame} samples, {lead} ms lead: {stats:?}");
            assert_eq!(stats.concealed, 0, "{ctx}");
            assert_eq!(stats.late, 0, "{ctx}");
            assert_eq!(stats.restarts, 0, "{ctx}");
            assert!(stats.played > 0, "{ctx}");
            // The times run on from each other: each frame starts where the one before
            // ends, give or take the slew (0.5% of a frame) and the drift estimate
            // (well under 0.1%), which the mixer input's timing loop takes in its stride.
            let frame_ns = f64::from(frame) / f64::from(rate) * 1e9;
            assert!(
                step as f64 <= frame_ns * (SLEW + 1e-3),
                "{ctx}: a {step} ns step between frames"
            );
            assert!((SLOTS..=MAX_SLOTS).contains(&capacity), "{ctx}");
        }
    }

    /// The room follows the stream: a lead the frames can't hold grows it, for the
    /// stream's own frame length, and it never shrinks.
    #[test]
    fn the_room_covers_the_lead_in_the_streams_frames() {
        let mut p = Playout::new(40 * MS);
        assert_eq!(p.capacity(), SLOTS);
        // 96 samples at 96 kHz: 1 ms frames, 140 ms of them and two more.
        push_sized(&mut p, 0, 96, 96_000, MS);
        assert_eq!(p.capacity(), 142);
        p.set_lead_ns(500 * MS);
        assert_eq!(p.capacity(), 602);
        p.set_lead_ns(5 * MS);
        assert_eq!(p.capacity(), 602);
        // The shortest frames at the longest lead stay within the most.
        let mut p = Playout::new(500 * MS);
        push_sized(&mut p, 0, 96, 384_000, MS);
        assert!(p.capacity() <= MAX_SLOTS);
        assert!(p.capacity() >= 2_400);
    }
}
