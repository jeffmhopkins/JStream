//! The cast output's engine side (docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md):
//! the `cast.devices` scan, and opening a cast at `output.start`.
//!
//! A scan runs on its own thread for [`SCAN_FOR`], at most once per [`RESCAN_AFTER`], and
//! only when something reads `cast.devices` (ADR-0281 §6). Opening a cast finds the
//! device by ID, starts the media server on the address toward it and opens the control
//! channel, all on the thread running the start, outside the engine's locks. The output
//! thread then muxes into the shared [`LiveWindow`](jstream_cast::hls::LiveWindow)
//! (`runtime::sink`).
//!
//! The scan and the opener are functions the engine holds, so the tests replace them
//! with fakes and send nothing.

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
/// How many segments the playlist lists (ADR-0282 §2).
pub(crate) const LISTED_SEGMENTS: usize = 4;
/// The segments the stream holds before the device is told to load it: a full playlist,
/// so the receiver starts with a few seconds in hand and a stall on the network early on
/// doesn't empty its buffer at once.
pub(crate) const READY_SEGMENTS: usize = LISTED_SEGMENTS;
/// The encoding of a cast output with no encoder profile (ADR-0292, amending ADR-0282 §3):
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

/// Finds the device, starts the media server toward it and opens the channel.
fn open_real(device_id: &str, title: &str) -> Result<CastDest, String> {
    let device = discover::find(device_id, FIND_FOR).map_err(|err| err.to_string())?;
    let addr: SocketAddrV4 = device.addr;
    let bind = local_addr_toward(*addr.ip()).map_err(|err| err.to_string())?;
    let window: SharedWindow = Arc::new(Mutex::new(LiveWindow::new(LISTED_SEGMENTS)));
    let server =
        MediaServer::start(bind, *addr.ip(), Arc::clone(&window)).map_err(|err| err.to_string())?;
    let link = CastLink::open(
        addr,
        SessionConfig {
            sender_id: SENDER_ID.into(),
            url: server.playlist_url(),
            title: title.to_owned(),
        },
    )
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
}

impl Casting {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(ScanState::default()),
            scan: Mutex::new(Arc::new(|for_| {
                discover::scan(for_).unwrap_or_else(|err| {
                    tracing::warn!(error = %err, "scanning for Cast devices");
                    Vec::new()
                })
            })),
            open: Mutex::new(Arc::new(open_real)),
        }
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
