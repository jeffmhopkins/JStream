//! A cast output (ADR-0282) through the engine, with the device faked: `output.start`
//! opens the cast, the output thread cuts a segment into the live stream at each
//! keyframe and tells the device to load it once the playlist is full, a cast that
//! ends on the device's side fails the output with its reason, and `output.stop` stops
//! the device.
//! A healthy cast reports its start once and then stays quiet (#1943).
//! `cast.devices` scans once and says when it is done.

use super::super::{
    batch, block_on, code, connected, drain, edits, output_call, output_steps, query,
};
use super::{Fakes, fakes, pump_until, share};
use crate::cast::{CastDest, CastPlayer};
use crate::runtime::cpu_draw;
use crate::{Engine, InProcessControl};
use jstream_cast::dnssd::Device;
use jstream_cast::hls::LiveWindow;
use jstream_cast::session::{EndReason, State};
use jstream_control::{Control, EventStream};
use jstream_protocol::{Edit, Event, OutputId, OutputKind, OutputState, Query, QueryResult};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the fake device was told, and the state the test makes it report.
#[derive(Default)]
struct Seen {
    ready: bool,
    stopped: bool,
    state: Option<State>,
}

struct FakePlayer(Arc<Mutex<Seen>>);

impl CastPlayer for FakePlayer {
    fn set_media_ready(&self) {
        self.0.lock().unwrap().ready = true;
    }
    fn state(&self) -> State {
        self.0
            .lock()
            .unwrap()
            .state
            .clone()
            .unwrap_or(State::Playing)
    }
    fn stop(&mut self) {
        self.0.lock().unwrap().stopped = true;
    }
}

type Windows = Arc<Mutex<Vec<Arc<Mutex<LiveWindow>>>>>;

/// An engine with the cast output `tv`, whose opener hands out fake casts and records
/// each one's window and device, or fails with `fail` when it is set.
fn cast_engine(
    fakes: &Fakes,
    fail: Option<&'static str>,
) -> (
    Engine,
    InProcessControl,
    EventStream,
    Windows,
    Arc<Mutex<Seen>>,
) {
    let engine = Engine::new()
        .with_backends(share(&fakes.backends))
        .with_draw(cpu_draw());
    let windows: Windows = Arc::default();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (w, sn) = (Arc::clone(&windows), Arc::clone(&seen));
    engine.replace_casting(
        Arc::new(|_| Vec::new()),
        Arc::new(move |device_id, _title| {
            assert_eq!(device_id, "4f1e9c");
            if let Some(reason) = fail {
                return Err(reason.into());
            }
            let window = Arc::new(Mutex::new(LiveWindow::new(4)));
            w.lock().unwrap().push(Arc::clone(&window));
            *sn.lock().unwrap() = Seen::default();
            Ok(CastDest {
                window,
                server: None,
                player: Box::new(FakePlayer(Arc::clone(&sn))),
            })
        }),
    );
    let control = connected(&engine);
    let events = control.events();
    batch(
        &control,
        edits(vec![Edit::OutputCreate {
            output_id: OutputId::new("tv"),
            kind: OutputKind::Cast {
                device_id: "4f1e9c".into(),
                remote_device_name: "Living Room TV".into(),
            },
        }]),
    )
    .expect("output.create");
    (engine, control, events, windows, seen)
}

#[test]
fn a_cast_output_streams_segments_and_loads_once_the_playlist_is_full() {
    let fakes = fakes();
    let (engine, control, mut events, windows, seen) = cast_engine(&fakes, None);
    // A 1 s keyframe profile, so a full playlist is 4 s of stream rather than the
    // default's 8 s: the CPU pipeline on a loaded macOS runner can't encode 8 s of it
    // within `pump_until`'s bound.
    let mut profile = crate::cast::DEFAULT_PROFILE;
    profile.video.keyframe_interval_s = 1;
    batch(
        &control,
        edits(vec![
            Edit::EncoderCreate {
                profile_id: jstream_protocol::EncoderProfileId::new("short"),
                name: "1 s keyframes".into(),
                profile,
            },
            Edit::OutputSetEncoder {
                output_id: OutputId::new("tv"),
                profile_id: Some(jstream_protocol::EncoderProfileId::new("short")),
            },
        ]),
    )
    .expect("encoder edits");
    drain(&mut events);
    block_on(control.call(output_call("tv", true))).expect("output.start");
    assert_eq!(
        output_steps(&mut events),
        vec![OutputState::Starting, OutputState::Active]
    );
    let window = Arc::clone(&windows.lock().unwrap()[0]);
    assert!(
        pump_until(&fakes.clock, &fakes.audio, || seen.lock().unwrap().ready),
        "the device was never told to load the stream"
    );
    {
        let w = window.lock().unwrap();
        assert!(w.is_ready());
        assert!(w.get("init.mp4").is_some(), "no init segment");
        let playlist = w.playlist();
        assert!(
            (0..4).all(|n| playlist.contains(&format!("seg{n}.m4s"))),
            "{playlist}"
        );
    }
    let QueryResult::OutputStatus { cleartext, .. } = query(
        &control,
        Query::OutputStatus {
            output_id: OutputId::new("tv"),
        },
    )
    .expect("output.status") else {
        panic!("not output.status")
    };
    assert!(cleartext, "a cast sends the program unencrypted (ADR-0281)");
    block_on(control.call(output_call("tv", false))).expect("output.stop");
    assert_eq!(
        output_steps(&mut events),
        vec![OutputState::Stopping, OutputState::Stopped]
    );
    assert!(seen.lock().unwrap().stopped, "the device was not stopped");
    assert!(
        window
            .lock()
            .unwrap()
            .playlist()
            .ends_with("#EXT-X-ENDLIST\n")
    );
    drop(engine);
}

#[test]
fn a_cast_that_ends_on_the_device_fails_the_output() {
    let fakes = fakes();
    let (engine, control, mut events, _windows, seen) = cast_engine(&fakes, None);
    drain(&mut events);
    block_on(control.call(output_call("tv", true))).expect("output.start");
    seen.lock().unwrap().state = Some(State::Ended(EndReason::Replaced));
    let failed = pump_until(&fakes.clock, &fakes.audio, || {
        super::super::output_state(&control, "tv") == OutputState::Failed
    });
    assert!(
        failed,
        "the output kept running after the device's cast ended"
    );
    drop(engine);
}

#[test]
fn a_cast_that_cant_open_fails_the_start() {
    let fakes = fakes();
    let (_engine, control, mut events, _windows, _seen) = cast_engine(
        &fakes,
        Some("no Cast device with ID `4f1e9c` answered on the network"),
    );
    drain(&mut events);
    let err = block_on(control.call(output_call("tv", true))).expect_err("start fails");
    assert_eq!(code(&err), Some("action_failed"));
    assert!(err.to_string().contains("answered on the network"), "{err}");
}

#[test]
fn cast_devices_scans_once_and_says_when_it_is_done() {
    let fakes = fakes();
    let engine = Engine::new().with_backends(share(&fakes.backends));
    engine.replace_casting(
        Arc::new(|_| {
            vec![Device {
                id: "4f1e9c".into(),
                name: "Living Room TV".into(),
                model: "Chromecast".into(),
                addr: "192.168.1.40:8009".parse().unwrap(),
            }]
        }),
        Arc::new(|_, _| Err("unused".into())),
    );
    let control = connected(&engine);
    let mut events = control.events();
    drain(&mut events);
    let first = query(&control, Query::CastDevices).expect("cast.devices");
    assert_eq!(
        first,
        QueryResult::CastDevices {
            scanning: true,
            devices: vec![]
        }
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut changed = false;
    while !changed && std::time::Instant::now() < deadline {
        changed = drain(&mut events)
            .iter()
            .any(|e| matches!(e, Event::CastDevicesChanged {}));
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(changed, "no cast.devices_changed");
    let QueryResult::CastDevices { scanning, devices } =
        query(&control, Query::CastDevices).expect("cast.devices")
    else {
        panic!("not cast.devices")
    };
    assert!(!scanning);
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].remote_name, "Living Room TV");
}

#[test]
fn a_cast_output_with_no_profile_takes_a_keyframe_every_two_seconds_at_8_mbps() {
    let mut graph = jstream_graph::Graph::new();
    graph
        .apply(
            &[Edit::OutputCreate {
                output_id: OutputId::new("tv"),
                kind: OutputKind::Cast {
                    device_id: "4f1e9c".into(),
                    remote_device_name: String::new(),
                },
            }],
            None,
        )
        .expect("output.create");
    let (_, profile_id, profile) = crate::engine::encode_key(
        &graph,
        &OutputId::new("tv"),
        jstream_protocol::EncoderProfile::DEFAULT,
    );
    assert_eq!(profile_id, None);
    assert_eq!(profile.video.keyframe_interval_s, 2);
    assert_eq!(
        profile.video.rate_control,
        jstream_protocol::RateControl::Cbr { kbps: 8000 }
    );
    assert_eq!(profile.video.codec, jstream_protocol::VideoCodec::H264);
}

#[test]
fn a_cast_refuses_a_codec_other_than_h264() {
    let fakes = fakes();
    let (_engine, control, mut events, windows, _seen) = cast_engine(&fakes, None);
    let mut profile = jstream_protocol::EncoderProfile::DEFAULT;
    profile.video.codec = jstream_protocol::VideoCodec::Av1;
    batch(
        &control,
        edits(vec![
            Edit::EncoderCreate {
                profile_id: jstream_protocol::EncoderProfileId::new("av1"),
                name: "AV1".into(),
                profile,
            },
            Edit::OutputSetEncoder {
                output_id: OutputId::new("tv"),
                profile_id: Some(jstream_protocol::EncoderProfileId::new("av1")),
            },
        ]),
    )
    .expect("encoder edits");
    drain(&mut events);
    let err = block_on(control.call(output_call("tv", true))).expect_err("start fails");
    assert_eq!(code(&err), Some("action_failed"));
    assert!(err.to_string().contains("H.264 only"), "{err}");
    assert!(windows.lock().unwrap().is_empty(), "the device was cast to");
}

/// #1943: a healthy cast says it started once and then stays quiet. While the device
/// keeps playing, the feed carries no further `output.state_changed` and no
/// `cast.devices_changed`, however long the stream runs.
#[test]
fn a_healthy_cast_reports_its_start_once_and_then_stays_quiet() {
    let fakes = fakes();
    let (engine, control, mut events, _windows, seen) = cast_engine(&fakes, None);
    // 1 s keyframes, as in the full-playlist test, so the device loads after 4 s.
    let mut profile = crate::cast::DEFAULT_PROFILE;
    profile.video.keyframe_interval_s = 1;
    batch(
        &control,
        edits(vec![
            Edit::EncoderCreate {
                profile_id: jstream_protocol::EncoderProfileId::new("short"),
                name: "1 s keyframes".into(),
                profile,
            },
            Edit::OutputSetEncoder {
                output_id: OutputId::new("tv"),
                profile_id: Some(jstream_protocol::EncoderProfileId::new("short")),
            },
        ]),
    )
    .expect("encoder edits");
    drain(&mut events);
    block_on(control.call(output_call("tv", true))).expect("output.start");
    assert_eq!(
        output_steps(&mut events),
        vec![OutputState::Starting, OutputState::Active]
    );
    assert!(
        pump_until(&fakes.clock, &fakes.audio, || seen.lock().unwrap().ready),
        "the device was never told to load the stream"
    );
    // A few more seconds of stream with the device playing: several of the sink's
    // polls of the device, and several `stats.tick`s.
    let mut pumps = 0;
    assert!(pump_until(&fakes.clock, &fakes.audio, || {
        pumps += 1;
        pumps > 100
    }));
    let noise: Vec<Event> = drain(&mut events)
        .into_iter()
        .filter(|e| {
            !matches!(
                e,
                Event::StatsTick { .. }
                    | Event::MetersTick { .. }
                    | Event::SourceSizeChanged { .. }
            )
        })
        .collect();
    assert_eq!(noise, Vec::<Event>::new(), "a healthy cast kept reporting");
    assert_eq!(
        super::super::output_state(&control, "tv"),
        OutputState::Active
    );
    block_on(control.call(output_call("tv", false))).expect("output.stop");
    drop(engine);
}
