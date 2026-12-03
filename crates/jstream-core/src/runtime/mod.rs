//! The media pipeline behind `output.start`: capture, a composite of each video mix
//! the outputs show, encode, the audio mix, and publish or record. Each stage runs on the thread
//! [ARCH › Threads](../../../docs/ARCHITECTURE.md#threading) assigns.
//!
//! The control thread only starts and stops the pipeline. It does not hold the
//! collection lock across a GPU wait or a thread join (R-RT-002). A publish
//! failure is a channel message; the watcher that receives it settles `failed`. A
//! lost and regained publish link is one too, settled `reconnecting` and `active`.
//!
//! # Outputs on the pipeline
//!
//! **Placeholder.** With no backends, the actions only move a state machine, as
//! `jstream-control`'s mock does. The protocol defines an action's response as "accepted"
//! and reports progress as events, so that is what the engine does:
//! - `output.start` on a `stopped` or `failed` output emits `starting` then `active` and
//!   answers `{"kind":"action"}`; `output.stop` on any other state emits `stopping` then
//!   `stopped`.
//! - Starting a running output, or stopping one that isn't, fails with `action_failed` (an
//!   accepted action that can't be carried out); an unknown output with `not_found`.
//!
//! The placeholder stays so clients that already drive start/stop/status against the mock
//! keep working when the host has not injected media.
//!
//! **Pipeline.** `with_backends` plus a publish target makes `output.start` launch threads
//! instead. The target is either one-shot, set with `with_publish` and consumed by the next
//! start, or an opener (`OpenPublish`, set with `with_publish_opener`) that every start
//! calls when no one-shot target is waiting. A live host uses the opener with
//! `connect_rtmp`: each start connects anew, so the output can start again after a stop or
//! a failure, and no session sits idle before the start. The opener runs after `starting`,
//! outside the collection lock and the pipeline gate, before any device opens; its error
//! fails the start like a launch failure (`failed`, then `action_failed` with
//! `opening the publish target: <reason>`), and the opener is kept. An opener builds its
//! own errors with `PublishError::new`. Its error text must not carry a stream key
//! (R-SEC-001); `connect_rtmp`'s does not. Starts run one at a time (a second waits for the
//! first to settle; a stop never waits for a start). The call checks the output is idle,
//! takes the publish target, records an in-flight generation, emits `starting`, and drops
//! the collection lock before it opens devices or joins anything. When no other output is
//! running and no preview stream holds the program stage, it opens the stage and waits, up
//! to 10 s, for the render thread to open its compositor (on the platform's GPU context, or
//! without one on a hardware adapter first and the software adapter as the fallback; see
//! Runtime); that bound only keeps a stuck adapter from blocking the call, and the GPU
//! tests raise it because lavapipe can open slower than that on a loaded CI runner. When
//! others are running it shares theirs. It then gets the encoder session for its key
//! (opening one if no running output has it), opens its sink, subscribes to the session and
//! starts its output thread, and returns once that thread has started the sink. Success
//! emits `active`. Failure emits `failed` and `action_failed` (`hardware_session_limit`
//! when a new hardware session is refused, as above), and drops a one-shot publish target
//! so the host sets another before retrying (an opener is kept); the other outputs keep
//! running. `output.stop` on an `active` output emits `stopping`, drops its pipeline
//! outside the lock (the program stage and an encoder session stop with the last output on
//! them, the stage only once no preview stream holds it either) (its drop sets the stop
//! flag and joins the threads; the output thread's drain, and the wait for it, are bounded,
//! see the RTMP paragraph below), then emits `stopped`. `output.stop` during the in-flight
//! start cancels that generation, emits `stopping`, waits until the start has dropped
//! whatever it opened, then emits `stopped`. The start then answers `action_failed` and
//! does not emit `active`. The publish target (one-shot or opened) is dropped on that path
//! too.
//!
//! **Recording.** When the collection's output is a `Record { path, container: mp4 }`, the
//! start sends the encoded packets to a file instead of a publish target
//! (`runtime/sink.rs`): the output thread muxes fragmented MP4 with `jstream-outputs`'
//! `Recorder`, which writes `<path>.part`, syncs each fragment (one per keyframe, every two
//! seconds) and renames the file to `path` when the output stops. The file is opened in
//! `launch`, after the devices and encoders and before the threads, so a path that can't be
//! recorded to (one not absolute on this machine, an existing file or `.part`, a missing
//! directory) fails the start with `action_failed` and `opening the recording: <reason>`.
//! Until the start has succeeded, the recording is provisional: a start that fails after
//! opening the file removes the `.part` file, so it doesn't block the next start. The init
//! segment is written with the first video keyframe, whose parameter sets give its `avcC`
//! the encoder's own decoder configuration. Once `active`, the `.part` file is kept
//! whatever happens: a write error (a full disk among them) settles `failed` and leaves it
//! readable up to its last fragment, and a failed rename at stop is logged with the `.part`
//! path. A packet the muxer rejects is dropped and counted in `output_packets`. Disk writes
//! run on the output thread and may block; the encoder subscriber queues absorb that and
//! drop when full, without holding up a stream on the same session.
//!
//! **Video codecs.** The encoder profile's video codec picks the encoder and the FLV track
//! (`video_codec` in `runtime/pipeline.rs`, `runtime/sink.rs`). H.264 goes in legacy FLV
//! tags and HEVC and AV1 in enhanced RTMP tags, named by FourCC. A recording takes all
//! three, in MP4 under `avc1`, `hvc1` or `av01`. For every codec the muxers take the
//! decoder configuration (the AVC sequence header, the enhanced `SequenceStart`, MP4's
//! `avcC`, `hvcC` or `av1C`) from the first keyframe, which every real encoder sends with
//! its parameter sets in-band. A configuration made up ahead of it would not match the
//! stream: a stand-in Baseline 3.0 SPS with no frame size made Windows refuse the
//! recordings and YouTube drop the publish. Only the fake encoder sends a bare first H.264
//! keyframe; until the muxer has a decoder configuration, such a keyframe gets stand-in
//! parameter sets in front (`with_parameter_sets`). A later one goes out as it is, since a
//! stand-in SPS would replace the encoder's own, which shares its id. The protocol's
//! `VideoCodec` names H.264, HEVC and AV1 (the last two), and each maps to the platform
//! codec of the same name. The open decides whether a video encoder is there. When it fails
//! (`video_open_failure`), a missing component keeps the platform's own error and its
//! remedy: a VA-API driver package, or the OpenH264 download. Otherwise
//! `check_video_encoder` reads the platform's `codecs.list`, and if no encoder there fits
//! the profile, the start fails naming what the machine lacks:
//! `this machine has no AV1 encoder`, or no hardware one for `hardware: require`, or no
//! software one for `avoid`, and the open's own error goes to the log at `warn`, so a list
//! that disagrees with the open still shows the real cause. When the list explains nothing,
//! or can't be read, the open's own error stands. A profile's codec is collection state,
//! valid on any machine, so this is only consulted at a failed start, never at the edit,
//! and an encoder the list leaves out still opens.
//!
//! # Runtime
//!
//! The output pipeline (`src/runtime/`) is the part of ARCH › Threads, clock and sync that
//! is built. `output.start`, once the host has injected platform backends and a publish
//! target (a recording output or a virtual camera needs none), starts it and emits
//! `output.state_changed` from the control thread. The program is the canvas size the
//! collection has when the stage opens. On each base tick (1/30 s by default, 1/60 s when
//! the collection opts into it) the render thread adopts the render snapshot, reads the
//! capture mailboxes of every display and window the program or a mix shows, and composites
//! each video mix due on that tick (see *Video mixes*) from the render snapshot (see
//! *Snapshots*) at its encoder's size, the program at the canvas size: the mix's scene and
//! the scenes it nests, or a running transition sampled at the tick's media time, with
//! every `display` and `window` source that has no stored frame showing its capture. With
//! no scene it draws the primary display's capture scaled to fill the canvas, fitted to the
//! frame. A capture whose mailbox is empty repeats its last frame. Before the tick's mixes
//! are drawn, the loop's `reactive::Follower` measures what the shot's audio motion
//! modifiers hear and advances their envelopes once. `RenderHub::following` says whether a
//! render thread adopts snapshots, so follows them; while none does, the control side's
//! pictures follow the program themselves.
//!
//! **Encode path** (ARCH › GPU pipeline, steps 4 to 6). A video session opens on the
//! platform's context when there is one and the render thread hasn't left it
//! (`VideoSession::open_on`, `Program::encoders`, through `GpuGate`): it takes GPU frames
//! when the codecs can encode the context's encode targets (`Codecs::on_context`), and CPU
//! frames otherwise, which is logged. The render thread learns which with the session's
//! input. A staged H.264 preview's session opens the same way, with a claim from
//! `Program::claim_context`, and its tap is then a GPU one too (`Program::attach_preview`;
//! *Preview streams*). For each mix with a session on the GPU path it allocates a ring of
//! `encode_target`s at the mix's size once, and converts each of the mix's composites into
//! the next one the ring alone holds (besides the last frame converted, kept to repeat it):
//! a target is written again only once every frame queued from it has been read or dropped.
//! When frames still hold every target (the encoder has fallen behind), the tick's frame is
//! dropped for that mix's GPU sessions and counted in `encode_frames`, never written over a
//! held one. The conversion (`Nv12Converter`, BT.709 in the target's range) is a submit of
//! its own that stages the target's fence. A target is a native NV12 texture or a two-plane
//! frame (`GpuFrame::planar`, on a backend with no NV12 format), and
//! `Nv12Target::gpu_frame` picks the planes to write. Nothing else would hold these
//! composites back: an encoder lets go of a target once its copy is queued, and a full
//! session queue drops a frame already drawn. So the draw counts each tick's conversions
//! out, and back in when wgpu reports their submit done (`EncodeFlights`, on the draw's
//! poll each tick), and while the GPU has not finished those of two earlier ticks
//! (`FRAMES_IN_FLIGHT`) the tick converts nothing: the frame is dropped for the GPU
//! sessions and counted in `encode_frames`, and a mix nothing else reads skips its
//! composite, as a mix whose ring has no free target does. A GPU slower than the frame rate
//! then encodes at the rate it can draw, a frame or two behind, where before every tick
//! queued behind the last and each frame reached the encoder later than the one before
//! (`a_gpu_that_is_behind_is_handed_no_more_encode_targets`).
//!
//! Before a frame is given up that way, 3D models give up pixels. `resolution::Governor`
//! runs once a tick in the program's draw, after the poll: it takes the GPU time of the
//! latest timed frame that came back (`DrawMeter::take_gpu_frame`, the units of one frame
//! of every four added up), whether the conversions are behind and whether a model was
//! drawn into a layer of its own since the last tick (`Chains::model_drawn`; a model the
//! shared scene pass draws is drawn at its scene's size, so it gives nothing to gain), and
//! sets `Chains::model_percent` to one of 100, 85, 75, 67 and 50. It steps down at once
//! when the GPU is behind while the last frame timed at this size took over 88% of the
//! frame's budget (so a hitch that frames with room show is not the models', and one step
//! down waits for a frame at the new size), and when three timed frames in a row took over
//! 88% of the frame's budget; it steps up when the time the larger size is expected to take
//! (the frame's time divided by what the step down to this size saved, the first frame
//! timed after it over the last before it; until one has been timed, the worst case, all of
//! the frame's time growing with the model's pixels) has stayed under 78% for 5 seconds, a
//! wait that doubles, up to 80 seconds, each time a step up is undone within 15; and it
//! decides nothing for 10 ticks after a change, while the frames in flight are the old
//! size, and nothing for its first 3 seconds, whose frames upload and compile, nor for the
//! 3 seconds after an output draws its first frame (`Governor::output_started`), whose
//! making keeps the GPU behind for a moment that fewer pixels would not shorten. A device
//! that can't time its frames steps on the first signal alone. It steps down only while a
//! model is drawn, since fewer pixels gain nothing without one, and each change logs one
//! line. The rendering switches' `model_resolution` (`Shot::model_resolution`, read each
//! tick) decides who chooses: 0 leaves it to the governor, and a percentage holds that size
//! (any whole one from 50 to 100; one between two steps makes the steps above it and it the
//! governor's sizes), from which the governor goes on, at the next step up, when the choice
//! is handed back. While it chooses it goes no smaller than `min_model_resolution`
//! (`Shot::min_model_resolution`, given each tick with `Governor::set_floor`): it chooses
//! among the steps above the floor and the floor itself, so a floor between two steps (90)
//! is the last step down and 100 keeps models whole. A floor raised past the size drawn
//! lifts it to the floor at once, and a fixed size below the floor is drawn as set. Before
//! its first step down in size the program's governor (`Governor::with_economy`) takes one
//! step into economy at full size: a rung of the same ladder, full size again, every
//! smaller size staying in it, stepped into and out of by the same rules, economy last on
//! the way up; what it saved is learned from the frame timed after it, taken until then to
//! be at most half (`ECONOMY_WORST`). A floor of 100 still lets it take that step, and a
//! fixed size is never in economy, unless the GPU-time guard holds it (*Runtime*). While it
//! lasts `Chains::economy` is set: the frame's models are drawn with one sample a pixel,
//! and each scene's view depth carries it to its depth-aware filters
//! (`ViewDepth::economy`), where `ambient_occlusion` takes Low's samples and
//! `volumetric_fog` marches as Low does
//! (`economy_comes_before_the_first_step_down_and_goes_last`,
//! `in_economy_models_are_drawn_with_one_sample`). Every frame draws its models with the
//! switches' `model_antialiasing` samples otherwise (`Compositor::set_model_antialiasing`,
//! set with the blending space as the frame starts), and a probe's capture draws them with
//! one, setting the frame's back after it. The switches' `model_post_antialiasing` is set
//! the same way, economy or not (`Compositor::set_model_post_antialiasing`), `temporal`
//! with the switches' `model_temporal_history`, and under `temporal` a model in its own
//! layer, which it doesn't smooth, is drawn with 4 samples at least, economy aside
//! (`model_samples`), and a probe's capture and a floor's mirror turn it off and draw with
//! one sample while they draw. A drawer whose meter has no budget (not the program's) never
//! lowers it itself. The size goes to the meter each tick (`DrawMeter::model_percent`), and
//! `profile.get` reports it as the drawer's `model_resolution`, with the frames of the
//! window drawn below 100 as `model_frames_reduced` (`resolution.rs`'s tests). It pushes
//! that target, stamped with the tick's time, to every such session. Sessions on the CPU
//! path get the mix read back, as do JPEG and PNG preview streams' picture queues (*Preview
//! streams*), and virtual cameras the program; a mix with a session on the GPU path is read
//! back too while a quality probe is armed on that session, whose reference frames are
//! those readbacks, and a readback made only for the probe that falls behind is no dropped
//! frame, so it is never counted in the drops (`MixFrame::probe_only`); a mix none of them
//! is fed is not read back. Outputs' sessions open in NV12, so when every consumer of a mix
//! is one of them (no camera, no picture queue, no session opened in RGBA8 such as a
//! preview's H.264 at an odd size, no armed probe, nothing held, and an even size) the mix
//! is converted by `Nv12Converter` into planes and read back as NV12, and the CPU draw
//! converts its frame with `rgb_to_nv12`; otherwise it is read back as RGBA8, which an NV12
//! session converts on its encode thread. A frame read back in one format is not handed to
//! a consumer that needs the other, so one attached as the format changes waits a tick or
//! two. Each readback is counted (`OutputStats::readbacks`, one per mix read back). The
//! readback never waits for the GPU: the draw records it into the mix's `ReadbackRing` of
//! three map-read buffers, kept with the compositor, and collects whichever earlier ones
//! have mapped, polling without a wait. The copy out of a mapped buffer is the draw's
//! `jstream-readback` thread's (`Copier`), whose frame the draw swaps into the mix's, so
//! the render thread copies no pixels; should the OS refuse that thread, the render thread
//! copies, as before. The frame a mix shows is then shared with its readers, not copied for
//! each: an encoder session's frame is planes over the buffer (`push_shared_frame`) and a
//! picture stream's picture is the buffer itself, so the render thread still copies no
//! pixels however many take the mix (a virtual camera and an armed probe still take a copy
//! of their own). A buffer a reader holds is not read into again; the mix keeps up to eight
//! such buffers and takes one back once only it holds it (`MixFrame::retire`), so a steady
//! run allocates nothing, and past eight the oldest goes to the collector. A frame read
//! back goes out a few ticks after it was drawn, with the time it was drawn for, so it
//! stays on the audio's clock; a tick whose frame is still on its way pushes nothing, a
//! tick that drew nothing (a failed draw, a fallback opening, a broken stage) repeats the
//! last frame at the tick, and no push goes back in time (`MixFrame::push_time`). A
//! readback's latency varies, so two can land on one tick: an encoder session gets both,
//! the older first (`MixFrame::earlier`), and a picture stream or virtual camera only the
//! newest. When all three buffers are still on their way the GPU is behind: a mix that only
//! feeds readbacks skips that tick's composite (its layers kept, as a mix not due keeps
//! them) and pushes nothing, so the queue doesn't grow. Those ticks and frames that land
//! behind a repeat are counted in `render_ticks`, unless only preview streams take the
//! picture: those, and a monitored scene a preview stream shows (*Preview*), drawn after
//! every mix, skipped when the tick's period ran out before it began, are counted in the
//! program drawer's `preview_skipped` instead, so the drops a client shows are only those
//! an output or a virtual camera missed. A picture only this machine sees gives way to the
//! outputs' before any of that: a monitored scene, or the program at a size only preview
//! streams take (`MixFrame::local`, from `VideoTap::local`, never a frame an output's
//! session or a virtual camera also takes). The draw counts each tick it drew anything out
//! and back in as it does the conversions, and while the GPU has not finished the tick
//! before, a tick that has an output's picture to draw skips the local ones (their layers
//! kept, nothing pushed, counted in `preview_skipped`), so a preview's work never queues
//! ahead of a stream's frame and the preview's rate falls instead. After
//! `LOCAL_YIELD_TICKS` (15) due ticks in a row a local picture is drawn anyway, so a
//! preview under a GPU that never catches up still shows about two pictures a second at 30
//! (`a_local_picture_gives_way_while_the_gpu_is_behind`,
//! `only_preview_streams_make_a_picture_local`). A picture of a mix that only preview
//! streams take is not drawn at all when the tick draws a larger picture of the same mix
//! and output chain at the same shape (to within a pixel): `Frames::schedule` names that
//! frame as its `MixFrame::scaled_from` (`scale_source`, the largest such) and makes it due
//! only on that frame's ticks, and the draw scales it from that frame's output with
//! `Downscaler` (`jstream-render`) right after drawing it, before anything draws into that
//! output again, then reads it back or converts it as it would its own composite. It is
//! handled after the mixes and before the monitored scenes, claims no layers of its own,
//! and misses (counted in `preview_skipped`) a tick its source gives way or isn't drawn on,
//! so the scene is never drawn a second time for a preview
//! (`a_preview_smaller_than_the_program_is_scaled_from_it`,
//! `a_scaled_picture_is_read_back_from_the_frame_it_is_scaled_from`). A monitored scene,
//! and a picture an output or a camera takes, are still drawn at their own size. A mix's
//! first draw makes what every later one uses (pipelines, layers, uploads, its encode
//! targets), so it can run over many ticks: it is drawn with no readback, and nothing of it
//! is pushed (`MixFrame::priming`), so a session's first frame is one the next follows on
//! time. When a tick drew first draws and otherwise only local pictures, the next is drawn
//! on the next grid tick after it and the ticks it ran over are not counted as skipped,
//! since no output was owed them; a running preview just misses them
//! (`Frames::only_primed`, `a_mixes_first_draw_is_not_read_back`,
//! `a_first_draw_beside_a_preview_alone_counts_no_skip`). A session on the GPU path has its
//! ring of encode targets allocated by the thread that opens it (`encode_targets`; a
//! preview's in `Program::attach_preview`), not on the render thread's first tick for it,
//! where a platform's shared textures would lengthen that tick; the tap hands them over and
//! they become the mix's ring when it has none yet, and are otherwise freed by the
//! collector (`Frames::add`, `targets_allocated_ahead_become_the_new_mixs_ring`). A refusal
//! leaves the ring to the render thread, which reports it as before. Each first draw is
//! logged once at `info` with its size and how long its tick took. Every tick falls on the
//! frame grid, multiples of the base frame period on the media clock (`on_frame_grid`); the
//! first, once a session arrives, waits for the next grid tick rather than being drawn at
//! once, so a stream's first two frames are a whole period apart like the rest, where the
//! live sources' thread plans for them (*Live sources*). Between ticks the render thread
//! sleeps until the next is due, at most 4 ms at a time, rather than waking every
//! millisecond; it and the mixer thread take the host's `ThreadPriority` as they start. A
//! mix that stops being drawn hands its ring to the collector; the rest drop before the
//! compositor and the context. A target the platform refuses is fatal: the session could
//! not be fed. After a tick's last submit the draw ends the compositor's tick
//! (`Compositor::end_tick`), which lets go of the targets it keeps for drawing models that
//! no draw has used for a few seconds (see `jstream-render`), then
//! ends the cache's frame. On a tick whose end may log the GPU memory line it first hands
//! the compositor the cache's bytes (`note_cache_bytes`), which the line reports, and when
//! that line is logged it logs `gpu memory held by the stage` beside it: the cache's bytes
//! by kind of key (`snapshot::HeldBreakdown`, `kind=textures+attached` in MiB, retired
//! images apart), and the running filters' count and scratch bytes
//! (`Chains::filter_bytes`).
//!
//! **Capture path** (ARCH › GPU pipeline, step 6). Opening the program stage asks the
//! platform's `GpuInterop` for its device. With one, the render thread's compositor opens
//! on that `GpuContext`, and the capture backend is asked for a copy of itself on the
//! context (`Capture::on_context`); a capture started from that copy delivers `GpuFrame`s,
//! which the render thread samples where they are, with no CPU copy, and counts
//! (`OutputStats::gpu_captures`). The video-device backend is asked the same
//! (`VideoDevices::on_context`): a webcam or capture card opens in its uncompressed format
//! on that copy, and on the CPU backend in the same format when the copy refuses it; MJPEG
//! always opens on the CPU backend, which decodes it there. A device opens once, shared
//! with the preview (`runtime/devices.rs`), and the preview reads only CPU frames: when it
//! joins a device open on the GPU path, the device is closed there and opened again on the
//! CPU backend in the same format, in place, so the program's capture reads on. A device
//! the preview has open already, on the CPU path, is refused by the GPU view and shared
//! through the CPU backend, on CPU frames. Each fallback is logged and keeps the output
//! running on CPU frames: no device (the fakes, CI, a machine without interop; the
//! compositor then opens its own device, hardware adapter first with the software one as
//! the fallback), a backend with no GPU path or one that refuses the context, and a GPU
//! capture that does not start (that capture then runs on CPU frames). The device is the
//! engine's one context: the engine wraps the platform's interop in `SharedGpu`
//! (`runtime/gpu.rs`), which opens the device once and lends a clone of the same
//! `GpuContext` to every stage, the preview hub's compositor, the snapshot thread's and the
//! browser engine. It opens a new one only when the one it lent is lost
//! (`jstream_render::context_lost`, the watch the context's compositors share), and tells
//! the engine, which hands the new one to the browser engine; a failed open is not kept.
//! The preview's and the snapshot thread's compositors on it keep their own uncaptured wgpu
//! errors (`keeping_own_errors`), so neither fails the stage's frames nor takes the stage's
//! errors. `browser` pages paint on it, so the render thread samples them there too (*Live
//! sources*); the stage lends it to the live sources as it starts and hands them the
//! engine's context again when it stops, and on a failed open.
//!
//! The GPU path can also break mid-run: every GPU frame fails to import (a format the
//! compositor can't take), or the context's device goes away. After 10 composite errors in
//! a row on the context, a third of a second, the render thread leaves it once. A
//! `jstream-gpu-fallback` thread hands browser pages the engine's context as it is then, a
//! new one if this one was lost (that takes the collection lock), and opens the compositor
//! on a device of its own, while the render thread keeps repeating the last frames and
//! adopting snapshots. Then the render thread lets go of the frames it holds on the
//! context's device, has the `jstream-capture` thread drop its GPU backends and start every
//! display and window capture again on the CPU path (a start asked for before is stopped
//! when it comes back), and takes the new compositor. A webcam or capture card on the GPU
//! path is stopped and started again on the CPU path, the stop first, so the device is
//! closed before it opens again. One on the CPU path keeps running and keeps its frame, and
//! one still starting takes the stream it asked for: most devices open only once. If that
//! stream is on the GPU path, it is stopped and started again on the CPU path. Until the
//! re-planned snapshot arrives, the pages' frames, carrying the context's key, draw nothing
//! on it. The fallback is logged as a warning and counted (`OutputStats::gpu_fallbacks`).
//! The output fails at once if the compositor can't open on its own device, the fallback
//! panics, or it isn't done within the open bound `output.start` uses (10 s): a hung
//! adapter fails the output instead of freezing it. A fallback thread that times out is
//! left to finish on its own and drops what it opened; none of it uses the context. Errors
//! that go on after the fallback are counted again from zero and fail the output as they
//! would on the CPU path. The context itself stays until the render loop ends.

mod captures;
mod devices;
mod gpu;
pub(crate) mod pass_guard;
mod pipeline;
mod publish;
mod render;
mod sink;
mod vcam;

pub(crate) use captures::Backends as CaptureBackends;
#[cfg(test)]
pub(crate) use captures::{RETRY_MS, start as start_capture};
pub(crate) use captures::{RenderCaptures, SizeChange, spawn as spawn_captures};
pub(crate) use captures::{format_fps, pixel_format_name, readable as readable_format};
pub(crate) use devices::SharedVideoDevices;
pub(crate) use gpu::SharedGpu;
pub(crate) use pass_guard::{PassGuard, SlowPass};
pub use pipeline::OutputStats;
pub(crate) use pipeline::{DeviceLoss, GpuEvent};
#[cfg(test)]
pub(crate) use pipeline::{DrawError, DrawFn, STOP_DRAIN, gpu_draw, open_capture};
#[cfg(test)]
pub(crate) use pipeline::{
    DrawHook, EncodeFlights, FRAMES_IN_FLIGHT, MixFrame, gpu_draw_flying, gpu_draw_with,
};
pub(crate) use pipeline::{
    EncodeKey, Encoders, Gate, MediaHost, MixKey, OpenDraw, OutputEncode, Pending, PipelineEvent,
    Program, Release, Running, StartError, cpu_draw, frame_budget, frame_period, launch,
    launch_program, launch_vcam, on_frame_grid, output_size, parts_from,
};
pub(crate) use pipeline::{GpuClaim, PictureOutput, picture_queue};
#[cfg(test)]
pub(crate) use publish::tests::serve as serve_rtmp;
pub use publish::{
    LinkState, LivePublish, OpenPublish, PublishError, RecordingPublish, RtmpPublish, connect_rtmp,
};
pub(crate) use render::{
    Collector, Garbage, RenderHub, RenderReader, RenderSnapshot, SceneShots, WarmModels, WarmStills,
};
pub(crate) use sink::Destination;
pub(crate) use vcam::VcamOut;
