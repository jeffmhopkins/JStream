//! One engine GPU context, lent to every compositor and to the browser engine
//! ([`SharedGpu`]).
//!
//! The platform's GPU interop opens a device on the media adapter. Before this, each
//! holder opened its own: the host's browser device, every program stage, the preview
//! hub and the snapshot thread, each on a wgpu instance of its own. A browser page's
//! frames are textures on whichever device the browser engine was last given, and a
//! compositor draws a texture only on its own device, so the preview and snapshots drew
//! pages as nothing, and each stage start moved the pages to a new device (#1194).
//!
//! The engine wraps its interop in [`SharedGpu`]: the first open opens the device and
//! keeps it, and every later open lends a clone of the same context (same
//! [`ContextKey`](jstream_platform::ContextKey)). The context is opened again only once
//! it is lost: a lent context whose device the compositors' shared watch reports lost
//! ([`jstream_render::context_lost`]) is forgotten, and the next open gets a new one.
//! Holders that drew on the lost one follow on their own: the program stage falls back
//! as before and the next one opens on the new context, and the preview and snapshot
//! compositors reopen. The engine is told of each new context that replaces a lost one
//! ([`SharedGpu::on_replaced`]) and hands it to the browser engine, so pages move to it
//! whichever holder saw the loss first. A failed open is not kept: the next one tries
//! again.
//!
//! # A lost device
//!
//! **A lost device** (a driver reset after a hang, Windows' TDR, a removed GPU) is one
//! event, not a run of errors. `gpu_draw` asks `Compositor::lost` at the start of every
//! tick, since calls on a destroyed device can all succeed and a tick that waited for one
//! to fail could draw on it for good, and turns a draw that failed on a lost device into
//! `DrawError::Lost`, as it does a tick that skips a mix's composite on a full readback
//! ring while the device is lost, since a lost device's maps may never finish (DX12) and no
//! draw would fail. It also starts each draw with `Compositor::lost_already`, which reads
//! what wgpu's callback reported without polling: on lavapipe a destroyed device's submits
//! can go quietly and its maps fail at once, so no draw fails and the frames stop with no
//! loss counted. Then the render thread starts the same switch at once, without counting to
//! 10. On the context, it is the fallback above, so the captures move to the CPU path. On
//! the render thread's own device, it is a new device (`open(None)` again, hardware adapter
//! first), and the captures stay where they are. Meanwhile the output repeats its last
//! frames and stays `active`. Encoders on the CPU path take the readback, so they don't
//! reopen; a session on the GPU encode path rules out leaving the context, as below. A
//! virtual camera gets the repeated frame, not its test pattern. Each loss is logged as a
//! warning and counted (`OutputStats::gpu_device_losses`; leaving the context also counts
//! in `gpu_fallbacks`). The third loss within 60 s fails the output instead ("the GPU was
//! lost... and the compositor could not reopen"), as does a switch that fails as above. The
//! render thread then sends a `DeviceLoss` over a channel to `jstream-device-losses`
//! (`Engine::device_loss_watch`), with the cause, whether it is switching, and the
//! effect-pack kinds the held shot draws (`Shot::pack_kinds`): the frames submitted just
//! before the loss drew the same, unless the shot changed in the frame or two a loss takes
//! to surface. That thread blames and quarantines them (Design, *Effect packs*), which
//! takes the packs' and the collection's locks, writes the quarantine file and publishes a
//! render snapshot without them, and then sends `gpu.device_lost`; the render thread does
//! none of it. It doesn't adopt the new device until the engine has handled the loss
//! (`LossHandled`, set once the snapshot is published, or when the loss is dropped
//! unhandled), and adopts that snapshot first, so a shader that hangs at once isn't drawn
//! again.
//!
//! The GPU-time guard (`runtime/pass_guard.rs`) turns a pack kind off before it hangs the
//! device. The program stage's meter carries a `PassGuard` (`DrawMeter::guard_passes`; the
//! preview hub's does too, see below), and while it does, the draw asks its compositor to time each pack
//! kind's pass with timestamp queries (`Compositor::time_passes`, where the GPU has them).
//! At the start of each tick it hands the guard the times that came back, a tick or two
//! late and without waiting (`Compositor::gpu_times`). A kind whose longest pass in a tick
//! ran over half the frame budget in 30 ticks running (a tick within the limit starts the
//! count again, one with no time back for it leaves it) goes to `jstream-device-losses` as
//! `GpuEvent::Slow`, beside the losses (`GpuEvent::Lost`). The engine quarantines it there,
//! as above, and sends `gpu.effect_slow`; its passes draw until the new snapshot is
//! adopted. The built-in 3D extras (`ambient_occlusion`, `volumetric_fog`,
//! `screen_space_reflections`) are timed and counted the same way, under their own kinds;
//! one reported (a kind ID with no `/`, `PassGuard::take_built_in`) is not sent to the
//! engine but makes the governor hold economy for the rest of the stage's run, whatever the
//! load or a fixed size (`Governor::hold_economy`,
//! `a_built_in_kind_is_taken_apart_from_a_packs`,
//! `a_held_economy_stays_whatever_the_load_and_size`). A GPU without timestamp queries
//! times nothing, and only a device loss guards it. The preview hub's meter carries a
//! guard too: its draw (`preview::gpu_draw`) times its own compositor's pack passes the
//! same way, each picture a tick, drops a built-in kind it reports, and after each pass
//! over its streams hands a pack kind to the engine (`PreviewSource::slow_pass`), which
//! quarantines it as it does the stage's. Each tick then takes the units' GPU
//! times that came back and, one tick in four, times its own (`DrawMeter::begin_gpu`,
//! closed with `end_gpu` once the tick has drawn), for `profile.get`'s `gpu_ms` (the
//! Profile paragraph in Contents).
//!
//! A session on the GPU encode path rules the fallback out: its encode targets are the
//! context's, which a compositor on its own device can't write. If one runs when the errors
//! reach that count, there is no fallback and the errors run on: the outputs fail at the
//! 31st in a row, as they did before the fallback existed. If one runs when the context's
//! device is lost, the outputs fail at once, since nothing can draw into its targets. Once
//! the render thread has left the context (a fallback, or a lost context device), it says
//! so to the program stage, which from then on opens each new video session without the
//! context: on the CPU path, taking the readback like any other, so a recording started
//! after a fallback encodes and fails nothing. A session that opens on the GPU path claims
//! the context first, and holds the claim until the render thread has its tap. A fallback
//! for composite errors that falls due meanwhile waits for the tap, which then rules it out
//! as above: the session no longer arrives with no encode targets, and the errors run on to
//! the 31st, as with any session on the GPU path. The two sides meet at one gate
//! (`GpuGate`): the fallback shuts it and then looks for claims, and a session claims it
//! and then looks whether it is shut, so one always sees the other. A lost context device
//! shuts it whatever the claims, so a claimed session whose tap arrives after the loss
//! fails the stage, as one already attached does. The claim is taken before the encoder
//! opens, so it also holds a fallback off while an encoder that ends up on the CPU path is
//! opening.
//!
//! The render loop drops the held frames, the compositor and the capture streams before the
//! context, at a fallback and at the end, so the platform's state goes first as
//! `GpuContext` requires. A pipeline thread being stopped is a `debug` line, and one that
//! takes 250 ms or more to stop an `info` line naming it and how long it took, so a slow
//! exit's log says which thread it waited on.

use std::sync::{Arc, Mutex};

use jstream_media::FrameSize;
use jstream_platform::{GpuContext, GpuFrame, GpuInterop, PlatformError};

use crate::lock;

/// Told of each context that replaces a lost one.
pub(crate) type Replaced = Arc<dyn Fn(&GpuContext) + Send + Sync>;

/// The engine's GPU interop, opening the platform's context once and lending it
/// ([`GpuInterop::open_device`] returns a clone of the context it holds).
#[derive(Default)]
pub(crate) struct SharedGpu {
    /// The platform's interop, once the host gave the engine its backends.
    inner: Mutex<Option<Arc<dyn GpuInterop>>>,
    /// The context lent now. Held across an open, so two holders opening at once get
    /// the same one.
    current: Mutex<Option<GpuContext>>,
    /// Told of a new context that replaces a lost one, with no lock of this held.
    replaced: Mutex<Option<Replaced>>,
}

impl SharedGpu {
    /// Calls `replaced` with each new context opened in place of a lost one, on the
    /// thread that opened it, with none of this type's locks held: the engine hands it
    /// to the browser engine.
    pub(crate) fn on_replaced(&self, replaced: Replaced) {
        *lock(&self.replaced) = Some(replaced);
    }

    /// Opens contexts through `inner` from now on. A context lent from an earlier one is
    /// forgotten.
    pub(crate) fn set_interop(&self, inner: Arc<dyn GpuInterop>) {
        *lock(&self.inner) = Some(inner);
        *lock(&self.current) = None;
    }

    /// Whether the engine has an interop to open contexts through. Without one every
    /// holder opens a device of its own.
    pub(crate) fn lends(&self) -> bool {
        lock(&self.inner).is_some()
    }

    /// The context, opened now if none is held or the one held was lost. `None`, logged
    /// at `debug`, when the engine has no interop or it opens no device: the holder then
    /// opens a device of its own, as without interop.
    pub(crate) fn context(&self) -> Option<GpuContext> {
        self.open()
            .inspect_err(|err| tracing::debug!(error = %err, "no shared GPU context"))
            .ok()
    }

    /// [`Self::context`], with why there is none.
    fn open(&self) -> Result<GpuContext, PlatformError> {
        let inner = lock(&self.inner)
            .clone()
            .ok_or_else(|| PlatformError::Unsupported {
                what: "GPU interop (the engine has no backends yet)".into(),
            })?;
        let context = {
            let mut current = lock(&self.current);
            let mut lost = false;
            if let Some(context) = current.as_ref() {
                match jstream_render::context_lost(context) {
                    None => return Ok(context.clone()),
                    Some(why) => {
                        tracing::info!(reason = %why, "the engine's GPU context was lost; opening a new one");
                        *current = None;
                        lost = true;
                    }
                }
            }
            let context = inner.open_device()?;
            tracing::info!(adapter = %context.adapter().get_info().name, "engine GPU context opened");
            *current = Some(context.clone());
            (context, lost)
        };
        let (context, lost) = context;
        if lost {
            let replaced = lock(&self.replaced).clone();
            if let Some(replaced) = replaced {
                replaced(&context);
            }
        }
        Ok(context)
    }

    /// The context held now, without opening one: `None` before the first open and after
    /// a loss was seen.
    #[cfg(test)]
    pub(crate) fn held(&self) -> Option<GpuContext> {
        lock(&self.current).clone()
    }
}

impl GpuInterop for SharedGpu {
    fn open_device(&self) -> Result<GpuContext, PlatformError> {
        self.open()
    }

    fn encode_target(
        &self,
        context: &GpuContext,
        size: FrameSize,
    ) -> Result<GpuFrame, PlatformError> {
        let inner = lock(&self.inner)
            .clone()
            .ok_or(PlatformError::InvalidState {
                what: "encode_target",
                state: "the engine has no GPU interop",
            })?;
        inner.encode_target(context, size)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use jstream_platform::AdapterId;
    use jstream_render::{Compositor, OpenOptions};

    use super::*;

    /// Interop on a software device that counts its opens.
    #[derive(Default)]
    struct Counting {
        opens: AtomicUsize,
    }

    impl GpuInterop for Counting {
        fn open_device(&self) -> Result<GpuContext, PlatformError> {
            let compositor = Compositor::open(OpenOptions::headless()).map_err(|err| {
                PlatformError::Unsupported {
                    what: format!("a software adapter: {err}"),
                }
            })?;
            self.opens.fetch_add(1, Ordering::Relaxed);
            Ok(GpuContext::new(
                compositor.adapter().clone(),
                compositor.device().clone(),
                compositor.queue().clone(),
                AdapterId {
                    luid: None,
                    vendor: 0,
                },
                None,
            ))
        }

        fn encode_target(
            &self,
            _context: &GpuContext,
            _size: FrameSize,
        ) -> Result<GpuFrame, PlatformError> {
            Err(PlatformError::Unsupported {
                what: "encode targets".into(),
            })
        }
    }

    /// A shared GPU on [`Counting`], or `None` (logged) on a machine with no adapter.
    fn shared() -> Option<(SharedGpu, Arc<Counting>)> {
        let counting = Arc::new(Counting::default());
        let gpu = SharedGpu::default();
        gpu.set_interop(Arc::clone(&counting) as Arc<dyn GpuInterop>);
        if gpu.context().is_none() {
            assert!(std::env::var_os("CI").is_none(), "CI has no wgpu adapter");
            let _ = writeln!(
                std::io::stderr(),
                "jstream-core: skipping shared GPU test, no adapter"
            );
            return None;
        }
        Some((gpu, counting))
    }

    #[test]
    fn without_interop_there_is_no_context() {
        let gpu = SharedGpu::default();
        assert!(gpu.context().is_none());
        assert!(gpu.open_device().is_err());
    }

    /// Every holder gets the same context, so a texture made for one draws on all of
    /// them (#1194).
    #[test]
    fn every_open_lends_the_one_context() {
        // Taken first, so it drops last, after every context: WARP access-violates when
        // several tests create and drop Dx12 devices at once (#1124, #1531).
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some((gpu, counting)) = shared() else {
            return;
        };
        let first = gpu.context().expect("context");
        let second = gpu.open_device().expect("context");
        assert_eq!(first.key(), second.key());
        let stage = Compositor::on_context(&first);
        let preview = Compositor::on_context(&second);
        assert_eq!(stage.context(), preview.context());
        assert_eq!(counting.opens.load(Ordering::Relaxed), 1, "opened once");
    }

    /// A lost context is forgotten: the next open gets a new one, and the engine is told,
    /// once, whichever compositor saw the loss.
    #[test]
    fn a_lost_context_is_replaced_and_reported() {
        // Taken first, so it drops last, after every context: WARP access-violates when
        // several tests create and drop Dx12 devices at once (#1124, #1531).
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some((gpu, counting)) = shared() else {
            return;
        };
        let told = Arc::new(Mutex::new(Vec::new()));
        gpu.on_replaced(Arc::new({
            let told = Arc::clone(&told);
            move |context: &GpuContext| lock(&told).push(context.key())
        }));
        let first = gpu.context().expect("context");
        // Two compositors share the context's watch, so the first one's sees the loss
        // even though the second was opened last, and lost it.
        let stage = Compositor::on_context(&first);
        let snapshots = Compositor::on_context(&first);
        snapshots.destroy_device();
        assert!(stage.lost().is_some(), "the first compositor sees the loss");
        assert!(snapshots.lost().is_some());
        let second = gpu.context().expect("a new context");
        assert_ne!(first.key(), second.key());
        assert_eq!(gpu.held().map(|held| held.key()), Some(second.key()));
        assert_eq!(counting.opens.load(Ordering::Relaxed), 2);
        assert_eq!(*lock(&told), [second.key()]);
        // The new one is lent from then on.
        assert_eq!(gpu.context().expect("context").key(), second.key());
        assert_eq!(lock(&told).len(), 1);
    }
}
