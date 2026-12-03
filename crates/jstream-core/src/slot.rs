//! Frame slots: a single-frame "latest frame" mailbox a live
//! source's producer writes into and every compositor reads at its tick, so a new
//! frame of the same size reaches the picture without a re-plan.
//!
//! A shot names a slot in place of a frame ([`Frame::from_slot`](crate::snapshot::Frame::from_slot)),
//! and each draw uploads whatever the slot holds then, by the slot frame's own version.
//! Only a new size needs a plan, since where the frame is placed depends on it.
//!
//! # The frame slot
//!
//! **frame slot** (`slot.rs`): a one-frame mailbox made when the source is installed, which
//! the plan shows as the source's frame (`Frame::from_slot`). The thread paints on its own
//! wake, the earliest `Painter::next_change` rounded to the frame grid like a plan's, and
//! stores each new frame in the slot (`FrameSlot::store_latest`) with no re-plan; every
//! draw uploads what the slot holds then, by the slot frame's own version, reading it
//! without a lock (an `ArcSwap`). The slot's writers, the plan and this thread, keep each
//! frame they replace until no draw holds it and free it themselves, so the render thread
//! never frees one (R-RT-003), and each stores the painter's frame as it is when it writes,
//! so the slot never goes back to an older one; and a preview stream that skips an
//! unchanged picture draws one whose slots changed (`Shot::slot_stamp`). Only a frame of
//! another size waits for a plan, which the thread asks for, since where it is placed
//! depends on its size. A painter whose frames aren't packed RGBA8 has no slot and re-plans
//! as other animations do. The thread paints only the painters the latest round of plans
//! looked at, the program's or a preview's (the same end-of-round
//! `LiveSources::rest_undrawn` that rests a browser page), so one no mix draws costs
//! nothing while something else re-plans every frame, and of those it paints one with a
//! slot only once the time its last paint's `next_change` gave has come (rounded as its
//! wake is), so a tick another source asked for (a page re-plans every program frame)
//! leaves a timer whose text changes once a second alone, and `profile.get`'s `paints`
//! counts its redraws, not the program's frames. A painter that polls (a settled scope or
//! MIDI source every 250 ms, `chat_message` every 100 ms) so notices new sound, notes or a
//! featured message within its own interval, as it does when it is alone; a plan that
//! reaches one again paints it for the current time first, under the lock, so it never
//! shows the frame it had when it was last drawn. Every other built kind makes its frames
//! when built, or (a `media` file) decodes them ahead on a thread of its own, so apart from
//! that catch-up the plan's `frame` calls under the lock never draw or decode. A still
//! `image` is planned by its `jstream_sources::Still` (`Source::still`), whose pixels the
//! plan never asks for: it shows a `still::ShownStill` (`Frame::from_still`), whose pixels
//! the `jstream-stills` thread holds and lets go of (see *Snapshots*), and `source.sizes`
//! takes its size from the still. Each plan is numbered (`begin_plan`), and each source
//! remembers the last plan that reached it, starting from the plan current when it was
//! built: one that a plan reaches after plans that didn't (its item was hidden, or its
//! scene wasn't the program) is told so first (`Source::show`), so a media file can
//! restart, including the first time it is shown, and a `timer` countdown or stopwatch
//! (`Source::counts_from_zero`) starts its count again: its time zero moves to the plan's
//! time, shared with the thread's paint under one lock (`Running::zero`) so a paint for the
//! old zero can't land after the new one, and it is painted there before the plan shows it.
//! Neither happens when `source.seek` sought it since the program last reached it
//! (`LiveSources::seek`'s `sought`): then it plays on from the seek, and the plan clears
//! the mark. Each source also remembers the last plan any mix looked at it in (the
//! program's, a video mix's, or a scene or source preview's, all drawn in the same
//! re-plan): after that re-plan, one none of them looked at is told nothing draws it
//! (`Source::set_drawn(false)`), and the next look at it tells it it is drawn again, before
//! its frame is taken. A `browser` page rests while nothing draws it. A source a warm scene
//! draws never rests, and is cued when nothing draws it and it wasn't sought
//! (`LiveSources::set_warm`; see *Preview streams*). Sources run on the media clock of the
//! backends the host injects (`with_backends`), else on a monotonic clock of the engine's
//! own. A clock swap restarts every running source's timing and drops the re-plan timed on
//! the old clock: the thread re-plans at once on the new one. That clock is the engine's
//! own holdable one (`clock.rs`, `HeldClock`), wrapping the injected clock, and the
//! engine's state and MIDI read it too: `clock.hold` stops it, `clock.step` moves the held
//! time on and wakes the sources thread (`LiveSources::clock_moved`), and `clock.release`
//! lets it run again, never below the time it was held at. A clock swap releases it. The
//! output pipeline keeps the injected clock, so `clock.hold` fails while an output runs and
//! `output.start` while it is held. `media` sources play through the injected backends'
//! media files (`Backends::media`); before any are injected a `media` source fails to build
//! (`NoBackend`), and injecting them rebuilds every source. `collection` asset references
//! resolve in the collection file's folder; without a collection file, and for every `app`
//! reference, the asset is unreadable and the source draws nothing.
//!
//! `Engine::set_source_frame` stores the latest straight sRGB RGBA8 frame for a source id.
//! It changes no `rev`, emits no event but a `source.size_changed` when the frame changes
//! the source's size (*Source sizes* below), and a frame may arrive before the source
//! exists. An applied `source.delete` drops the deleted source's frame, unless the same
//! batch created a source under that id again, and then has the capture backend forget what
//! it keeps for that source (`Capture::forget_source`, such as the portal's restore token),
//! so a new source given the id asks again. So does a source an undo brings back: the grant
//! isn't held for undo history, so it never outlives the source it was given to. That runs
//! on `jstream-forget`, a thread the engine starts when backends are injected
//! (`forget.rs`), since it can remove a file, never under the engine's lock; the deleted
//! source's capture, if one runs, stops when the render thread takes the next snapshot.
//! Without that thread (it failed to start, which is logged) deleted sources keep their
//! grants. Width or height of zero, a buffer whose length is not `width * height * 4`, or a
//! size that does not fit in memory is `SourceFrameError`.
//!
//! The work runs on `jstream-snapshot`, a thread the engine starts on the first snapshot,
//! or before it to prime a collection's scenes (*Priming* above). It owns the compositor,
//! serves requests in order (a scene to prime after any request waiting), and stops when
//! the engine goes away. The compositor opens on its first job, on the engine's GPU context
//! when it has one, so it draws the browser pages painted there, and otherwise on a device
//! of its own, hardware adapter first, with lavapipe or WARP as the fallback
//! (`OpenOptions::hardware`). A compositor whose device was lost opens again before the
//! next job, on the context as it is then.
//!
//! The displays, windows and video devices a snapshot shows are captured by the snapshot
//! thread itself, as the preview hub does: on a `jstream-capture` thread of its own, on the
//! CPU path, with the engine's capture backends (`SnapshotWorker::set_capture`) and the
//! shared video devices, so a webcam the program or the preview has open is read, not
//! opened again. It can't read the program stage's captures, and a snapshot is taken with
//! no stage running too. The first job that shows one starts them; a job waits until each
//! it shows has a frame or has failed to start (`RenderCaptures::settled`), for at most 1.5
//! s, and one still starting after that draws as nothing (logged at `info`). The captures
//! keep running between jobs and stop after 10 s without one. Then too the snapshot thread
//! lets go of what its last job drew with: its cache's layers (probe captures among them),
//! its chains and the compositor's own model targets (`ResourceCache::drain`,
//! `Compositor::let_go_of_kept`), so a snapshot of a costly 3D scene, at 8x anti-aliasing
//! with reflections, holds no GPU memory once it is answered; the next job makes them
//! again. A frame sheet's pictures all draw each capture's frame at the time the sheet is
//! drawn, not at each sample's time. No adapter is `action_failed`, as for `output.start`,
//! and the reason starts with `no wgpu adapter` and, on Linux, ends naming the software
//! Vulkan driver to install (`mesa-vulkan-drivers`). On Linux the daemon asks the same
//! thing at startup through `no_adapter_warning` (`lib.rs`): it lists the adapters wgpu can
//! see, on every backend, without opening a device, and when there are none it returns "no
//! graphics adapter, so scenes can't be drawn" for the daemon to log as a warning, with the
//! same driver hint on Linux; it is `None` when an adapter is there. A failed open is
//! cached: until its retry time, snapshots answer that error at once instead of probing
//! adapters again. The first retry is 5 s after the failure, and each failure in a row
//! doubles the wait, up to 5 minutes; a successful open clears it. A panic while drawing
//! answers `internal`, and the compositor is reopened for the next snapshot. The readback
//! is scaled so its longest side is at most 1280 (ARCH › MCP), nearest-neighbour. Equal
//! sizes are not resampled. The PNG is standard base64 with padding and no line breaks.
//!
//! The collection lock is not held across the GPU wait (R-RT-002), and neither is the
//! caller's thread: the call's future waits for the snapshot thread, so an async host's
//! worker thread is free while the GPU renders, reads back and the PNG is encoded. This
//! query is control-plane work, not the render thread.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use arc_swap::ArcSwap;
use jstream_media::{FrameSize, PixelFormat, VideoFrame};

/// The versions slot frames are uploaded under, apart from the ones plans number
/// frames with (counted from 1 per engine), so a cache never takes one for the other.
static VERSIONS: AtomicU64 = AtomicU64::new(1 << 62);

fn next_version() -> u64 {
    VERSIONS.fetch_add(1, Ordering::Relaxed)
}

/// The latest frame of one live source, packed `Rgba8`.
///
/// A draw reads it without a lock (R-RT-003): the frame is behind an [`ArcSwap`], and
/// a draw holds what it read as a [`Latest`] for as long as it uses it. The writers
/// (the plan and the sources thread) take `retired`, a lock no draw takes, keep each
/// frame they replace there until no draw holds it, and free it themselves, so the
/// render thread never drops the last reference to a frame.
pub(crate) struct FrameSlot {
    latest: ArcSwap<Latest>,
    /// The frames replaced while a draw may still hold them, freed by a later write
    /// once only this list does.
    retired: Mutex<Vec<Arc<Latest>>>,
}

/// One frame a slot held, and the version it is uploaded under.
#[derive(Debug)]
pub(crate) struct Latest {
    frame: Arc<VideoFrame>,
    version: u64,
}

impl Latest {
    /// The frame.
    pub(crate) fn frame(&self) -> &Arc<VideoFrame> {
        &self.frame
    }

    /// The version it is uploaded under: a new one for each frame the slot takes.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// Its packed bytes, `width * height * 4` of them.
    pub(crate) fn rgba(&self) -> &[u8] {
        rgba(&self.frame)
    }
}

/// What [`FrameSlot::store`] did with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Stored {
    /// The slot holds it now.
    New,
    /// The slot held it already.
    Same,
    /// Not stored: it is another size, or not packed `Rgba8`, so it needs a plan.
    Refused,
}

impl FrameSlot {
    /// A slot holding `frame`; `None` when it isn't packed `Rgba8`, which only a plan
    /// can repack.
    pub(crate) fn new(frame: Arc<VideoFrame>) -> Option<Arc<Self>> {
        packed(&frame).then(|| {
            Arc::new(Self {
                latest: ArcSwap::from_pointee(Latest {
                    frame,
                    version: next_version(),
                }),
                retired: Mutex::new(Vec::new()),
            })
        })
    }

    /// Hands `frame` to every compositor's next draw, if it is the slot's size and
    /// packed. Never blocks a draw.
    #[cfg(test)]
    pub(crate) fn store(&self, frame: Arc<VideoFrame>) -> Stored {
        self.store_latest(|| frame)
    }

    /// [`Self::store`] of the frame `latest` gives, read while no other write runs: the
    /// plan and the sources thread both store a painter's frame, and whichever writes
    /// last reads the newest, so the slot never goes back to an older one.
    pub(crate) fn store_latest(&self, latest: impl FnOnce() -> Arc<VideoFrame>) -> Stored {
        let mut retired = self.lock();
        let frame = latest();
        let held = self.latest.load_full();
        if Arc::ptr_eq(&held.frame, &frame) {
            return Stored::Same;
        }
        if frame.info().size != held.frame.info().size || !packed(&frame) {
            return Stored::Refused;
        }
        drop(held);
        let freed = self.swap(&mut retired, frame);
        drop(retired);
        drop(freed);
        Stored::New
    }

    /// Holds `frame` whatever its size, for a plan, which places it at that size.
    /// `false` when it isn't packed `Rgba8`.
    pub(crate) fn replace(&self, frame: Arc<VideoFrame>) -> bool {
        if !packed(&frame) {
            return false;
        }
        let mut retired = self.lock();
        if !Arc::ptr_eq(&self.latest.load().frame, &frame) {
            let freed = self.swap(&mut retired, frame);
            drop(retired);
            drop(freed);
        }
        true
    }

    /// Puts `frame` in the slot and retires the one it held; gives back the retired
    /// frames no draw holds any more, for the caller to free once it lets go of the lock.
    fn swap(&self, retired: &mut Vec<Arc<Latest>>, frame: Arc<VideoFrame>) -> Vec<Arc<Latest>> {
        let old = self.latest.swap(Arc::new(Latest {
            frame,
            version: next_version(),
        }));
        retired.push(old);
        // A retired frame is out of the slot, so no draw can take it again: once only
        // this list holds it, it stays that way.
        let (freed, held) = retired
            .drain(..)
            .partition(|latest| Arc::strong_count(latest) == 1);
        *retired = held;
        freed
    }

    /// The frame the slot holds now, and its version. Lock-free. A draw keeps it while
    /// it reads the frame; dropping it never frees the frame, which the slot's writers
    /// do.
    pub(crate) fn latest(&self) -> Arc<Latest> {
        self.latest.load_full()
    }

    /// The size of the frame it holds.
    pub(crate) fn size(&self) -> FrameSize {
        self.latest.load().frame.info().size
    }

    fn lock(&self) -> MutexGuard<'_, Vec<Arc<Latest>>> {
        self.retired.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl std::fmt::Debug for FrameSlot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let latest = self.latest();
        f.debug_struct("FrameSlot")
            .field("size", &latest.frame.info().size)
            .field("version", &latest.version)
            .finish()
    }
}

/// Whether `frame` is `Rgba8` with rows packed one after another, as an upload reads it.
pub(crate) fn packed(frame: &VideoFrame) -> bool {
    let info = frame.info();
    let row = info.size.width() as usize * 4;
    let len = row * info.size.height() as usize;
    info.format == PixelFormat::Rgba8
        && frame
            .plane(0)
            .is_some_and(|plane| plane.stride() == row && plane.data().len() >= len)
}

/// The packed bytes of `frame`, as [`FrameSlot`] keeps it: `width * height * 4`.
pub(crate) fn rgba(frame: &VideoFrame) -> &[u8] {
    let size = frame.info().size;
    let len = size.width() as usize * size.height() as usize * 4;
    frame
        .plane(0)
        .and_then(|plane| plane.data().get(..len))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::{FrameSlot, Stored};
    use jstream_media::{
        ColorInfo, FrameSize, MediaTime, PixelFormat, Plane, Timebase, VideoFrame, VideoFrameInfo,
    };
    use std::sync::Arc;

    fn frame(width: u32, height: u32, value: u8) -> Arc<VideoFrame> {
        let size = FrameSize::new(width, height).expect("size");
        let info = VideoFrameInfo {
            size,
            format: PixelFormat::Rgba8,
            color: ColorInfo::default(),
            pts: MediaTime::zero(Timebase::MILLIS),
        };
        let plane = Plane::new(
            vec![value; (width * height * 4) as usize],
            width as usize * 4,
        );
        Arc::new(VideoFrame::new(info, vec![plane]).expect("frame"))
    }

    /// A frame of the slot's size replaces the one it holds under a new version; one of
    /// another size waits for a plan, which may replace it.
    #[test]
    fn a_slot_takes_frames_of_its_size_and_a_plan_takes_any() {
        let first = frame(2, 1, 1);
        let slot = FrameSlot::new(Arc::clone(&first)).expect("packed");
        let v1 = slot.latest().version();
        assert_eq!(slot.store(Arc::clone(&first)), Stored::Same);
        let second = frame(2, 1, 2);
        assert_eq!(slot.store(Arc::clone(&second)), Stored::New);
        let held = slot.latest();
        let v2 = held.version();
        assert!(Arc::ptr_eq(held.frame(), &second) && v2 > v1);
        let wider = frame(3, 1, 3);
        assert_eq!(slot.store(Arc::clone(&wider)), Stored::Refused);
        assert_eq!(slot.size(), FrameSize::new(2, 1).expect("size"));
        assert!(slot.replace(Arc::clone(&wider)));
        let held = slot.latest();
        assert!(Arc::ptr_eq(held.frame(), &wider) && held.version() > v2);
        assert_eq!(held.rgba(), &[3; 12]);
    }

    /// A frame a draw still holds when the slot takes another is kept, not freed by the
    /// draw letting go of it: the next write frees it (R-RT-003).
    #[test]
    fn a_replaced_frame_a_draw_holds_is_freed_by_a_later_write() {
        let first = frame(1, 1, 1);
        let slot = FrameSlot::new(Arc::clone(&first)).expect("packed");
        let drawing = slot.latest();
        assert_eq!(slot.store(frame(1, 1, 2)), Stored::New);
        drop(drawing);
        assert_eq!(
            Arc::strong_count(&first),
            2,
            "the slot still keeps it, retired"
        );
        assert_eq!(slot.store(frame(1, 1, 3)), Stored::New);
        assert_eq!(Arc::strong_count(&first), 1, "freed by the write");
    }
}
