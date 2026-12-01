//! Audio sources (C5): while an output runs, each audio-only source in the collection is
//! one mixer input, added when the source is created and removed when it is deleted. A
//! source that can't be recorded is unavailable and doesn't fail the output; a failed
//! stream is reopened, and an application is found again when it restarts. A media
//! file's sound (C9b) is one more input, fed while the program shows the file, and a
//! `browser` source's page audio is an input too, from when its page opens until it
//! closes.

use super::{add, batch, block_on, connected, create, drain, edits, output_call, output_state};
use crate::audio_sources::AudioStatus;
use crate::runtime::cpu_draw;
use crate::{Engine, RecordingPublish};
use jstream_control::Control;
use jstream_media::{AudioFormat, ChannelLayout, FrameSize, SampleFormat, Timebase};
use jstream_platform::fake::{
    FakeAudio, FakeAudioIo, FakeCapture, FakeClip, FakeClock, FakeCodecs, FakeGpuInterop,
    FakeMediaDecoders, FakeVideoDevices,
};
use jstream_platform::{AudioInputTarget, AudioProcess, Backends};
use jstream_protocol::{
    AssetRoot, Batch, Edit, Event, ItemId, OutputId, OutputState, Reference, Settings, SourceId,
    SourceKind,
};
use serde_json::json;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

pub(super) fn engine(audio: &FakeAudioIo, clock: &FakeClock) -> Engine {
    engine_with(audio, clock, FakeMediaDecoders::new())
}

fn engine_with(audio: &FakeAudioIo, clock: &FakeClock, media: FakeMediaDecoders) -> Engine {
    let backends = Backends {
        clock: Arc::new(clock.clone()),
        video_devices: Arc::new(FakeVideoDevices::new(clock.clone())),
        capture: Arc::new(FakeCapture::new(
            clock.clone(),
            FrameSize::new(64, 36).expect("size"),
        )),
        audio: Arc::new(audio.clone()),
        codecs: Arc::new(FakeCodecs),
        gpu: Arc::new(FakeGpuInterop),
        vcam: None,
        media: Arc::new(media),
    };
    Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_draw(cpu_draw())
        .with_publish(Box::new(RecordingPublish::new()))
}

pub(super) fn audio_source(id: &str, kind: &str, setting: Option<(&str, &str)>) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.into(),
        kind: SourceKind::Builtin { kind: kind.into() },
        settings: Settings(
            setting
                .map(|(k, v)| (k.to_owned(), json!(v)))
                .into_iter()
                .collect(),
        ),
        duplicated_from: None,
    }
}

fn delete(id: &str) -> Edit {
    Edit::SourceDelete {
        source_id: SourceId::new(id),
    }
}

fn game(pid: u32) -> AudioProcess {
    AudioProcess {
        pid,
        parent_pid: Some(4),
        exe: "game.exe".into(),
    }
}

/// Waits up to five seconds for `done`.
pub(super) fn eventually(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        thread::sleep(Duration::from_millis(10));
    }
    done()
}

/// The fake's open inputs, in a stable order.
fn inputs(audio: &FakeAudioIo) -> Vec<String> {
    let mut targets: Vec<String> = audio
        .input_targets()
        .iter()
        .map(|t| format!("{t:?}"))
        .collect();
    targets.sort();
    targets
}

fn names(targets: &[AudioInputTarget]) -> Vec<String> {
    let mut names: Vec<String> = targets.iter().map(|t| format!("{t:?}")).collect();
    names.sort();
    names
}

fn status(engine: &Engine, id: &str) -> Option<AudioStatus> {
    engine.audio_status(&SourceId::new(id))
}

#[test]
fn audio_sources_follow_the_collection_into_the_mixer() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);

    // A collection without audio sources records nothing: the default microphone and
    // desktop audio are sources of their own, which a new collection starts with
    // (ADR-0276), so nothing is heard that the Mixer doesn't show.
    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    assert_eq!(inputs(&audio), names(&[]));

    // An audio source records its device.
    batch(
        &control,
        Batch::single(audio_source("mic", "audio_input", None)),
    )
    .expect("mic");
    assert!(
        eventually(|| inputs(&audio) == names(&[AudioInputTarget::DefaultInput])),
        "{:?}",
        inputs(&audio)
    );
    assert!(eventually(
        || status(&engine, "mic") == Some(AudioStatus::Recording)
    ));

    // A device that isn't there, and an application that isn't running, are unavailable
    // and leave the output running.
    batch(
        &control,
        edits(vec![
            audio_source("usb", "audio_input", Some(("device", "usb-mic"))),
            audio_source("game", "app_audio", Some(("exe", "Game.exe"))),
            audio_source("desk", "desktop_audio", None),
        ]),
    )
    .expect("more sources");
    assert!(eventually(|| matches!(
        status(&engine, "game"),
        Some(AudioStatus::Unavailable(reason)) if reason == "Game.exe is not running"
    )));
    assert!(matches!(
        status(&engine, "usb"),
        Some(AudioStatus::Unavailable(_))
    ));
    assert_eq!(status(&engine, "desk"), Some(AudioStatus::Recording));
    assert_eq!(output_state(&control, "yt"), OutputState::Active);

    // The application starts: it is found on the next tick.
    audio.set_processes(vec![game(40)]);
    assert!(eventually(
        || status(&engine, "game") == Some(AudioStatus::Recording)
    ));
    assert!(
        audio
            .input_targets()
            .contains(&AudioInputTarget::ProcessLoopback { pid: 40 })
    );

    // It restarts under a new process ID: the input follows it.
    audio.set_processes(vec![game(41)]);
    assert!(
        eventually(|| {
            let targets = audio.input_targets();
            targets.contains(&AudioInputTarget::ProcessLoopback { pid: 41 })
                && !targets.contains(&AudioInputTarget::ProcessLoopback { pid: 40 })
        }),
        "{:?}",
        inputs(&audio)
    );

    // Every device is unplugged: the streams fail and are reopened.
    audio.unplug();
    assert!(
        eventually(|| inputs(&audio)
            == names(&[
                AudioInputTarget::DefaultInput,
                AudioInputTarget::DefaultOutputLoopback,
                AudioInputTarget::ProcessLoopback { pid: 41 },
            ])),
        "{:?}",
        inputs(&audio)
    );

    // Deleting a source removes its input; deleting the last leaves nothing recording,
    // the microphone and desktop audio included (ADR-0276).
    batch(&control, Batch::single(delete("game"))).expect("delete game");
    assert!(eventually(|| inputs(&audio)
        == names(&[
            AudioInputTarget::DefaultInput,
            AudioInputTarget::DefaultOutputLoopback,
        ])));
    assert_eq!(status(&engine, "game"), None);
    batch(
        &control,
        edits(vec![delete("mic"), delete("usb"), delete("desk")]),
    )
    .expect("delete the rest");
    assert!(
        eventually(|| inputs(&audio).is_empty()),
        "{:?}",
        inputs(&audio)
    );

    // Stopping the output closes them all.
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
}

#[test]
fn a_settings_change_reopens_the_input_and_stopping_clears_the_status() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    batch(
        &control,
        Batch::single(audio_source("mic", "audio_input", Some(("device", "nope")))),
    )
    .expect("mic");
    // Not recorded while no output runs.
    assert_eq!(status(&engine, "mic"), None);

    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(matches!(
        status(&engine, "mic"),
        Some(AudioStatus::Unavailable(_))
    ));
    assert_eq!(audio.input_targets(), vec![]);

    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("mic"),
            patch: Settings(
                [("device".to_owned(), json!(jstream_platform::fake::FAKE_MIC))]
                    .into_iter()
                    .collect(),
            ),
        }),
    )
    .expect("pick the fake microphone");
    assert!(eventually(
        || status(&engine, "mic") == Some(AudioStatus::Recording)
    ));
    assert_eq!(
        audio.input_targets(),
        vec![AudioInputTarget::Input(jstream_platform::DeviceId::new(
            jstream_platform::fake::FAKE_MIC
        ))]
    );

    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
    assert_eq!(status(&engine, "mic"), None);
}

/// A `desktop_audio` source with a `device` records what that output device plays,
/// rather than the default output's.
#[test]
fn desktop_audio_with_a_device_records_that_output() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let speakers = jstream_platform::fake::FAKE_SPEAKERS;
    batch(
        &control,
        Batch::single(audio_source(
            "desk",
            "desktop_audio",
            Some(("device", speakers)),
        )),
    )
    .expect("desk");
    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(eventually(
        || status(&engine, "desk") == Some(AudioStatus::Recording)
    ));
    assert_eq!(
        audio.input_targets(),
        vec![AudioInputTarget::OutputLoopback(
            jstream_platform::DeviceId::new(speakers)
        )]
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
}

/// Shows or hides the item that places the media file.
fn show_clip(control: &crate::InProcessControl, visible: bool) {
    batch(
        control,
        Batch::single(Edit::ItemSetVisible {
            item_id: ItemId::new("i1"),
            scene_id: None,
            visible,
        }),
    )
    .expect("shown or hidden");
}

/// Moves the clock on by `ms` in 20 ms steps, re-planning at each as the program mix
/// does, so the file's frames are taken and its decoder reads on.
fn run_for(engine: &Engine, clock: &FakeClock, ms: u64) {
    for _ in 0..ms / 20 {
        clock.advance(20_000);
        engine.replan();
        thread::sleep(Duration::from_millis(2));
    }
}

#[test]
fn a_media_files_sound_is_mixed_while_the_program_shows_it() {
    let dir = std::env::temp_dir().join(format!("jstream-core-media-audio-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a folder");
    let path = dir.join("clip.mp4");
    std::fs::write(&path, b"fake").expect("the file");
    let path = path.canonicalize().expect("the file");
    let media = FakeMediaDecoders::new();
    media.add(
        &path,
        FakeClip {
            size: FrameSize::new(4, 2).expect("a size"),
            frame_period: Timebase::new(1, 25).expect("a time base"),
            frames: 25,
            key_every: 5,
            audio: Some(FakeAudio {
                format: AudioFormat::new(
                    44_100,
                    ChannelLayout::Stereo,
                    SampleFormat::F32Interleaved,
                )
                .expect("a format"),
                block_frames: 1024,
                blocks: 43,
            }),
        },
    );
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine_with(&audio, &clock, media.clone());
    let control = connected(&engine);
    let mut events = control.events();
    // The engine canonicalizes the path itself, so the fake is keyed by the canonical
    // path; the setting drops Windows' verbatim `\\?\` prefix, which an `absolute`
    // asset path refuses as two leading separators.
    let setting = path.to_string_lossy();
    let file = Reference::Asset {
        root: AssetRoot::Absolute,
        path: setting.strip_prefix(r"\\?\").unwrap_or(&setting).to_owned(),
    };
    let video: Settings = Settings(
        [
            ("file", file.to_value()),
            ("loop", json!(true)),
            ("speed", json!(1.0)),
            ("restart_on_show", json!(false)),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect(),
    );
    batch(
        &control,
        edits(vec![
            create("a"),
            Edit::SourceCreate {
                source_id: SourceId::new("clip"),
                name: "clip".into(),
                kind: SourceKind::Builtin {
                    kind: "media".into(),
                },
                settings: video,
                duplicated_from: None,
            },
            add("a", "i1", "clip"),
        ]),
    )
    .expect("a scene showing the file");
    assert!(engine.settle_sources(), "the file opened");
    // Not mixed while no output runs.
    assert_eq!(status(&engine, "clip"), None);

    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(eventually(
        || status(&engine, "clip") == Some(AudioStatus::Recording)
    ));
    // A video's sound opens no device.
    assert!(inputs(&audio).is_empty(), "{:?}", inputs(&audio));
    let packets = |engine: &Engine| engine.audio_packets(&SourceId::new("clip")).unwrap_or(0);
    assert!(
        eventually(|| {
            run_for(&engine, &clock, 100);
            packets(&engine) >= 20
        }),
        "the file's sound reaches its mixer input: {}",
        packets(&engine)
    );

    // The count once two reads a reconcile pass apart agree.
    let settled = |engine: &Engine| {
        let mut last = packets(engine);
        for _ in 0..20 {
            thread::sleep(Duration::from_millis(700));
            let now = packets(engine);
            if now == last {
                return now;
            }
            last = now;
        }
        panic!("the count never settled: {last}");
    };

    // Hidden, it is silent: once what was handed on ahead is counted, no more comes.
    show_clip(&control, false);
    run_for(&engine, &clock, 200);
    let hidden = settled(&engine);
    run_for(&engine, &clock, 400);
    assert_eq!(settled(&engine), hidden, "nothing while hidden");

    // Shown again, it is heard again.
    show_clip(&control, true);
    assert!(
        eventually(|| {
            run_for(&engine, &clock, 100);
            packets(&engine) > hidden + 10
        }),
        "heard again: {} after {hidden}",
        packets(&engine)
    );

    // The routing (D5) finds its input as an audio source's: it is metered.
    let metered = |events: &mut jstream_control::EventStream| {
        engine.emit_meters_tick();
        drain(events)
            .into_iter()
            .rev()
            .find_map(|event| match event {
                Event::MetersTick { sources, .. } => Some(
                    sources
                        .into_iter()
                        .map(|s| s.source_id.as_str().to_owned())
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .expect("a meters.tick while the program runs")
    };
    assert_eq!(metered(&mut events), ["clip"]);
    // Its audio off, its input closes; on again, it opens again.
    let set_audio = |enabled: bool| {
        batch(
            &control,
            Batch::single(Edit::SourceSetAudio {
                source_id: SourceId::new("clip"),
                enabled: Some(enabled),
                follow: None,
                gain_db: None,
                muted: None,
            }),
        )
        .expect("source.set_audio");
    };
    set_audio(false);
    assert!(eventually(|| status(&engine, "clip").is_none()));
    assert!(metered(&mut events).is_empty());
    set_audio(true);
    assert!(eventually(
        || status(&engine, "clip") == Some(AudioStatus::Recording)
    ));
    assert_eq!(metered(&mut events), ["clip"]);

    // Its input runs the source's audio filters (ADR-0026): a gain of -60 dB brings its
    // metered peak down a thousandfold, and removing the filter brings the level back.
    // The mixer runs as the fake device takes blocks, here silence from the microphone
    // and desktop, so the peak is the file's.
    let peak = |events: &mut jstream_control::EventStream| {
        for _ in 0..10 {
            audio.deliver(480, 0.0);
            clock.advance(10_000);
            engine.replan();
            thread::sleep(Duration::from_millis(2));
        }
        engine.emit_meters_tick();
        drain(events)
            .into_iter()
            .rev()
            .find_map(|event| match event {
                Event::MetersTick { sources, .. } => Some(
                    sources
                        .into_iter()
                        .find(|s| s.source_id.as_str() == "clip")
                        .map_or(0.0, |s| s.peak[0].get().max(s.peak[1].get())),
                ),
                _ => None,
            })
            .unwrap_or(0.0)
    };
    // Each fake block holds one level, from 1/128 to 1/2.
    let heard = |peak: f32| peak >= 1.0 / 128.0;
    assert!(
        eventually(|| heard(peak(&mut events))),
        "the file is metered"
    );
    let owner = || jstream_protocol::FilterOwner::Source {
        source_id: SourceId::new("clip"),
    };
    batch(
        &control,
        Batch::single(Edit::FilterAdd {
            owner: owner(),
            chain: jstream_protocol::FilterChain::Audio,
            filter_id: jstream_protocol::FilterId::new("quiet"),
            kind: "gain".into(),
            settings: Settings([("gain_db".to_owned(), json!(-60.0))].into_iter().collect()),
            enabled: None,
            index: None,
        }),
    )
    .expect("filter.add");
    // Two ticks, so the first drops a peak held from before the filter. The loudest
    // block, 1/2, comes out at 0.0005.
    assert!(
        eventually(|| {
            peak(&mut events);
            let quiet = peak(&mut events);
            quiet > 0.0 && quiet < 0.001
        }),
        "the gain filter runs on the file's input"
    );
    batch(
        &control,
        Batch::single(Edit::FilterRemove {
            owner: owner(),
            filter_id: jstream_protocol::FilterId::new("quiet"),
        }),
    )
    .expect("filter.remove");
    assert!(
        eventually(|| {
            peak(&mut events);
            heard(peak(&mut events))
        }),
        "the level comes back once the filter is removed"
    );

    // Deleting the source removes its input.
    batch(
        &control,
        edits(vec![
            Edit::ItemRemove {
                item_id: ItemId::new("i1"),
            },
            delete("clip"),
        ]),
    )
    .expect("deleted");
    assert!(eventually(|| status(&engine, "clip").is_none()));
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn the_program_mix_feeds_the_audio_scope_while_an_output_runs() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let scope = engine.audio_scope();
    let mut window = [0.0f32; 256];
    assert_eq!(
        scope.latest(&mut window),
        (0, 0),
        "no mix before an output runs"
    );

    // The default microphone and desktop sources each deliver a steady 0.25: the scope
    // sees their mix (the mixer's latency and resampler settle first).
    batch(
        &control,
        edits(vec![
            audio_source("mic", "audio_input", None),
            audio_source("desk", "desktop_audio", None),
        ]),
    )
    .expect("the default audio sources");
    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(
        eventually(|| {
            audio.deliver(480, 0.25);
            clock.advance(10_000);
            let (_, rate) = scope.latest(&mut window);
            rate == 48_000 && window.iter().any(|&s| s > 0.1)
        }),
        "the scope saw no audio: {window:?}"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// #362: a `waveform` drawing a bus gets that bus's audio from the mixer thread, not
/// the program mix's: here the desktop sends only into `vod`, so the bus's scope moves
/// while the program mix stays silent.
#[test]
fn a_bus_a_source_draws_feeds_its_scope_while_an_output_runs() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let vod = jstream_protocol::BusId::new("vod");
    batch(
        &control,
        edits(vec![
            audio_source("desk", "desktop_audio", None),
            Edit::BusCreate {
                bus_id: vod.clone(),
                name: "VOD".into(),
            },
            Edit::SendSet {
                source_id: SourceId::new("desk"),
                bus_id: vod.clone(),
                gain_db: jstream_protocol::Finite32::ZERO,
            },
            Edit::SendRemove {
                source_id: SourceId::new("desk"),
                bus_id: jstream_protocol::BusId::master(),
            },
            Edit::SourceCreate {
                source_id: SourceId::new("wave"),
                name: "Waveform".into(),
                kind: SourceKind::Builtin {
                    kind: "waveform".into(),
                },
                settings: Settings(
                    [("audio".to_owned(), json!({"type": "bus", "bus_id": "vod"}))]
                        .into_iter()
                        .collect(),
                ),
                duplicated_from: None,
            },
        ]),
    )
    .expect("created");
    let scopes = engine.audio_scopes();
    let bus = scopes.bus(&vod);
    let program = engine.audio_scope();
    let mut window = [0.0f32; 256];

    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(
        eventually(|| {
            audio.deliver(480, 0.25);
            clock.advance(10_000);
            let (_, rate) = bus.latest(&mut window);
            rate == 48_000 && window.iter().any(|&s| s > 0.1)
        }),
        "the bus's scope saw no audio: {window:?}"
    );
    let (written, _) = program.latest(&mut window);
    assert!(written > 0, "the program mix is fed too");
    assert!(
        window.iter().all(|&s| s.abs() < 1e-3),
        "the program mix has no send from the desktop: {window:?}"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// A bus's monitor (D9) plays the bus on its device while an output runs: `vod`'s on
/// the default output hears the desktop, which sends only to `vod`, and the master's on
/// the fake speakers hears nothing from it. A device that isn't there leaves the
/// monitor unavailable, taking it away closes its stream, and stopping closes the rest.
#[test]
fn a_bus_monitor_plays_its_bus_on_its_device_while_an_output_runs() {
    use jstream_protocol::{BusId, BusMonitor, Finite32, MonitorTap};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let vod = BusId::new("vod");
    let monitor = |bus_id: &BusId, device: &str, tap| Edit::BusSetMonitor {
        bus_id: bus_id.clone(),
        monitor: Some(BusMonitor {
            device: device.into(),
            tap,
        }),
    };
    batch(
        &control,
        edits(vec![
            audio_source("desk", "desktop_audio", None),
            Edit::BusCreate {
                bus_id: vod.clone(),
                name: "VOD".into(),
            },
            Edit::SendSet {
                source_id: SourceId::new("desk"),
                bus_id: vod.clone(),
                gain_db: Finite32::ZERO,
            },
            Edit::SendRemove {
                source_id: SourceId::new("desk"),
                bus_id: BusId::master(),
            },
            monitor(
                &BusId::master(),
                jstream_platform::fake::FAKE_SPEAKERS,
                MonitorTap::PreFilters,
            ),
            monitor(&vod, "", MonitorTap::PostFilters),
        ]),
    )
    .expect("created");
    // Nothing plays while no output runs.
    assert_eq!(engine.monitor_status(&vod), None);
    assert_eq!(audio.open_streams(), 0);

    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(eventually(|| {
        engine.monitor_status(&vod) == Some(AudioStatus::Recording)
            && engine.monitor_status(&BusId::master()) == Some(AudioStatus::Recording)
    }));
    // The desktop input and the two monitors: master's opened first, in bus order.
    assert_eq!(audio.open_streams(), 3);
    let mut heard = Vec::new();
    assert!(
        eventually(|| {
            audio.deliver(480, 0.25);
            clock.advance(10_000);
            heard = audio.render(480);
            heard.len() == 2 && heard[1].iter().any(|&s| s > 0.2)
        }),
        "vod's monitor played no audio"
    );
    assert!(
        heard[0].iter().all(|&s| s.abs() < 1e-3),
        "the master's monitor hears no desktop"
    );

    // A device that isn't there: the monitor is unavailable, and its stream closes.
    batch(
        &control,
        Batch::single(monitor(&vod, "nope", MonitorTap::PreFilters)),
    )
    .expect("another device");
    assert!(eventually(|| matches!(
        engine.monitor_status(&vod),
        Some(AudioStatus::Unavailable(_))
    )));
    assert_eq!(audio.open_streams(), 2);

    // Taken away, it has no status; stopping closes the master's too.
    batch(
        &control,
        Batch::single(Edit::BusSetMonitor {
            bus_id: vod.clone(),
            monitor: None,
        }),
    )
    .expect("no monitor");
    assert!(eventually(|| engine.monitor_status(&vod).is_none()));
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
    assert_eq!(engine.monitor_status(&BusId::master()), None);
}

/// Sources that open through the browser backend, `browser` and its `youtube_chat`
/// preset, are built again when the host gives the engine its backend after they
/// exist (review B1 on #375).
#[test]
fn browser_presets_open_once_the_backend_arrives() {
    use jstream_browser::PageLocation;
    use jstream_browser::fake::FakeBrowser;

    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            audio_source("page", "browser", Some(("url", "https://example.com/"))),
            audio_source("chat", "youtube_chat", Some(("video", "dQw4w9WgXcQ"))),
        ]),
    )
    .expect("sources");
    // Long enough for both builds to fail for want of a backend.
    thread::sleep(Duration::from_millis(200));

    let browser = FakeBrowser::new();
    let _engine = engine.with_browser(browser.clone());
    assert!(
        eventually(|| browser.pages().len() == 2),
        "{:?}",
        browser.pages().len()
    );
    let mut opened: Vec<String> = browser
        .pages()
        .iter()
        .map(|page| match &page.spec().location {
            PageLocation::Web(url) => url.to_string(),
            other => format!("{other:?}"),
        })
        .collect();
    opened.sort();
    assert_eq!(
        opened,
        [
            "https://example.com/",
            "https://www.youtube.com/live_chat?is_popout=1&v=dQw4w9WgXcQ"
        ]
    );
}

#[test]
fn a_browser_page_is_recorded_as_an_input_of_its_own() {
    use jstream_browser::fake::FakeBrowser;

    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let browser = FakeBrowser::new();
    let engine = engine(&audio, &clock).with_browser(browser.clone());
    let control = connected(&engine);
    let mut events = control.events();
    block_on(control.call(output_call("yt", true))).expect("output.start");

    batch(
        &control,
        Batch::single(audio_source(
            "page",
            "browser",
            Some(("url", "https://example.com/")),
        )),
    )
    .expect("page");
    assert!(eventually(
        || status(&engine, "page") == Some(AudioStatus::Recording)
    ));
    let pages = browser.pages();
    assert_eq!(pages.len(), 1);
    // The routing finds the page's input, as it does an audio source's.
    engine.emit_meters_tick();
    let metered = drain(&mut events)
        .into_iter()
        .rev()
        .find_map(|event| match event {
            Event::MetersTick { sources, .. } => Some(sources),
            _ => None,
        });
    assert!(
        metered.is_some_and(|sources| sources.iter().any(|s| s.source_id.as_str() == "page")),
        "the page is metered"
    );
    // A page's audio opens no device.
    assert_eq!(inputs(&audio), names(&[]));

    // Turning the page's audio off closes its input but keeps the page; turning it on
    // records the same page again.
    let page_metered = |events: &mut jstream_control::EventStream| {
        engine.emit_meters_tick();
        drain(events)
            .into_iter()
            .rev()
            .find_map(|event| match event {
                Event::MetersTick { sources, .. } => Some(sources),
                _ => None,
            })
            .is_some_and(|sources| sources.iter().any(|s| s.source_id.as_str() == "page"))
    };
    let set_audio = |enabled| Edit::SourceSetAudio {
        source_id: SourceId::new("page"),
        enabled: Some(enabled),
        follow: None,
        gain_db: None,
        muted: None,
    };
    batch(&control, Batch::single(set_audio(false))).expect("audio off");
    assert!(eventually(|| status(&engine, "page").is_none()));
    assert!(!page_metered(&mut events), "an off page isn't metered");
    assert_eq!(browser.pages().len(), 1);
    assert!(!pages[0].is_closed());
    batch(&control, Batch::single(set_audio(true))).expect("audio on");
    assert!(eventually(
        || status(&engine, "page") == Some(AudioStatus::Recording)
    ));
    assert!(page_metered(&mut events), "the page is metered again");
    assert_eq!(browser.pages().len(), 1);

    // A new address opens a new page, whose audio replaces the old page's.
    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: SourceId::new("page"),
            patch: Settings(
                [("url".to_owned(), json!("https://example.org/"))]
                    .into_iter()
                    .collect(),
            ),
        }),
    )
    .expect("new address");
    assert!(eventually(
        || browser.pages().len() == 2 && pages[0].is_closed()
    ));
    assert!(eventually(
        || status(&engine, "page") == Some(AudioStatus::Recording)
    ));

    // Deleting the source closes its page and its input.
    batch(&control, Batch::single(delete("page"))).expect("delete page");
    assert!(eventually(|| browser.pages().iter().all(|p| p.is_closed())));
    assert!(eventually(|| status(&engine, "page").is_none()));

    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
}

/// #459: a `waveform` drawing a source gets that source's audio after its own fader,
/// before any bus, from the mixer thread: here the desktop is at -6 dB and sends to no
/// bus, so its scope reads half the delivered level while the program mix carries only
/// the microphone at full level. Muted, the source draws silence.
#[test]
fn a_source_a_source_draws_feeds_its_scope_after_its_fader() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![
            audio_source("mic", "audio_input", None),
            audio_source("desk", "desktop_audio", None),
            Edit::SourceSetAudio {
                source_id: SourceId::new("desk"),
                enabled: None,
                follow: None,
                gain_db: Some(jstream_protocol::Finite32::new(-6.0).expect("finite")),
                muted: None,
            },
            Edit::SendRemove {
                source_id: SourceId::new("desk"),
                bus_id: jstream_protocol::BusId::master(),
            },
            Edit::SourceCreate {
                source_id: SourceId::new("wave"),
                name: "Waveform".into(),
                kind: SourceKind::Builtin {
                    kind: "waveform".into(),
                },
                settings: Settings(
                    [(
                        "audio_source".to_owned(),
                        json!({"type": "source", "source_id": "desk"}),
                    )]
                    .into_iter()
                    .collect(),
                ),
                duplicated_from: None,
            },
        ]),
    )
    .expect("created");
    let scopes = engine.audio_scopes();
    let desk = scopes.source(&SourceId::new("desk"));
    let program = engine.audio_scope();
    let mut window = [0.0f32; 256];
    let near = |window: &[f32], level: f32| window.iter().all(|&s| (s - level).abs() < 0.01);

    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(
        eventually(|| {
            audio.deliver(480, 0.25);
            clock.advance(10_000);
            let (_, rate) = desk.latest(&mut window);
            rate == 48_000 && near(&window, 0.125)
        }),
        "the source's scope didn't read it after its -6 dB fader: {window:?}"
    );
    program.latest(&mut window);
    assert!(
        near(&window, 0.25),
        "the program mix carries the microphone only: {window:?}"
    );

    batch(
        &control,
        edits(vec![Edit::SourceSetAudio {
            source_id: SourceId::new("desk"),
            enabled: None,
            follow: None,
            gain_db: None,
            muted: Some(true),
        }]),
    )
    .expect("muted");
    assert!(
        eventually(|| {
            audio.deliver(480, 0.25);
            clock.advance(10_000);
            let (_, rate) = desk.latest(&mut window);
            rate == 48_000 && near(&window, 0.0)
        }),
        "a muted source draws silence: {window:?}"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// The routing (D5) finds the inputs the program stage opens: an audio source that
/// records is metered in `meters.tick`. Turning its audio off closes its input and drops
/// its meter, and doesn't bring the default microphone and desktop back; turning it on
/// opens it again.
#[test]
fn recording_audio_sources_are_routed_and_metered() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        Batch::single(audio_source("desk", "desktop_audio", None)),
    )
    .expect("desk");
    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(eventually(
        || status(&engine, "desk") == Some(AudioStatus::Recording)
    ));
    let metered = |events: &mut jstream_control::EventStream| {
        engine.emit_meters_tick();
        drain(events)
            .into_iter()
            .rev()
            .find_map(|event| match event {
                Event::MetersTick { sources, .. } => Some(
                    sources
                        .into_iter()
                        .map(|s| s.source_id.as_str().to_owned())
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            })
            .expect("a meters.tick while the program runs")
    };
    assert_eq!(metered(&mut events), ["desk"]);

    batch(
        &control,
        Batch::single(Edit::SourceSetAudio {
            source_id: SourceId::new("desk"),
            enabled: Some(false),
            follow: None,
            gain_db: None,
            muted: None,
        }),
    )
    .expect("audio off");
    assert!(
        eventually(|| inputs(&audio).is_empty()),
        "{:?}",
        inputs(&audio)
    );
    assert_eq!(status(&engine, "desk"), None);
    assert!(metered(&mut events).is_empty());

    batch(
        &control,
        Batch::single(Edit::SourceSetAudio {
            source_id: SourceId::new("desk"),
            enabled: Some(true),
            follow: None,
            gain_db: None,
            muted: None,
        }),
    )
    .expect("audio on");
    assert!(eventually(
        || status(&engine, "desk") == Some(AudioStatus::Recording)
    ));
    assert_eq!(
        inputs(&audio),
        names(&[AudioInputTarget::DefaultOutputLoopback])
    );
    assert_eq!(metered(&mut events), ["desk"]);
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// #716: a `webcam` source records its device's paired audio input, alongside the
/// defaults (a webcam's microphone isn't an audio source for that rule). A device with
/// no paired input, or one that isn't connected, is unavailable; turning the source's
/// audio off, removing its last send or deleting it closes its input.
#[test]
fn a_webcam_records_its_paired_audio_input() {
    use jstream_platform::fake::{FAKE_CAPTURE_CARD, FAKE_MIC, FAKE_WEBCAM};

    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let mic = AudioInputTarget::Input(jstream_platform::DeviceId::new(FAKE_MIC));

    // The first device listed (the fake webcam) when `device` is empty, and by its ID.
    batch(
        &control,
        edits(vec![
            audio_source("cam", "webcam", None),
            audio_source("named", "webcam", Some(("device", FAKE_WEBCAM))),
            audio_source("card", "webcam", Some(("device", FAKE_CAPTURE_CARD))),
            audio_source("gone", "webcam", Some(("device", "unplugged"))),
        ]),
    )
    .expect("webcams");
    assert!(eventually(|| status(&engine, "cam")
        == Some(AudioStatus::Recording)
        && status(&engine, "named") == Some(AudioStatus::Recording)));
    assert_eq!(
        status(&engine, "card"),
        Some(AudioStatus::Unavailable(
            "Fake capture card has no paired audio input".into()
        ))
    );
    assert_eq!(
        status(&engine, "gone"),
        Some(AudioStatus::Unavailable(
            "the video device unplugged is not connected".into()
        ))
    );
    assert_eq!(inputs(&audio), names(&[mic.clone(), mic.clone()]));
    assert_eq!(output_state(&control, "yt"), OutputState::Active);

    // Its audio off, the webcam's input closes; on again, it opens again.
    let set_audio = |enabled: bool| {
        batch(
            &control,
            Batch::single(Edit::SourceSetAudio {
                source_id: SourceId::new("named"),
                enabled: Some(enabled),
                follow: None,
                gain_db: None,
                muted: None,
            }),
        )
        .expect("source.set_audio");
    };
    set_audio(false);
    assert!(eventually(|| status(&engine, "named").is_none()
        && audio.input_targets().iter().filter(|t| **t == mic).count()
            == 1));
    set_audio(true);
    assert!(eventually(
        || status(&engine, "named") == Some(AudioStatus::Recording)
    ));

    // The microphone opens only while the source has a send: without its master send it
    // closes, whatever its audio settings say, and a send opens it again.
    let mics = || audio.input_targets().iter().filter(|t| **t == mic).count();
    batch(
        &control,
        Batch::single(Edit::SendRemove {
            source_id: SourceId::new("named"),
            bus_id: jstream_protocol::BusId::master(),
        }),
    )
    .expect("send.remove");
    assert!(eventually(
        || status(&engine, "named").is_none() && mics() == 1
    ));
    batch(
        &control,
        Batch::single(Edit::SendSet {
            source_id: SourceId::new("named"),
            bus_id: jstream_protocol::BusId::master(),
            gain_db: jstream_protocol::Finite32::ZERO,
        }),
    )
    .expect("send.set");
    assert!(eventually(|| status(&engine, "named")
        == Some(AudioStatus::Recording)
        && mics() == 2));

    // Deleting the webcam closes its microphone.
    batch(
        &control,
        Batch::single(Edit::SourceDelete {
            source_id: SourceId::new("named"),
        }),
    )
    .expect("source.delete");
    assert!(eventually(
        || status(&engine, "named").is_none() && mics() == 1
    ));
    assert_eq!(output_state(&control, "yt"), OutputState::Active);

    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(eventually(|| audio.open_streams() == 0));
}

/// An engine whose scan found one CLAP plugin, `clap/org.example.gain`, hosted by the
/// returned fakes.
fn clap_engine(
    audio: &FakeAudioIo,
    clock: &FakeClock,
) -> (Engine, jstream_platform::plugin_host::fake::FakePluginHosts) {
    use jstream_platform::plugin_host::fake::{FakePluginHosts, fake_param};
    use jstream_platform::{HostRequest, PlatformError, PluginHost, PluginHosts};
    use jstream_plugin_proto::control::PluginDesc;
    use std::path::{Path, PathBuf};

    struct OneDir(PathBuf, FakePluginHosts);
    impl PluginHosts for OneDir {
        fn search_paths(&self) -> Vec<PathBuf> {
            vec![self.0.clone()]
        }
        fn scan(&self, file: &Path) -> Result<Vec<PluginDesc>, PlatformError> {
            self.1.scan(file)
        }
        fn start(&self, request: &HostRequest) -> Result<Box<dyn PluginHost>, PlatformError> {
            self.1.start(request)
        }
    }

    let engine = engine(audio, clock);
    let dir = std::env::temp_dir().join(format!(
        "jstream-master-clap-{}-{}",
        std::process::id(),
        NEXT_CLAP_DIR.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).expect("dir");
    let file = dir.join("gain.clap");
    std::fs::write(&file, b"").expect("file");
    let fake = FakePluginHosts::new();
    fake.add_file(
        &file,
        vec![PluginDesc {
            id: "org.example.gain".into(),
            name: "Gain".into(),
            vendor: String::new(),
            version: String::new(),
            description: String::new(),
            params: vec![fake_param()],
        }],
    );
    let scan = engine.scan_clap_plugins(Arc::new(OneDir(dir.clone(), fake.clone())));
    std::fs::remove_dir_all(&dir).expect("cleaned up");
    assert_eq!(scan.kinds.len(), 1);
    (engine, fake)
}

/// Each [`clap_engine`]'s own scan directory, so tests running at once don't share one.
static NEXT_CLAP_DIR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// A gain CLAP filter on the master chain.
fn master_clap() -> Edit {
    Edit::FilterAdd {
        owner: jstream_protocol::FilterOwner::Master,
        chain: jstream_protocol::FilterChain::Audio,
        filter_id: jstream_protocol::FilterId::new("plugin"),
        kind: "clap/org.example.gain".into(),
        settings: Settings::default(),
        enabled: None,
        index: None,
    }
}

/// A CLAP filter on the master chain (ADR-0035, ADR-0080) gets its own plugin host,
/// started by the program stage's audio thread, and runs on the host's block once it is
/// ready; removing the filter stops the host.
#[test]
fn a_master_clap_filter_runs_on_a_host() {
    use jstream_protocol::{FilterId, FilterOwner};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let (engine, fake) = clap_engine(&audio, &clock);
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");

    batch(&control, Batch::single(master_clap())).expect("a master CLAP filter");
    assert!(
        eventually(|| engine.routed_clap_hosted().0 == 1),
        "the master chain runs it on its host's block: {:?}",
        engine.routed_clap_hosted()
    );
    let hosts = fake.hosts();
    assert_eq!(hosts.len(), 1, "one host");
    assert_eq!(hosts[0].request.config.sample_rate, 48_000);

    batch(
        &control,
        Batch::single(Edit::FilterRemove {
            owner: FilterOwner::Master,
            filter_id: FilterId::new("plugin"),
        }),
    )
    .expect("removed");
    assert!(eventually(|| hosts[0].has_exited()), "its host stopped");
    assert_eq!(engine.routed_clap_hosted().0, 0);
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// An output on a bus other than the master (`output.set_audio_buses`) taps that bus,
/// and the bus runs a master CLAP filter on a host of its own (ADR-0086): two hosts, one
/// per bus that feeds an output. Stopping that output stops the bus's host only, while
/// the stream on the master runs on; disabling the filter stops the other.
#[test]
fn a_master_clap_filter_runs_one_host_per_bus_that_feeds_an_output() {
    use jstream_protocol::{BusId, OutputKind, RecordContainer};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let (engine, fake) = clap_engine(&audio, &clock);
    let control = connected(&engine);
    let dir = std::env::temp_dir().join(format!("jstream-bus-clap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("vod.mp4");
    batch(
        &control,
        Batch {
            edits: vec![
                Edit::BusCreate {
                    bus_id: BusId::new("vod"),
                    name: "VOD".into(),
                },
                Edit::OutputCreate {
                    output_id: OutputId::new("rec"),
                    kind: OutputKind::Record {
                        path: path.to_str().expect("a UTF-8 temp path").into(),
                        container: RecordContainer::Mp4,
                        folder: false,
                    },
                },
                Edit::OutputSetAudioBuses {
                    output_id: OutputId::new("rec"),
                    audio_buses: vec![BusId::new("vod")],
                },
                master_clap(),
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("a bus, a recording on it, a master CLAP filter");
    block_on(control.call(output_call("yt", true))).expect("yt start");
    block_on(control.call(output_call("rec", true))).expect("rec start");
    let vod = BusId::new("vod");
    assert!(
        eventually(|| {
            let (buses, taps) = engine.routed_bus_hosted();
            engine.routed_clap_hosted().0 == 1
                && buses.get(&vod) == Some(&1)
                && taps.get(&OutputId::new("rec")) == Some(&vod)
        }),
        "the recording taps `vod`, whose copy runs on its own host: {:?} {:?}",
        engine.routed_clap_hosted(),
        engine.routed_bus_hosted()
    );
    let hosts = fake.hosts();
    assert_eq!(hosts.len(), 2, "one host per bus that feeds an output");

    block_on(control.call(output_call("rec", false))).expect("rec stop");
    assert!(
        eventually(|| hosts.iter().filter(|h| h.has_exited()).count() == 1),
        "the bus's host stopped"
    );
    assert!(eventually(|| engine.routed_bus_hosted().0.is_empty()));
    assert_eq!(engine.routed_clap_hosted().0, 1, "the master bus's runs on");
    assert_eq!(output_state(&control, "yt"), OutputState::Active);

    batch(
        &control,
        Batch::single(Edit::FilterSetEnabled {
            owner: jstream_protocol::FilterOwner::Master,
            filter_id: jstream_protocol::FilterId::new("plugin"),
            enabled: false,
        }),
    )
    .expect("disabled");
    assert!(eventually(|| hosts.iter().all(|h| h.has_exited())));
    block_on(control.call(output_call("yt", false))).expect("yt stop");
    std::fs::remove_dir_all(&dir).expect("cleaned up");
}

/// #989: a compressor keyed on another source (ADR-0028) is resolved where the program
/// stage reconciles its inputs. A key source whose ID sorts after the keyed source's
/// resolves in the same pass, since the chains run once every input is open; and when
/// the key source reopens on a new mixer input, the compressor is rebuilt on that input.
#[test]
fn a_keyed_compressor_follows_its_key_sources_input() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let music = SourceId::new("a_music");
    let voice = SourceId::new("z_voice");
    batch(
        &control,
        edits(vec![
            audio_source("a_music", "desktop_audio", None),
            audio_source("z_voice", "audio_input", None),
            Edit::FilterAdd {
                owner: jstream_protocol::FilterOwner::Source {
                    source_id: music.clone(),
                },
                chain: jstream_protocol::FilterChain::Audio,
                filter_id: jstream_protocol::FilterId::new("duck"),
                kind: "compressor".into(),
                settings: Settings(
                    [(
                        "key".to_owned(),
                        json!({"type": "source", "source_id": "z_voice"}),
                    )]
                    .into_iter()
                    .collect(),
                ),
                enabled: None,
                index: None,
            },
        ]),
    )
    .expect("the sources and the compressor");
    block_on(control.call(output_call("yt", true))).expect("output.start");
    assert!(eventually(|| {
        engine.first_audio_keyed(&music).is_some() && engine.audio_keyed(&voice).is_some()
    }));

    // The first pass that recorded the music already keyed it on the voice's input.
    let first = engine
        .first_audio_keyed(&music)
        .expect("the music's first pass");
    let first_voice = engine
        .first_audio_keyed(&voice)
        .expect("the voice's first pass");
    assert_eq!(first.filters.len(), 1, "{first:?}");
    let (key, built) = first.filters[0];
    assert_eq!(key, Some(first_voice.input), "keyed in the same pass");
    assert!(built.is_some(), "the mixer took the compressor");
    assert_ne!(first_voice.input, first.input);

    // The voice reopens on another device: a new mixer input, and the compressor is
    // rebuilt keyed on it while the music's own input stays.
    batch(
        &control,
        Batch::single(Edit::SourceSetSettings {
            source_id: voice.clone(),
            patch: Settings(
                [("device".to_owned(), json!(jstream_platform::fake::FAKE_MIC))]
                    .into_iter()
                    .collect(),
            ),
        }),
    )
    .expect("the voice's device");
    assert!(
        eventually(|| engine
            .audio_keyed(&voice)
            .is_some_and(|now| now.input != first_voice.input)),
        "the voice reopens on a new input"
    );
    let reopened = engine.audio_keyed(&voice).expect("the voice records").input;
    assert!(
        eventually(|| engine
            .audio_keyed(&music)
            .is_some_and(|now| now.filters[0].0 == Some(reopened))),
        "{:?}",
        engine.audio_keyed(&music)
    );
    let now = engine.audio_keyed(&music).expect("the music records");
    assert_eq!(now.input, first.input, "the music's input stays open");
    assert!(
        now.filters[0].1.is_some(),
        "the mixer took the rebuilt compressor"
    );
    assert_ne!(now.filters[0].1, built, "rebuilt on the new key");

    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// A JTunnel sender on loopback, for `network_audio` (ADR-0122): waits for the
/// receiver's subscribe, then sends one 2 ms frame of 24-bit PCM.
fn jtunnel_sender() -> std::net::UdpSocket {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").expect("a socket");
    socket
        .set_read_timeout(Some(Duration::from_secs(5)))
        .expect("a timeout");
    socket
}

fn send_pcm(sender: &std::net::UdpSocket) {
    use jstream_jtunnel::wire::{self, AudioHeader, Codec, FrameOut};
    let mut buf = [0; 64];
    let (_, receiver) = sender.recv_from(&mut buf).expect("a subscribe");
    let header = AudioHeader {
        stream_id: 1,
        seq: 0,
        sample_rate: 48_000,
        codec: Codec::Pcm24,
        frame_samples: 96,
    };
    let audio = [0_u8; 96 * 2 * 3];
    let frames = [FrameOut {
        events: &[],
        audio: &audio,
    }];
    let mut out = [0; wire::MAX_PACKET_BYTES];
    let n = wire::write_audio(&mut out, &header, &frames).expect("a packet");
    sender.send_to(&out[..n], receiver).expect("sent");
}

#[test]
fn a_network_audio_source_records_an_accepted_jtunnel_sender_once_it_is_heard() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let sender = jtunnel_sender();
    let mut setup = crate::JtunnelSetup::new(vec![
        crate::AcceptedSender::new("Studio", sender.local_addr().expect("an address"))
            .expect("accepted"),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    // No discovery: nothing joins mDNS's group or asks the network.
    setup.discover = None;
    let engine = engine(&audio, &clock);
    engine.start_jtunnel(&setup).expect("a receiver");
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    batch(
        &control,
        edits(vec![
            audio_source("daw", "network_audio", Some(("sender", "Studio"))),
            audio_source("other", "network_audio", Some(("sender", "Elsewhere"))),
        ]),
    )
    .expect("network sources");
    // Not heard from yet, and not accepted: both unavailable, the output running.
    assert!(eventually(|| matches!(
        status(&engine, "other"),
        Some(AudioStatus::Unavailable(reason)) if reason.contains("not accepted")
    )));
    assert!(matches!(
        status(&engine, "daw"),
        Some(AudioStatus::Unavailable(reason)) if reason.contains("nothing has arrived")
    ));
    // Its first frame arrives: the next tick opens its input. A network source
    // replaces the default devices, as any audio source does.
    send_pcm(&sender);
    assert!(eventually(
        || status(&engine, "daw") == Some(AudioStatus::Recording)
    ));
    assert!(audio.input_targets().is_empty(), "{:?}", inputs(&audio));
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// ADR-0147: an accepted sender's MIDI clock becomes the `tempo.*` shared values, which
/// every client reads with `values.list`, credited to the client `engine`.
#[test]
fn a_jtunnel_senders_clock_publishes_the_tempo_values() {
    use jstream_jtunnel::wire::{self, AudioHeader, Codec, FrameOut};
    use jstream_protocol::{Query, QueryResult};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let sender = jtunnel_sender();
    let mut setup = crate::JtunnelSetup::new(vec![
        crate::AcceptedSender::new("Keys", sender.local_addr().expect("an address"))
            .expect("accepted"),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    // No discovery: nothing joins mDNS's group or asks the network.
    setup.discover = None;
    let engine = engine(&audio, &clock);
    engine.start_jtunnel(&setup).expect("a receiver");
    let control = connected(&engine);
    let mut buf = [0; 64];
    let (_, receiver) = sender.recv_from(&mut buf).expect("a subscribe");
    // A MIDI-only stream: start, then a clock every 240-sample frame (500 BPM at 48 kHz).
    let start: &[u8] = &[0xFA];
    let tick: &[u8] = &[0xF8];
    for seq in 0..60_u16 {
        let header = AudioHeader {
            stream_id: 2,
            seq: u32::from(seq),
            sample_rate: 48_000,
            codec: Codec::None,
            frame_samples: 240,
        };
        let first = [(0_u16, start), (1, tick)];
        let later = [(0_u16, tick)];
        let frames = [FrameOut {
            events: if seq == 0 { &first } else { &later },
            audio: &[],
        }];
        let mut out = [0; wire::MAX_PACKET_BYTES];
        let n = wire::write_audio(&mut out, &header, &frames).expect("a packet");
        sender.send_to(&out[..n], receiver).expect("sent");
        thread::sleep(Duration::from_millis(2));
        // The media clock moves on a frame, so the frames fall due past their latency.
        clock.advance(5_000);
    }
    let tempo = || match super::query(
        &control,
        Query::ValuesList {
            prefix: Some("tempo".into()),
        },
    ) {
        Ok(QueryResult::ValuesList { values }) => values
            .into_iter()
            .map(|v| (v.name, v.value))
            .collect::<std::collections::BTreeMap<_, _>>(),
        other => panic!("not a values list: {other:?}"),
    };
    assert!(
        eventually(|| {
            clock.advance(5_000);
            tempo().get("tempo.playing") == Some(&json!(true))
        }),
        "{:?} {:?}",
        tempo(),
        engine.jtunnel_stats(),
    );
    let values = tempo();
    assert!(values.contains_key("tempo.beat"), "{values:?}");
    assert!(values.contains_key("tempo.bar"), "{values:?}");
}

#[test]
fn without_jtunnel_a_network_audio_source_is_unavailable() {
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    batch(
        &control,
        Batch::single(audio_source(
            "daw",
            "network_audio",
            Some(("sender", "Studio")),
        )),
    )
    .expect("a network source");
    assert!(eventually(|| matches!(
        status(&engine, "daw"),
        Some(AudioStatus::Unavailable(reason)) if reason.contains("off on this machine")
    )));
    assert!(engine.jtunnel_stats().is_none());
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// ADR-0123 §3: `jtunnel.senders` answers `on: false` while the receiver is off, then
/// lists the senders that answer its mDNS query, and `jtunnel.senders_changed` says
/// when the list changes.
#[test]
fn jtunnel_senders_lists_the_senders_that_answer_and_says_when_they_change() {
    use jstream_protocol::{Event, JtunnelSenderInfo, Query, QueryResult};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let mut events = control.events();
    let senders = || match super::query(&control, Query::JtunnelSenders) {
        Ok(QueryResult::JtunnelSenders { on, senders }) => Some((on, senders)),
        _ => None,
    };
    assert_eq!(senders(), Some((false, Vec::new())), "off by default");
    let sender = jtunnel_sender();
    let responder = jtunnel_sender();
    let mut setup = crate::JtunnelSetup::new(vec![
        crate::AcceptedSender::new("Studio", sender.local_addr().expect("an address"))
            .expect("accepted"),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    setup.discover = Some(responder.local_addr().expect("an address"));
    let local = engine.start_jtunnel(&setup).expect("a receiver");
    let mut query = [0; 64];
    let (_, from) = responder.recv_from(&mut query).expect("a query");
    assert_eq!(from, local);
    // An SRV answer for "Laptop" on port 9000, from the responder's address.
    let mut answer = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0, 6];
    answer.extend_from_slice(b"Laptop");
    for label in jstream_jtunnel::dnssd::SERVICE.split('.') {
        answer.push(u8::try_from(label.len()).expect("a label"));
        answer.extend_from_slice(label.as_bytes());
    }
    answer.extend_from_slice(&[0, 0, 33, 0x80, 1, 0, 0, 0, 30, 0, 7, 0, 0, 0, 0]);
    answer.extend_from_slice(&9000_u16.to_be_bytes());
    answer.push(0);
    responder.send_to(&answer, local).expect("sent");
    assert!(eventually(|| senders().is_some_and(|(_, s)| !s.is_empty())));
    assert_eq!(
        senders(),
        Some((
            true,
            vec![JtunnelSenderInfo {
                remote_name: "Laptop".into(),
                address: "127.0.0.1:9000".into(),
                accepted: false,
            }]
        ))
    );
    assert!(eventually(|| super::drain(&mut events)
        .iter()
        .any(|e| matches!(e, Event::JtunnelSendersChanged {}))));
}

/// A host applies a changed JTunnel setting live: starting again with another sender
/// accepted replaces the receiver, which subscribes to the new sender at once;
/// `stop_jtunnel` turns receiving off; and it starts again after that, all without a
/// new engine.
#[test]
fn a_jtunnel_setting_applies_live_with_no_restart() {
    use jstream_protocol::{Query, QueryResult};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let on = || match super::query(&control, Query::JtunnelSenders) {
        Ok(QueryResult::JtunnelSenders { on, .. }) => Some(on),
        _ => None,
    };
    let setup = |senders: &[(&str, &std::net::UdpSocket)]| {
        let mut setup = crate::JtunnelSetup::new(
            senders
                .iter()
                .map(|(name, socket)| {
                    crate::AcceptedSender::new(name, socket.local_addr().expect("an address"))
                        .expect("accepted")
                })
                .collect(),
        )
        .expect("a setup");
        setup.bind = "127.0.0.1:0".parse().expect("an address");
        setup.discover = None;
        setup
    };
    let first = jtunnel_sender();
    let second = jtunnel_sender();
    let mut buf = [0; 64];
    assert_eq!(on(), Some(false), "off by default");
    let before = engine
        .start_jtunnel(&setup(&[("Bitwig", &first)]))
        .expect("a receiver");
    let (_, from) = first.recv_from(&mut buf).expect("a subscribe");
    assert_eq!(from, before);
    assert_eq!(on(), Some(true));
    // A sender accepted while receiving: the new receiver subscribes to it now.
    let after = engine
        .start_jtunnel(&setup(&[("Bitwig", &first), ("Keys", &second)]))
        .expect("a second receiver");
    let (_, from) = second
        .recv_from(&mut buf)
        .expect("a subscribe to the new sender");
    assert_eq!(from, after);
    assert_eq!(on(), Some(true));
    // Turned off: `jtunnel.senders` says so, and nothing is received.
    engine.stop_jtunnel();
    assert_eq!(on(), Some(false));
    assert!(engine.jtunnel_stats().is_none());
    engine.stop_jtunnel();
    assert_eq!(on(), Some(false), "stopping twice is fine");
    // And on again.
    let again = engine
        .start_jtunnel(&setup(&[("Keys", &second)]))
        .expect("a third receiver");
    loop {
        let (_, from) = second
            .recv_from(&mut buf)
            .expect("a subscribe once on again");
        if from == again {
            break;
        }
    }
    assert_eq!(on(), Some(true));
}

/// ADR-0171 decisions 1 and 2: an accepted sender's state ("Use this sender's state" is
/// on by default) is what `data.list` and `data.get` read.
#[test]
fn a_jtunnel_senders_state_is_read_with_data_list_and_data_get() {
    use jstream_jtunnel::wire::{self, StatePiece};
    use jstream_protocol::{DataInputInfo, Query, QueryResult};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let sender = jtunnel_sender();
    let mut setup = crate::JtunnelSetup::new(vec![
        crate::AcceptedSender::new("Bitwig", sender.local_addr().expect("an address"))
            .expect("accepted"),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    setup.discover = None;
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    assert_eq!(
        super::query(&control, Query::DataList).ok(),
        Some(QueryResult::DataList { inputs: Vec::new() })
    );
    engine.start_jtunnel(&setup).expect("a receiver");
    let mut buf = [0; 64];
    let (_, receiver) = sender.recv_from(&mut buf).expect("a subscribe");
    let piece = StatePiece {
        stream_id: 1,
        message_id: 1,
        piece: 0,
        pieces: 1,
        key: "track/0",
        data: br#"{"name":"Drums","volume":0.8}"#,
    };
    let mut out = [0; wire::MAX_PACKET_BYTES];
    let n = wire::write_state(&mut out, &piece).expect("a packet");
    sender.send_to(&out[..n], receiver).expect("sent");
    assert!(eventually(|| {
        super::query(&control, Query::DataList).ok()
            == Some(QueryResult::DataList {
                inputs: vec![DataInputInfo {
                    input: "Bitwig".into(),
                    remote_keys: vec!["track/0".into()],
                }],
            })
    }));
    let get = |input: &str, key: &str| {
        super::query(
            &control,
            Query::DataGet {
                input: input.into(),
                key: key.into(),
            },
        )
        .ok()
    };
    assert_eq!(
        get("Bitwig", "track/0"),
        Some(QueryResult::DataGet {
            remote_value: Some(serde_json::json!({"name": "Drums", "volume": 0.8}))
        })
    );
    assert_eq!(
        get("Bitwig", "clock"),
        Some(QueryResult::DataGet { remote_value: None })
    );
    assert_eq!(engine.jtunnel_stats().map(|s| s.state), Some(1));
}

/// ADR-0304 decision 1: a sender's `clock` state key is the engine's tempo, so the
/// `tempo.*` values follow a DAW that sends no MIDI clock, and a bar counts its time
/// signature's quarter notes.
#[test]
fn a_jtunnel_senders_daw_clock_is_the_tempo() {
    use jstream_jtunnel::wire::{self, StatePiece};
    use jstream_protocol::{Query, QueryResult};
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let sender = jtunnel_sender();
    let mut setup = crate::JtunnelSetup::new(vec![
        crate::AcceptedSender::new("Bitwig", sender.local_addr().expect("an address"))
            .expect("accepted"),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    setup.discover = None;
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    engine.start_jtunnel(&setup).expect("a receiver");
    let mut buf = [0; 64];
    let (_, receiver) = sender.recv_from(&mut buf).expect("a subscribe");
    let data = br#"{"available":true,"playing":true,"recording":false,"looping":false,"tempo":96.0,"beats":37.5,"seconds":23.4,"bar":13,"beat":1,"beatPhase":0.5,"timeSignature":[3,4],"loop":[0,0]}"#;
    let piece = StatePiece {
        stream_id: 1,
        message_id: 1,
        piece: 0,
        pieces: 1,
        key: "clock",
        data,
    };
    let mut out = [0; wire::MAX_PACKET_BYTES];
    let n = wire::write_state(&mut out, &piece).expect("a packet");
    sender.send_to(&out[..n], receiver).expect("sent");
    let tempo = || match super::query(
        &control,
        Query::ValuesList {
            prefix: Some("tempo".into()),
        },
    ) {
        Ok(QueryResult::ValuesList { values }) => values
            .into_iter()
            .map(|v| (v.name, v.value))
            .collect::<std::collections::BTreeMap<_, _>>(),
        other => panic!("not a values list: {other:?}"),
    };
    assert!(
        eventually(|| tempo().get("tempo.bpm") == Some(&json!(96.0))),
        "{:?}",
        tempo()
    );
    let values = tempo();
    assert_eq!(values.get("tempo.playing"), Some(&json!(true)));
    // 37.5 beats less the playout's lead: beat 37, in bar 12 of three beats each.
    assert_eq!(values.get("tempo.beat"), Some(&json!(37)), "{values:?}");
    assert_eq!(values.get("tempo.bar"), Some(&json!(12)), "{values:?}");
}

/// The next names packet (ADR-0181) `sender` receives, as each slot's name; subscribes
/// between are skipped.
fn next_names(sender: &std::net::UdpSocket) -> Vec<String> {
    let mut buf = [0; jstream_jtunnel::wire::MAX_PACKET_BYTES];
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        let (n, _) = sender.recv_from(&mut buf).expect("a packet");
        let packet = &buf[..n];
        if packet.len() < 7 || packet[5] != 5 {
            continue;
        }
        let mut names = vec![String::new(); jstream_jtunnel::wire::MOD_SLOTS];
        let mut at = 7;
        for _ in 0..packet[6] {
            let (slot, len) = (usize::from(packet[at]), usize::from(packet[at + 1]));
            names[slot] = String::from_utf8(packet[at + 2..at + 2 + len].to_vec()).expect("UTF-8");
            at += 2 + len;
        }
        assert_eq!(at, n, "nothing after the last name");
        return names;
    }
    panic!("no names packet");
}

/// ADR-0181: what reads a sender's `params` key names its modulation params after what
/// it drives: an item's source and property, a scene's camera property, a value
/// binding's target. A reader naming the sender wins a slot over one for any sender; a
/// disabled one names nothing; the names go beside each keepalive, and an empty list
/// follows once none is left. A sender whose state is off is sent no names.
#[test]
fn what_reads_a_senders_params_names_them_on_the_sender() {
    use jstream_protocol::{
        BusId, CameraMotionModifier, CameraProperty, Finite32, MotionClock, MotionCurve,
        MotionKind, MotionModifier, MotionProperty, SceneId, ValueBinding, ValueTarget,
    };
    let clock = FakeClock::new(Timebase::MICROS);
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    let engine = engine(&audio, &clock);
    let control = connected(&engine);
    let bitwig = jtunnel_sender();
    let quiet = jtunnel_sender();
    let mut setup = crate::JtunnelSetup::new(vec![
        crate::AcceptedSender::new("Bitwig", bitwig.local_addr().expect("an address"))
            .expect("accepted"),
        crate::AcceptedSender::new("Quiet", quiet.local_addr().expect("an address"))
            .expect("accepted")
            .with_state(false),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    setup.discover = None;
    engine.start_jtunnel(&setup).expect("a receiver");

    let f = |v: f32| Finite32::new(v).expect("finite");
    let data = |input: Option<&str>, slot: usize| MotionKind::Data {
        input: input.map(str::to_owned),
        key: "params".into(),
        field: format!("values.{slot}"),
        range: [f(0.0), f(1.0)],
        states: std::collections::BTreeMap::new(),
        smoothing_ms: 50,
        curve: MotionCurve::Linear,
        from: f(0.0),
        to: f(1.0),
        color_from: None,
        palette: std::collections::BTreeMap::new(),
    };
    let modifier = |id: &str, kind: MotionKind, enabled: bool| MotionModifier {
        mode: jstream_protocol::MappingMode::Add,
        modifier_id: id.into(),
        property: MotionProperty::X,
        effect: None,
        source: None,
        kind,
        clock: MotionClock::Engine,
        enabled,
        amount: None,
    };
    let webcam = Edit::SourceCreate {
        source_id: SourceId::new("webcam"),
        name: "Webcam".into(),
        kind: SourceKind::Builtin {
            kind: "webcam".into(),
        },
        settings: Settings::new(),
        duplicated_from: None,
    };
    // Channels (ADR-0183) that read a Mod are named after themselves: by name, or by
    // their ID as words when they have none.
    let mut power = jstream_protocol::ChannelInfo::new("power");
    power.name = "Stage Power".into();
    power.inputs = vec![data(Some("Bitwig"), 7)];
    let mut house = jstream_protocol::ChannelInfo::new("house_lights");
    house.inputs = vec![data(None, 9)];
    batch(
        &control,
        edits(vec![
            create("a"),
            webcam,
            add("a", "w1", "webcam"),
            Edit::ItemSetMotion {
                item_id: ItemId::new("w1"),
                scene_id: None,
                motion: vec![
                    modifier("x", data(Some("Bitwig"), 4), true),
                    modifier("off", data(None, 31), false),
                    // Another sender's key: not this sender's slot 5.
                    modifier("other", data(Some("Laptop"), 5), true),
                ],
            },
            Edit::SceneSetCameraMotion {
                scene_id: SceneId::new("a"),
                motion: vec![CameraMotionModifier {
                    mode: jstream_protocol::MappingMode::Add,
                    modifier_id: "pan".into(),
                    property: CameraProperty::Pan,
                    kind: data(None, 0),
                    clock: MotionClock::Engine,
                    enabled: true,
                    amount: None,
                }],
            },
            Edit::BindingSetValue {
                binding: ValueBinding {
                    enabled: true,
                    mode: jstream_protocol::MappingMode::Replace,
                    binding_id: "master".into(),
                    input: data(None, 4),
                    target: ValueTarget::BusGain {
                        bus_id: BusId::master(),
                    },
                    amount: None,
                },
            },
            Edit::BindingSetValue {
                binding: ValueBinding {
                    enabled: true,
                    mode: jstream_protocol::MappingMode::Replace,
                    binding_id: "master-2".into(),
                    input: data(None, 1),
                    target: ValueTarget::BusGain {
                        bus_id: BusId::master(),
                    },
                    amount: None,
                },
            },
            Edit::ChannelSet { channel: power },
            Edit::ChannelSet { channel: house },
        ]),
    )
    .expect("binds");
    let names = next_names(&bitwig);
    let master = names[1].clone();
    assert!(master.ends_with(" Volume"), "the bus's fader: {master:?}");
    let mut want = vec![String::new(); jstream_jtunnel::wire::MOD_SLOTS];
    want[0] = "A Pan".into();
    want[1] = master;
    want[4] = "Webcam X".into();
    want[7] = "Stage Power".into();
    want[9] = "House Lights".into();
    assert_eq!(names, want);
    // Sent again beside the next keepalive, so a lost one is put right.
    assert_eq!(next_names(&bitwig), want);

    batch(
        &control,
        edits(vec![
            Edit::ItemSetMotion {
                item_id: ItemId::new("w1"),
                scene_id: None,
                motion: Vec::new(),
            },
            Edit::SceneSetCameraMotion {
                scene_id: SceneId::new("a"),
                motion: Vec::new(),
            },
            Edit::BindingClearValue {
                binding_id: "master".into(),
            },
            Edit::BindingClearValue {
                binding_id: "master-2".into(),
            },
            Edit::ChannelDelete {
                channel_id: "power".into(),
            },
            Edit::ChannelDelete {
                channel_id: "house_lights".into(),
            },
        ]),
    )
    .expect("unbinds");
    // Once the names already queued are out, an empty list clears every slot.
    let mut cleared = false;
    for _ in 0..4 {
        if next_names(&bitwig).iter().all(String::is_empty) {
            cleared = true;
            break;
        }
    }
    assert!(cleared, "the names go");

    // The sender whose state is off heard keepalives only.
    quiet
        .set_read_timeout(Some(Duration::from_millis(50)))
        .expect("a timeout");
    let mut buf = [0; jstream_jtunnel::wire::MAX_PACKET_BYTES];
    while let Ok((n, _)) = quiet.recv_from(&mut buf) {
        assert_ne!(buf.get(5).copied().filter(|_| n > 5), Some(5), "no names");
    }
}
