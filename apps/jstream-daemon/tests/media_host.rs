//! The daemon's executable as a media-file host: started with `--jstream-media-host`,
//! as the engine starts it for every file it opens, it decodes a clip to the same frames
//! and samples Linux's decoders give in process, and a file that won't open, or whose
//! decoder this machine lacks, fails with the same error.

#![cfg(all(target_os = "linux", target_pointer_width = "64"))]

use jstream_media::PixelFormat;
use jstream_platform::media_host::IsolatedMediaDecoders;
use jstream_platform::{
    HardwarePreference, MediaDecoder, MediaDecoderConfig, MediaDecoders, PlatformError,
};
use jstream_platform_linux::LinuxMediaDecoders;
use std::path::{Path, PathBuf};

const CONFIG: MediaDecoderConfig = MediaDecoderConfig {
    video_format: PixelFormat::Rgba8,
    hardware: HardwarePreference::Prefer,
    audio: true,
};

fn hosts() -> IsolatedMediaDecoders {
    IsolatedMediaDecoders::new(env!("CARGO_BIN_EXE_jstream-daemon"))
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

/// `name` opens and decodes in a host exactly as in process, or, on a machine without
/// its decoder, fails with the same error.
fn same_as_in_process(name: &str) {
    let path = clip(name);
    let mut here = match LinuxMediaDecoders.open(&path, &CONFIG) {
        Ok(decoder) => decoder,
        Err(error) => {
            let there = hosts().open(&path, &CONFIG).err();
            assert_eq!(there, Some(error), "{name}");
            return;
        }
    };
    let mut there = hosts().open(&path, &CONFIG).expect("opens in a host");
    assert_eq!(there.info(), here.info(), "{name}");
    let (video, audio) = drain(there.as_mut());
    let (want_video, want_audio) = drain(here.as_mut());
    assert_eq!(video.len(), want_video.len(), "{name}");
    assert!(video == want_video, "{name}: the host's frames differ");
    assert_eq!(audio, want_audio, "{name}");
}

#[test]
fn a_host_decodes_what_the_engine_would() {
    same_as_in_process("av1-aom.webm");
    same_as_in_process("h264-high.mp4");
    same_as_in_process("tone.flac");
}

#[test]
fn a_host_seeks() {
    let path = clip("tone.flac");
    let mut decoder = hosts().open(&path, &CONFIG).expect("opens in a host");
    let first = decoder.next_audio().expect("decodes").expect("a block");
    let _ = decoder.next_audio().expect("decodes");
    decoder.seek(first.pts()).expect("seeks");
    let again = decoder.next_audio().expect("decodes").expect("a block");
    assert_eq!(again.pts(), first.pts());
}

#[test]
fn a_missing_file_fails_as_in_process() {
    let result = hosts().open(Path::new("/nonexistent/clip.mp4"), &CONFIG);
    assert!(
        matches!(result, Err(PlatformError::NotFound { .. })),
        "{:?}",
        result.err()
    );
}
