//! The media-file host's messages, and a host on a thread or in a process driven
//! through the engine's side.

use std::io::{Read, Write};
use std::path::Path;
use std::time::Duration;

use jstream_media::{
    AudioFormat, ChannelLayout, FrameSize, MediaTime, PixelFormat, SampleFormat, Timebase,
};

use super::wire::{self, Names, Reply, Request, WireError};
use super::{Host, IsolatedMediaDecoders, open_in, serve, serve_confined};
use crate::fake::{FakeAudio, FakeClip, FakeMediaDecoders};
use crate::{HardwarePreference, MediaDecoderConfig, MediaDecoders, PlatformError};

const CONFIG: MediaDecoderConfig = MediaDecoderConfig {
    video_format: PixelFormat::Rgba8,
    hardware: HardwarePreference::Prefer,
    audio: true,
};

fn clip() -> FakeClip {
    FakeClip {
        size: FrameSize::new(16, 8).expect("a size"),
        frames: 6,
        frame_period: Timebase::new(1, 30).expect("a period"),
        key_every: 2,
        audio: Some(FakeAudio {
            format: AudioFormat::new(48_000, ChannelLayout::Stereo, SampleFormat::F32Interleaved)
                .expect("a format"),
            block_frames: 480,
            blocks: 4,
        }),
    }
}

/// A host serving `backend` on a thread, as the engine's side sees it.
fn threaded(backend: FakeMediaDecoders, timeout: Duration) -> Host {
    let (host_in, to_host) = std::io::pipe().expect("a pipe");
    let (from_host, host_out) = std::io::pipe().expect("a pipe");
    std::thread::spawn(move || {
        let _ = serve(&backend, host_in, host_out);
    });
    Host::new(None, to_host, from_host, timeout, &Names::default())
}

/// A host confines itself with the file's path before it opens it; if it can't, the
/// open fails with that error and the file is never opened.
#[test]
fn a_host_confines_itself_before_it_opens_the_file() {
    let backend = FakeMediaDecoders::new();
    backend.add("/clips/a.mp4", clip());
    let host = |confine: fn(&Path) -> Result<(), PlatformError>| {
        let backend = backend.clone();
        let (host_in, to_host) = std::io::pipe().expect("a pipe");
        let (from_host, host_out) = std::io::pipe().expect("a pipe");
        std::thread::spawn(move || {
            let _ = serve_confined(&backend, &confine, host_in, host_out);
        });
        Host::new(
            None,
            to_host,
            from_host,
            Duration::from_secs(5),
            &Names::default(),
        )
    };
    let confined = |path: &Path| {
        if path == Path::new("/clips/a.mp4") {
            Ok(())
        } else {
            Err(PlatformError::InvalidState {
                what: "confining",
                state: "another path",
            })
        }
    };
    assert!(open_in(host(confined), "/clips/a.mp4", &CONFIG).is_ok());
    let refused = |_: &Path| {
        Err(PlatformError::MissingComponent {
            component: "a sandbox",
            remedy: "this kernel has none".into(),
        })
    };
    let Err(error) = open_in(host(refused), "/clips/a.mp4", &CONFIG) else {
        panic!("a host that can't confine itself opened the file");
    };
    assert!(
        matches!(
            error,
            PlatformError::MissingComponent {
                component: "a sandbox",
                ..
            }
        ),
        "{error:?}"
    );
}

/// Decodes `path` from `backend` directly and through a host on a thread: the same
/// info, frames, audio and seeks come back.
#[test]
fn a_host_on_a_thread_decodes_as_the_backend_does() {
    let backend = FakeMediaDecoders::new();
    backend.add("/clips/a.mp4", clip());
    let mut direct = backend
        .open(Path::new("/clips/a.mp4"), &CONFIG)
        .expect("opens");
    let mut isolated = open_in(
        threaded(backend.clone(), Duration::from_secs(5)),
        "/clips/a.mp4",
        &CONFIG,
    )
    .expect("opens in the host");
    assert_eq!(isolated.info(), direct.info());
    for _ in 0..3 {
        assert_eq!(
            isolated.next_video().expect("a frame"),
            direct.next_video().expect("a frame")
        );
        assert_eq!(
            isolated.next_audio().expect("audio"),
            direct.next_audio().expect("audio")
        );
    }
    let to = MediaTime::new(3, Timebase::new(1, 30).expect("a period"));
    isolated.seek(to).expect("seeks");
    direct.seek(to).expect("seeks");
    loop {
        let frame = isolated.next_video().expect("a frame");
        assert_eq!(frame, direct.next_video().expect("a frame"));
        if frame.is_none() {
            break;
        }
    }
    assert_eq!(isolated.next_video().expect("the end"), None);
}

/// The backend's errors come back as errors of the same kind, and a decoder that fails
/// partway keeps the host for the next call.
#[test]
fn the_backends_errors_come_back() {
    let backend = FakeMediaDecoders::new();
    backend.add("/clips/a.mp4", clip());
    backend.fail_after("/clips/a.mp4", 1);
    let refused = open_in(
        threaded(backend.clone(), Duration::from_secs(5)),
        "/clips/unknown.mkv",
        &CONFIG,
    )
    .err()
    .expect("refused");
    assert!(
        matches!(refused, PlatformError::Unsupported { .. }),
        "{refused:?}"
    );
    let mut decoder = open_in(
        threaded(backend, Duration::from_secs(5)),
        "/clips/a.mp4",
        &CONFIG,
    )
    .expect("opens");
    assert!(decoder.next_video().expect("the first frame").is_some());
    let damaged = decoder.next_video().expect_err("damaged");
    assert!(damaged.to_string().contains("damaged"), "{damaged}");
    assert!(decoder.next_audio().expect("audio still reads").is_some());
}

/// A host that answers with garbage is dropped: that call and every later one fail,
/// naming the host.
#[test]
fn a_host_that_sends_garbage_is_dropped() {
    let (mut host_in, to_host) = std::io::pipe().expect("a pipe");
    let (from_host, mut host_out) = std::io::pipe().expect("a pipe");
    std::thread::spawn(move || {
        let mut request = [0_u8; 64];
        let _ = host_in.read(&mut request);
        // A frame of length 3 holding an unknown tag.
        let _ = host_out.write_all(&[3, 0, 0, 0, 99, 0, 0]);
        std::thread::sleep(Duration::from_secs(1));
    });
    let host = Host::new(
        None,
        to_host,
        from_host,
        Duration::from_secs(5),
        &Names::default(),
    );
    let failed = open_in(host, "/clips/a.mp4", &CONFIG)
        .err()
        .expect("refused");
    assert!(failed.to_string().contains("media-file host"), "{failed}");
    assert!(failed.to_string().contains("reply tag"), "{failed}");
}

/// A host that doesn't answer in time fails the call rather than holding the source.
#[test]
fn a_silent_host_times_out() {
    let (_host_in, to_host) = std::io::pipe().expect("a pipe");
    let (from_host, _host_out) = std::io::pipe().expect("a pipe");
    let host = Host::new(
        None,
        to_host,
        from_host,
        Duration::from_millis(100),
        &Names::default(),
    );
    let failed = open_in(host, "/clips/a.mp4", &CONFIG)
        .err()
        .expect("timed out");
    assert!(failed.to_string().contains("didn't answer"), "{failed}");
}

/// A host process that exits fails the open, saying how it ended; one that hangs is
/// killed after the timeout.
#[cfg(unix)]
#[test]
fn a_host_process_that_dies_or_hangs_fails_the_open() {
    let dies = IsolatedMediaDecoders::with_args("/bin/sh", ["-c", "exit 3"])
        .with_timeout(Duration::from_secs(10));
    let failed = dies
        .open(Path::new("/clips/a.mp4"), &CONFIG)
        .err()
        .expect("fails");
    assert!(failed.to_string().contains("stopped"), "{failed}");

    let hangs = IsolatedMediaDecoders::with_args("/bin/sh", ["-c", "exec sleep 30"])
        .with_timeout(Duration::from_millis(200));
    let started = std::time::Instant::now();
    let failed = hangs
        .open(Path::new("/clips/a.mp4"), &CONFIG)
        .err()
        .expect("fails");
    assert!(failed.to_string().contains("didn't answer"), "{failed}");
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "the host was killed"
    );
}

/// Every message round-trips, and the reply reader refuses what breaks its bounds.
#[test]
fn messages_round_trip_and_bad_replies_are_refused() {
    for request in [
        Request::Open {
            path: "/clips/ä.mp4".into(),
            config: CONFIG,
        },
        Request::NextVideo,
        Request::NextAudio,
        Request::Seek(MediaTime::new(-5, Timebase::MICROS)),
    ] {
        let mut bytes = Vec::new();
        wire::write_request(&mut bytes, &request).expect("writes");
        assert_eq!(
            wire::read_request(&mut bytes.as_slice()).expect("reads"),
            request
        );
    }
    let names = Names::default();
    let backend = FakeMediaDecoders::new();
    backend.add("/a", clip());
    let mut decoder = backend.open(Path::new("/a"), &CONFIG).expect("opens");
    for reply in [
        Reply::Opened(*decoder.info()),
        Reply::Video(decoder.next_video().expect("a frame")),
        Reply::Video(None),
        Reply::Audio(decoder.next_audio().expect("audio")),
        Reply::Sought,
        Reply::Failed(PlatformError::Unsupported { what: "x".into() }),
        // Names the engine holds as `&'static str` survive the trip.
        Reply::Failed(PlatformError::NotFound {
            kind: "media file",
            id: "/a".into(),
        }),
        Reply::Failed(PlatformError::MissingComponent {
            component: "a VA-API AV1 decoder",
            remedy: "install a driver".into(),
        }),
        Reply::Failed(PlatformError::Os {
            call: "vaCreateContext",
            code: Some(7),
            message: "no".into(),
        }),
    ] {
        let mut bytes = Vec::new();
        wire::write_reply(&mut bytes, &reply).expect("writes");
        assert_eq!(
            wire::read_reply(&mut bytes.as_slice(), &names).expect("reads"),
            reply
        );
        // Every truncation is refused, and so is a byte more.
        for cut in 4..bytes.len() {
            let mut short = bytes[..cut].to_vec();
            short[..4].copy_from_slice(&u32::try_from(cut - 4).expect("short").to_le_bytes());
            assert!(
                wire::read_reply(&mut short.as_slice(), &names).is_err(),
                "cut at {cut}"
            );
        }
        let mut long = bytes.clone();
        long.push(0);
        let len = u32::try_from(long.len() - 4).expect("short");
        long[..4].copy_from_slice(&len.to_le_bytes());
        assert!(matches!(
            wire::read_reply(&mut long.as_slice(), &names),
            Err(WireError::Malformed("trailing bytes"))
        ));
    }
    // A length over the bound is refused before anything is read.
    let huge = u32::try_from(wire::MAX_MESSAGE + 1)
        .expect("fits")
        .to_le_bytes();
    assert!(matches!(
        wire::read_reply(&mut huge.as_slice(), &names),
        Err(WireError::Malformed("message length"))
    ));
}
