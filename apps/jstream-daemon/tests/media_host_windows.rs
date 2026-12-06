//! The daemon's executable as a media-file host on Windows: started with
//! `--jstream-media-host` in its app container, as the engine starts it for every file it
//! opens, it confines itself (in a job) and still decodes a clip, through the handle the
//! engine opened, to the same frames and samples Media Foundation gives in process, with
//! hardware decoders too; a missing file fails as it does in process.

#![cfg(windows)]

use jstream_media::PixelFormat;
use jstream_platform::media_host::IsolatedMediaDecoders;
use jstream_platform::{
    HardwarePreference, MediaDecoder, MediaDecoderConfig, MediaDecoders, PlatformError,
};
use jstream_platform_windows::{AppContainerHosts, MfMediaDecoders};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Software decoding, so the frames in process and in the host are bit for bit the same.
const CONFIG: MediaDecoderConfig = MediaDecoderConfig {
    video_format: PixelFormat::Rgba8,
    hardware: HardwarePreference::Avoid,
    audio: true,
};

fn hosts() -> IsolatedMediaDecoders {
    IsolatedMediaDecoders::new(env!("CARGO_BIN_EXE_jstream-daemon")).with_launcher(Arc::new(
        AppContainerHosts::new().expect("the media-file hosts' app container"),
    ))
}

fn clip(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../crates/jstream-platform-linux/src/media/testdata")
        .join(name)
}

/// Every video frame and audio block `decoder` gives, in order.
fn drain(
    decoder: &mut dyn MediaDecoder,
) -> (
    Vec<jstream_media::VideoFrame>,
    Vec<jstream_media::AudioBuffer>,
) {
    let mut video = Vec::new();
    while let Some(frame) = decoder.next_video().expect("decodes video") {
        video.push(frame);
    }
    let mut audio = Vec::new();
    while let Some(block) = decoder.next_audio().expect("decodes audio") {
        audio.push(block);
    }
    (video, audio)
}

/// `name` opens and decodes in a confined host exactly as in process.
fn same_as_in_process(name: &str) {
    let path = clip(name);
    let mut here = MfMediaDecoders::new()
        .open(&path, &CONFIG)
        .unwrap_or_else(|error| panic!("{name} opens in process: {error}"));
    let mut there = hosts()
        .open(&path, &CONFIG)
        .unwrap_or_else(|error| panic!("{name} opens in a host: {error}"));
    assert_eq!(there.info(), here.info(), "{name}");
    let (video, audio) = drain(there.as_mut());
    let (want_video, want_audio) = drain(here.as_mut());
    assert_eq!(video.len(), want_video.len(), "{name}");
    assert!(video == want_video, "{name}: the host's frames differ");
    assert_eq!(audio, want_audio, "{name}");
}

#[test]
fn a_confined_host_decodes_what_the_engine_would() {
    same_as_in_process("h264-high.mp4");
    same_as_in_process("tone-aac.m4a");
}

#[test]
fn a_confined_host_decodes_with_hardware_decoders_allowed() {
    let path = clip("h264-high.mp4");
    let config = MediaDecoderConfig {
        hardware: HardwarePreference::Prefer,
        ..CONFIG
    };
    let mut decoder = hosts().open(&path, &config).expect("opens in a host");
    assert!(decoder.next_video().expect("decodes").is_some(), "a frame");
}

#[test]
fn a_confined_host_seeks() {
    let path = clip("tone-aac.m4a");
    let mut decoder = hosts().open(&path, &CONFIG).expect("opens in a host");
    let first = decoder.next_audio().expect("decodes").expect("a block");
    let _ = decoder.next_audio().expect("decodes");
    decoder.seek(first.pts()).expect("seeks");
    let again = decoder.next_audio().expect("decodes").expect("a block");
    assert_eq!(again.pts(), first.pts());
}

#[test]
fn a_missing_file_fails_as_in_process() {
    let path = Path::new(r"C:\nonexistent\clip.mp4");
    let result = hosts().open(path, &CONFIG);
    assert!(
        matches!(result, Err(PlatformError::NotFound { .. })),
        "{:?}",
        result.err()
    );
}
