//! The cast output's engine side:
//! the `cast.devices` scan, and opening a cast at `output.start`.
//!
//! A scan runs on its own thread for [`SCAN_FOR`], at most once per [`RESCAN_AFTER`], and
//! only when something reads `cast.devices`. Opening a cast finds the
//! device by ID, starts the media server on the address toward it and opens the control
//! channel, all on the thread running the start, outside the engine's locks. The output
//! thread then muxes into the shared [`LiveWindow`](jstream_cast::hls::LiveWindow)
//! (`runtime::sink`).
//!
//! The scan and the opener are functions the engine holds, so the tests replace them
//! with fakes and send nothing.
//!
//! # Cast
//!
//! **Cast.** A `cast` output plays the program on a Google Cast device on the local network
//! (`src/cast.rs`). The `cast.devices` query answers what the latest scan found, and starts
//! a scan on its own thread (`jstream-cast-scan`, 3 s of mDNS answers through
//! `jstream_outputs::cast::discover`) when none started in the last 10 s, so the engine
//! asks the network only while a client reads the list; `cast.devices_changed` goes out
//! when the scan ends. `output.start` refuses a cast whose profile isn't H.264 with
//! `action_failed`, and a cast with no profile of its own encodes with
//! `cast::DEFAULT_PROFILE`, H.264 at a constant 8 Mbps with a keyframe every 2 s. The
//! start's open step, outside the engine's locks, finds the device by its ID within 3 s,
//! starts the media server on the local address toward it and opens the control channel
//! (`jstream_outputs::cast`); a device that doesn't answer, or a channel that doesn't open,
//! fails the start with `action_failed`. The output thread muxes into the shared live HLS
//! window (`CastSink`, `runtime/sink.rs`): a segment per video keyframe, and once it holds
//! a full playlist (four) the device is told to load the stream. A cast that ends on the
//! device's side (`jstream_cast::session::EndReason`) fails the output with the reason
//! `cast::end_reason` words, as a failed publish does; a stop ends the playlist, stops the
//! receiver app and closes the server. `output.status` reports a cast as `cleartext`, since
//! the device fetches the stream over plain HTTP. The scan and the opener are functions the
//! engine holds, which the tests replace with fakes (`tests/cpu_pipeline/cast.rs`).
//!
//! Once the pipeline is `active`, a fatal error on any pipeline thread is sent on a
//! channel: a `send_tag` or `poll` failure, a recording write failure, an encoder stream
//! that ends before the pipeline was told to stop (the encoder failed, or its session
//! closed), and the render and mixer failures below. A render or mixer failure goes to
//! every output on the program stage; an output's own failure (its sink, its encoder
//! session) only to the outputs it reaches. A watcher the control thread started settles
//! `failed`, emits `output.state_changed`, and drops the output's pipeline; the last output
//! to go stops the render and mixer threads. The watcher holds weak pointers between
//! messages, so it does not keep the engine alive: dropping the last engine handle and its
//! sessions joins the pipeline. `output_stats` is then empty. `failed` counts as idle, and
//! a later start needs a new one-shot target or an opener. That start waits until a failed
//! program stage has finished joining, so the new devices do not overlap the old teardown;
//! it never joins a program stage that has failed. A stage that has not failed is not
//! waited on, even while a failed output's teardown still holds it: an output's own failure
//! (a publish error, say) leaves the stage up until that output's pipeline lets go of it
//! last, and a start in that window shares it. The same holds when a start fails after
//! `launch` returned threads (a failure reported before `active`, or the watcher not
//! starting): `failed` is emitted, and the next start waits until that pipeline has joined.
//! A stop's join that takes the program stage down also holds off a start of another
//! output; one that leaves it running does not. The wait also ends if that teardown panics,
//! so a later start is not left waiting on a join that already unwound. If the teardown
//! panics during `output.stop`, the output settles `failed` instead of staying `stopping`,
//! and the panic reaches the caller. A `finish` or send error, or an encoder stream ending,
//! while a stop is tearing the session down is not a second failure.
//!
//! A lost connection is not fatal. After each pass the output thread reads the publish
//! target's `LivePublish::link_state` (`Active` unless the target can lose its link, which
//! `RecordingPublish` cannot) and sends a message on the same channel when it changes:
//! `Active` to `Reconnecting`, and back. The watcher settles and emits `reconnecting`, then
//! `active`, only while the output is still its pipeline's and in the state the change
//! starts from, so a stop that has already taken the pipeline wins. A change reported
//! before the start settles is emitted right after `active`. While the link is down, the
//! pipeline keeps running and the output thread keeps sending: the target drops each tag
//! and counts it (`LivePublish::dropped`, in `output_packets`) instead of waiting, and the
//! attempt runs on a thread of its own. After a session drops again soon after
//! reconnecting, the next one stays `reconnecting` for its first 30 s while its tags are
//! sent, so a server that keeps accepting and dropping the stream doesn't read as live.
//! Giving up (`RtmpError::ReconnectGaveUp`) fails the next `send_tag` or `poll`, which
//! settles `failed` from `reconnecting` as from `active`. `output.stop` while reconnecting
//! emits `stopping` and `stopped` as from `active`.
//!
//! The render thread reads the capture mailbox of each capture the render snapshot places
//! (see Runtime), composites the program mix of the render snapshot (see *Snapshots*) at 30
//! frames per second, repeats a capture's last frame when its mailbox is empty, and hands
//! each mix's composite to the encoder sessions it feeds in the kind each takes: converted
//! to NV12 in one of the platform's encode targets for a session on the GPU path, read back
//! for the others, in NV12 when every consumer of the mix is a session opened in NV12 and
//! in RGBA8 otherwise (see Runtime). Without the platform's GPU context it opens its
//! compositor on a hardware adapter when the machine has one, and on the software adapter
//! otherwise (`OpenOptions::hardware`): on WARP a 720p program ran at about 10 fps. It
//! draws at the canvas size the collection has when the program stage opens, rounded down
//! to even sizes for NV12 (`output_size`), so every output encodes at the canvas, not the
//! display; a canvas change while outputs run takes effect when the stage next opens. Each
//! capture keeps its own size, and the compositor scales it to its item's placement. Which
//! device it composites on, and how the capture reaches it, is chosen when the program
//! stage opens (see Runtime). On the GPU path it keeps each capture's newest `GpuFrame`
//! until a newer one replaces it, and the cache attaches the frame's hold only to the frame
//! that draws it, so a held capture slot is the frame on screen and nothing more. On the
//! CPU path it keeps each capture's newest frame as it arrived (packed RGBA or BGRA, or
//! NV12, which Windows' capture delivers), checking only that its rows are long enough,
//! hands the frame it replaces back to its stream (`CaptureStream::recycle`, through a
//! shared device's reader unless another reader holds the device), so a webcam's capture
//! thread fills that memory again, and the compositor uploads it with
//! `ResourceCache::upload_frame` (or `upload_frame_drawn`, at the size its items draw it,
//! when only items draw it: see Snapshots), which converts it on the GPU with its frame's
//! matrix and range, opaque: alpha is 1 on every pixel, as the GPU path reads a capture's.
//! The render thread copies the bytes into a buffer and converts no pixel; only what the
//! program mix shows is captured, so a program without a `display` or `window` source
//! uploads nothing. Each tick first calls `RenderReader::adopt`, which compares one pointer
//! with the published snapshot and, when a new one arrived, adopts it: it stores its
//! generation in the hub's reader slot (one `SeqCst` store) and hands the snapshot it held
//! to the program stage's `jstream-collector` thread. Then it does the same with the live
//! values on the parameter channel, which the tick draws over the snapshot (see *Live
//! values*); replaced ones go to the collector too. The GPU images the cache frees go there
//! too, and so does the input of an encoder session that has finished (the session may
//! already be gone, leaving that input the last reference to its shared state and channel),
//! and so does a virtual camera's tap that leaves (once its camera thread has ended it
//! holds the last reference to the channels and the stop flag), so nothing the render
//! thread lets go of is freed on it (R-RT-003). The mixer thread hands a finished audio
//! input to the same collector. The thread clears the stopped marker before its first load
//! (`SeqCst`, then a fence), and publishes it again when it stops or a fatal error stops
//! its drawing, so `RenderHub::caught_up` treats it as caught up (ARCH › Threads,
//! "Live-value handover"). The collector ends when the render and mixer threads have
//! dropped their senders, and the program stage (`Program`) joins it right after them.
//! While the stage has no encoder session and no virtual camera it draws nothing but still
//! adopts each new snapshot, so it never holds a gesture up. The compositor and its cache
//! drop on the render thread when it exits, after the tick loop, or when it leaves the GPU
//! path, and its video chains with them, so after a fallback a stateful filter (a video
//! delay) starts empty, as on `video.snapshot`'s compositor. What it rides out and what is
//! fatal (R-RT-006):
//! - **Recoverable:** a capture error or a missing frame repeats that capture's last frame
//!   (a missing source frame, ARCH › Threads), and a capture that doesn't start or whose
//!   target is lost is started again 2 s later; a composite error repeats the last
//!   composited frame, up to 30 in a row. On the platform's GPU context, the 10th in a row
//!   leaves the GPU path once instead, for CPU capture on a device of the thread's own, and
//!   the last frames repeat while that opens (see Runtime); while a session takes the
//!   context's GPU encode targets there is no fallback, and the errors run on to the 31st.
//!   A lost GPU device switches at once, to a new device or off the context, the same way.
//! - **Fatal, reported:** a 31st composite error in a row (counted again after a fallback),
//!   a fallback from the GPU path whose compositor does not open, panics or isn't done in
//!   time, a lost context device while a session takes its GPU encode targets, an encode
//!   ring that cannot be allocated or has no context, the third lost device within 60 s, a
//!   panic inside a tick (the compositor's state is unknown after it), and a frame time
//!   that overflows. The thread then keeps pushing the last frame until the pipeline stops,
//!   so the stream does not freeze before the teardown. A virtual camera's publish error is
//!   not the render thread's: it fails only that output, which leaves the stage.
//! - The render and mixer threads both catch a panic at their boundary. A fatal error
//!   becomes `output.state_changed` `failed`, the error event this protocol has. A mixer
//!   panic, a rejected mix block or a mixer poll error is fatal: the encoder would get no
//!   more audio.
//!
//! The render thread keeps each capture's latest CPU frame as it was delivered, with no
//! copy of its own, and reuses its composite targets, each mix's readback ring, and its GPU
//! textures through the cache. Each tick allocates, for every mix it draws, the small
//! handle of the frame it shows and of each encoder session's frame on the CPU path fed
//! from that mix (the frame's pixels are the mix's own buffer, shared with the session,
//! which holds it until it has encoded or dropped the frame; see *Runtime*), and the item
//! list `compose` fills for that mix; a session on the GPU path gets a handle to an encode
//! target, and the NV12 pass binds each target once. Then once per tick it allocates the
//! cache key of each capture that names a display or window (a copy of its `target`), the
//! frame-fence callback, the premultiplied copy of a CPU capture that changed, and on the
//! GPU path an import (a bind group) the first time each of the platform's capture textures
//! is shown. A virtual camera's tap reuses the buffers its camera thread hands back, so it
//! allocates only until they circulate; the camera thread allocates the BGRA frame it
//! publishes, one per frame, off the render thread. The mixer likewise copies each block
//! into the buffer `AudioInput::push` keeps. Not measured. The mixer thread polls the audio
//! sources' inputs into 48 kHz stereo blocks. Encode sessions turn those into H.264 and
//! AAC. The output thread writes FLV tags to the publish target. Drops on a full encoder
//! queue are counted in `output_stats`. The test records tags in memory. `connect_rtmp` is
//! the live publisher. When its URL is plain `rtmp://` to another machine
//! (`jstream_protocol::rtmp_url_sends_key_in_cleartext`, the rule `output.status` reports
//! as `cleartext`), it logs a warning naming the host, never the path, since the key then
//! crosses the network unencrypted. `RtmpPublish` wraps `jstream-outputs`'
//! `ReconnectingPublisher` with its default `ReconnectPolicy` (backoff from 1 s up to 30 s,
//! giving up after a 5-minute outage). It opens the first session itself, on the caller's
//! thread, so a refused first connect is still its error and is not retried; only a session
//! lost after that reconnects. Every session, the first and each reconnect attempt (built
//! with `rtmp_connector` on the same URL and key), reads with a 10 s timeout through the
//! handshake and the publish exchange (the publisher retries only interrupted reads, so a
//! shorter timeout fails on a slow server), then drops the read timeout to 1 ms so `poll`
//! does not block the output thread. Writes keep a 10 s timeout while the output runs, so a
//! stalled write takes that long to count as a lost link.
//!
//! A stop bounds its drain. The stop fixes a deadline 2 s (`STOP_DRAIN`) after it begins
//! and raises the stop flag; the output thread, once it sees the flag, sends what the
//! encoders queued until then and tells the target that deadline (`LivePublish::stop_by`;
//! the default does nothing). Once it passes, or a send fails while stopping, the thread
//! drops the packets still queued, counts them in `output_packets`, and calls `finish`. It
//! checks the deadline before each of a pass's video and audio sends, so a slow target
//! keeps it past the deadline by one send at most. A failure while stopping is logged, not
//! reported: the output is already on its way to `stopped`. The stop does not count on the
//! target honoring the deadline: it waits for a publishing output thread only until the
//! deadline plus 500 ms (`OUTPUT_GRACE`), then returns without it and closes that thread's
//! line to the publish watcher, so a send blocked in a target that ignores `stop_by` cannot
//! hold `output.stop` either. The thread is detached and ends once that send returns.
//! Before the stop removes the output's drop source, it drops and counts the packets still
//! queued for that thread itself (the two share the encoder subscriptions, each locked only
//! to receive, never over a send), so the final `stats.tick` has them. Each count takes the
//! packets it counts off the queue, so none is counted twice. A lock held by whichever side
//! is counting, and by the stop over its latch, keeps a count the thread makes either
//! wholly in the final tick or wholly out of it. Only what is queued after the stop's
//! count, and the tag the blocked send holds, are not in the final tick. A recording's
//! output thread is always joined, so its file is renamed into place when the stop returns.
//! `RtmpPublish` honors the deadline: every socket write's timeout is cut to the time left
//! (`Transport::set_write_deadline`), so a peer that reads a trickle cannot stretch one
//! large tag past it, a lost link is not reconnected, and past the deadline sends fail and
//! `finish` drops the connection without the `FCUnpublish` … `deleteStream` goodbye. So a
//! peer that has stopped reading holds `output.stop` for about 2 s, not 10 s per blocked
//! write. `connect_rtmp`'s unit tests drive fake servers on loopback: a slow one, one that
//! hangs up mid-stream, one that stops reading while the deadline runs out, and one that
//! reads only a trickle of a 12 MiB tag. One more drives no server: it captures the log
//! while `connect_rtmp` refuses an empty key, and checks that a plain `rtmp://` URL to
//! another machine logs one warning naming the host and nothing from the path, and that
//! `rtmps://` and loopback log none.

use std::net::SocketAddrV4;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use jstream_cast::dnssd::Device;
use jstream_cast::hls::LiveWindow;
use jstream_cast::session::{EndReason, SessionConfig, State};
use jstream_outputs::cast::channel::CastLink;
use jstream_outputs::cast::discover;
use jstream_outputs::cast::server::{MediaServer, SharedWindow, local_addr_toward};
use jstream_protocol::{CastDeviceInfo, QueryResult};

use crate::lock;

/// How long a scan listens for answers.
pub(crate) const SCAN_FOR: Duration = Duration::from_secs(3);
/// A read of `cast.devices` within this long of a scan's start doesn't start another.
pub(crate) const RESCAN_AFTER: Duration = Duration::from_secs(10);
/// How long a start waits for its device to answer.
pub(crate) const FIND_FOR: Duration = Duration::from_secs(3);
/// How many segments the playlist lists.
pub(crate) const LISTED_SEGMENTS: usize = 4;
/// The segments the stream holds before the device is told to load it: a full playlist,
/// so the receiver starts with a few seconds in hand and a stall on the network early on
/// doesn't empty its buffer at once.
pub(crate) const READY_SEGMENTS: usize = LISTED_SEGMENTS;
/// The encoding of a cast output with no encoder profile:
/// H.264 at a constant 8 Mbps with a keyframe, and so a segment, every 2 s, so the
/// device holds about 8 s in hand and rides out a dip on the network.
pub(crate) const DEFAULT_PROFILE: jstream_protocol::EncoderProfile =
    jstream_protocol::EncoderProfile {
        video: jstream_protocol::VideoEncoding {
            rate_control: jstream_protocol::RateControl::Cbr { kbps: 8000 },
            keyframe_interval_s: 2,
            ..jstream_protocol::EncoderProfile::DEFAULT.video
        },
        ..jstream_protocol::EncoderProfile::DEFAULT
    };
/// The sender ID JStream uses on the Cast channel.
const SENDER_ID: &str = "sender-jstream";

/// The scan: every device that answers within the time given.
pub(crate) type ScanFn = Arc<dyn Fn(Duration) -> Vec<Device> + Send + Sync>;

/// What a live cast's output thread drives: the device's playback, as the control
/// channel sees it.
pub(crate) trait CastPlayer: Send {
    /// The stream has segments: the device may load it.
    fn set_media_ready(&self);
    /// Where the cast is.
    fn state(&self) -> State;
    /// Stops the receiver app and closes the channel.
    fn stop(&mut self);
}

impl CastPlayer for CastLink {
    fn set_media_ready(&self) {
        CastLink::set_media_ready(self);
    }
    fn state(&self) -> State {
        CastLink::state(self)
    }
    fn stop(&mut self) {
        CastLink::stop(self);
    }
}

/// An opened cast, which the output thread's sink takes.
pub(crate) struct CastDest {
    /// The live stream the server serves and the sink fills.
    pub(crate) window: SharedWindow,
    /// The media server, kept open as long as the cast.
    pub(crate) server: Option<MediaServer>,
    /// The device's playback.
    pub(crate) player: Box<dyn CastPlayer>,
}

/// Opens a cast: `(device_id, title)` to an opened destination, or why not.
pub(crate) type OpenFn = Arc<dyn Fn(&str, &str) -> Result<CastDest, String> + Send + Sync>;

/// The scan that asks `to` ([`discover::MDNS`] for the network).
fn real_scan(to: SocketAddrV4) -> ScanFn {
    Arc::new(move |for_| {
        discover::scan(to, for_).unwrap_or_else(|err| {
            tracing::warn!(error = %err, "scanning for Cast devices");
            Vec::new()
        })
    })
}

/// The Cast roots a test trusts in place of Google's ([`Casting::trust_roots`]); `None`
/// trusts Google's.
type TrustedRoots = Arc<Mutex<Option<Arc<[Vec<u8>]>>>>;

/// The opener that finds its device by asking `to`, and checks it against `roots`.
fn real_open(to: SocketAddrV4, roots: TrustedRoots) -> OpenFn {
    Arc::new(move |device_id, title| {
        let roots = lock(&roots).clone();
        open_real(to, roots.as_deref(), device_id, title)
    })
}

/// Finds the device, starts the media server toward it and opens the channel, checking
/// the device against `roots` when given, Google's Cast roots otherwise.
fn open_real(
    to: SocketAddrV4,
    roots: Option<&[Vec<u8>]>,
    device_id: &str,
    title: &str,
) -> Result<CastDest, String> {
    let device = discover::find(to, device_id, FIND_FOR).map_err(|err| err.to_string())?;
    let addr: SocketAddrV4 = device.addr;
    let bind = local_addr_toward(*addr.ip()).map_err(|err| err.to_string())?;
    let window: SharedWindow = Arc::new(Mutex::new(LiveWindow::new(LISTED_SEGMENTS)));
    let server =
        MediaServer::start(bind, *addr.ip(), Arc::clone(&window)).map_err(|err| err.to_string())?;
    let config = SessionConfig {
        sender_id: SENDER_ID.into(),
        url: server.playlist_url(),
        title: title.to_owned(),
    };
    let link = match roots {
        None => CastLink::open(addr, config),
        Some(roots) => {
            let roots: Vec<&[u8]> = roots.iter().map(Vec::as_slice).collect();
            CastLink::open_trusting(addr, config, &roots)
        }
    }
    .map_err(|err| format!("casting to `{}`: {err}", device.name))?;
    tracing::info!(device = %device.name, %addr, "casting");
    Ok(CastDest {
        window,
        server: Some(server),
        player: Box::new(link),
    })
}

/// Why a cast ended, as an output's error reads it.
pub(crate) fn end_reason(reason: &EndReason) -> String {
    match reason {
        EndReason::Stopped => "the cast was stopped".into(),
        EndReason::LaunchFailed(why) => format!("the device didn't start the receiver: {why}"),
        EndReason::LoadFailed(why) => format!("the device couldn't play the stream: {why}"),
        EndReason::StartTimedOut => "the device didn't start playing within 20 s".into(),
        EndReason::Silent => "the device stopped answering".into(),
        EndReason::Closed => "the device closed the cast".into(),
        EndReason::Replaced => "someone else cast to the device, or it was stopped there".into(),
    }
}

#[derive(Default)]
struct ScanState {
    devices: Vec<CastDeviceInfo>,
    scanning: bool,
    started: Option<Instant>,
}

/// The engine's Cast devices: the latest scan's, and how to scan and open.
pub(crate) struct Casting {
    state: Mutex<ScanState>,
    scan: Mutex<ScanFn>,
    open: Mutex<OpenFn>,
    roots: TrustedRoots,
}

impl Casting {
    pub(crate) fn new() -> Self {
        let roots = TrustedRoots::default();
        Self {
            state: Mutex::new(ScanState::default()),
            scan: Mutex::new(real_scan(discover::MDNS)),
            open: Mutex::new(real_open(discover::MDNS, Arc::clone(&roots))),
            roots,
        }
    }

    /// Scans and finds devices by asking `to` instead of the mDNS group: a test's fake
    /// device on loopback, which needs none of the system's multicast.
    pub(crate) fn discover_at(&self, to: SocketAddrV4) {
        *lock(&self.scan) = real_scan(to);
        *lock(&self.open) = real_open(to, Arc::clone(&self.roots));
    }

    /// Checks the devices it casts to against `roots` (DER) instead of Google's Cast
    /// roots: a test's fake device, which signs with a test chain.
    pub(crate) fn trust_roots(&self, roots: Vec<Vec<u8>>) {
        *lock(&self.roots) = Some(roots.into());
    }

    /// Replaces the scan and the opener (tests).
    #[cfg(test)]
    pub(crate) fn replace(&self, scan: ScanFn, open: OpenFn) {
        *lock(&self.scan) = scan;
        *lock(&self.open) = open;
    }

    /// The opener.
    pub(crate) fn opener(&self) -> OpenFn {
        Arc::clone(&lock(&self.open))
    }

    /// `cast.devices`: what the latest scan found, starting one first when none ran in
    /// the last [`RESCAN_AFTER`]. `done` runs on the scan's thread when it ends.
    pub(crate) fn devices(self: &Arc<Self>, done: impl FnOnce() + Send + 'static) -> QueryResult {
        let mut st = lock(&self.state);
        let due = st.started.is_none_or(|at| at.elapsed() >= RESCAN_AFTER);
        if !st.scanning && due {
            st.scanning = true;
            st.started = Some(Instant::now());
            let me = Arc::clone(self);
            let scan = Arc::clone(&lock(&self.scan));
            let spawned = thread::Builder::new()
                .name("jstream-cast-scan".into())
                .spawn(move || {
                    let mut devices: Vec<CastDeviceInfo> = scan(SCAN_FOR)
                        .into_iter()
                        .map(|d| CastDeviceInfo {
                            id: d.id,
                            remote_name: d.name,
                            remote_model: d.model,
                            address: d.addr.to_string(),
                        })
                        .collect();
                    devices.sort_by(|a, b| {
                        (a.remote_name.to_lowercase(), &a.id)
                            .cmp(&(b.remote_name.to_lowercase(), &b.id))
                    });
                    devices.dedup_by(|a, b| a.id == b.id);
                    {
                        let mut st = lock(&me.state);
                        st.devices = devices;
                        st.scanning = false;
                    }
                    done();
                });
            if let Err(err) = spawned {
                tracing::warn!(error = %err, "starting the Cast scan");
                st.scanning = false;
            }
        }
        QueryResult::CastDevices {
            scanning: st.scanning,
            devices: st.devices.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;

    fn device(id: &str, name: &str) -> Device {
        Device {
            id: id.into(),
            name: name.into(),
            model: "Chromecast".into(),
            addr: "192.168.1.40:8009".parse().unwrap(),
        }
    }

    #[test]
    fn a_read_scans_once_and_lists_what_it_found() {
        let casting = Arc::new(Casting::new());
        let scans = Arc::new(Mutex::new(0));
        let counted = Arc::clone(&scans);
        casting.replace(
            Arc::new(move |_| {
                *lock(&counted) += 1;
                vec![
                    device("b", "bedroom"),
                    device("a", "Attic"),
                    device("a", "Attic"),
                ]
            }),
            Arc::new(|_, _| Err("no".into())),
        );
        let (tx, rx) = mpsc::channel();
        let first = casting.devices(move || tx.send(()).unwrap());
        assert_eq!(
            first,
            QueryResult::CastDevices {
                scanning: true,
                devices: vec![]
            }
        );
        rx.recv_timeout(Duration::from_secs(5)).unwrap();
        let QueryResult::CastDevices { scanning, devices } =
            casting.devices(|| panic!("rescanned"))
        else {
            unreachable!()
        };
        assert!(!scanning);
        let names: Vec<_> = devices.iter().map(|d| d.remote_name.as_str()).collect();
        assert_eq!(names, ["Attic", "bedroom"]);
        assert_eq!(devices[0].address, "192.168.1.40:8009");
        assert_eq!(*lock(&scans), 1);
    }

    #[test]
    fn every_end_reason_reads_as_a_sentence() {
        for r in [
            EndReason::Stopped,
            EndReason::LaunchFailed("X".into()),
            EndReason::LoadFailed("Y".into()),
            EndReason::StartTimedOut,
            EndReason::Silent,
            EndReason::Closed,
            EndReason::Replaced,
        ] {
            assert!(end_reason(&r).starts_with("the ") || end_reason(&r).starts_with("someone"));
        }
    }
}
