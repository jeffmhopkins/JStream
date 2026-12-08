//! macOS platform backends: the implementations of the `jstream-platform` traits on macOS,
//! built in parts. It has the `mach_absolute_time`
//! media clock (`MachClock`), the running release and its support tier (`MacosVersion`,
//! `support_tier`), four-character codes and `OSStatus` errors, the VideoToolbox and
//! AudioToolbox settings for an encoder configuration, the VideoToolbox H.264 and HEVC
//! encoder on CPU frames (`VideoToolboxCodecs`, with Annex B output from
//! `annexb_access_unit`), the AudioToolbox AAC-LC encoder, whose raw access units are
//! framed and timed by `AacFramer`, and display and window capture through
//! ScreenCaptureKit (`ScreenCaptureKitCapture`) on CPU frames, behind the Screen Recording
//! permission, the Keychain store for stream keys and OAuth tokens (`MacosKeychain`), and
//! Core Audio devices, input recording (behind the Microphone permission) and output
//! playback through the HAL, the processes Core Audio knows as audio clients, and
//! desktop and application audio through process taps (`CoreAudioIo`), webcams
//! through AVFoundation, behind the Camera permission (`AvFoundationVideoDevices`), the
//! VideoToolbox H.264 and HEVC decoder on CPU frames, its packets split by
//! `split_access_unit` and its frames put in presentation order by `Reorder`, and
//! local media files through AVFoundation's asset reader (`AvMediaDecoders`), the GPU
//! interop on Metal (`MetalGpu`), whose device capture and webcams deliver IOSurface
//! frames to and whose IOSurface encode targets VideoToolbox encodes, both with no copy,
//! a stand-in with no device (`NoGpuInterop`), the process's CPU
//! time (`MacosProcessCpu`) and its threads' (`MacosThreadCpu`), and for the desktop app
//! its global hotkeys (`GlobalHotkeys`: Carbon hotkeys, and a Quartz event tap for wheel
//! chords behind the Accessibility permission) and its Browse dialogs (`pick_path`,
//! AppKit's open and save panels). Layer 2, and one of the
//! crates allowed `unsafe` (R-UNSAFE-001): every
//! system call is wrapped here behind safe APIs.
//!
//! Apple's frameworks are called through the objc2 crates and Mach time through `mach2`,
//! so the crate type-checks on any host for an Apple target. The backends
//! exist only on macOS. On other platforms the crate builds its platform-independent
//! helpers, which are tested everywhere.
//!
//! # Permissions
//!
//! Each permission (Screen Recording, Camera, Microphone, Accessibility) is asked for once,
//! and macOS prompts the first time. After that a missing grant is a `PlatformError::Os`
//! naming the System Settings pane, and nothing retries on its own. The system audio
//! recording permission is the exception: it has no API, and macOS holds a tap's start
//! until the user answers its prompt, so a tap starts on its stream's watcher thread and
//! opening it never waits on the prompt (`audio/stream.rs`).
//!
//! # Not built yet
//!
//! GPU frames from the VideoToolbox decoder and the media-file reader, once the engine
//! takes them: today decoded frames are read on the CPU on every platform. There is no
//! virtual camera on macOS (`Backends::vcam` is `None`).

mod aac;
mod annexb;
mod audio;
#[cfg(target_os = "macos")]
mod audiotoolbox;
#[cfg(target_os = "macos")]
mod avreader;
mod capture;
mod clock;
mod codec;
mod decode;
mod dialog;
mod fourcc;
mod gpu;
mod hotkeys;
mod keychain;
mod media_file;
#[cfg(target_os = "macos")]
mod pixel_buffer;
#[cfg(any(target_os = "macos", test))]
mod process;
mod sandbox;
mod unbuilt;
mod version;
mod video_device;
#[cfg(target_os = "macos")]
mod videotoolbox;
#[cfg(target_os = "macos")]
mod vtdecoder;

pub use aac::{AAC_FRAME, AacFramer, aac_lc_config, asc_from_magic_cookie, nearest_bit_rate};
pub use annexb::{annexb_access_unit, cm_time_parts, copy_rows, media_time_from_cm};
#[cfg(target_os = "macos")]
pub use audio::CoreAudioIo;
pub use audio::{check_input, feature_for_input};
#[cfg(target_os = "macos")]
pub use avreader::AvMediaDecoders;
#[cfg(target_os = "macos")]
pub use capture::ScreenCaptureKitCapture;
#[cfg(target_os = "macos")]
pub use clock::MachClock;
pub use clock::{hns_from_mach, timebase};
#[cfg(target_os = "macos")]
pub use codec::VideoToolboxCodecs;
pub use codec::{
    AUDIO_AAC, AacSettings, CM_H264, CM_HEVC, VtBitRate, VtDecoderSettings, VtEncoderSettings,
    aac_settings, vt_decoder_hardware, vt_decoder_list, vt_decoder_name, vt_decoder_settings,
    vt_encoder_settings, vt_no_decoder,
};
pub use decode::{Reorder, SplitAccessUnit, annexb_units, sets_complete, split_access_unit};
#[cfg(target_os = "macos")]
pub use dialog::pick_path;
pub use dialog::{Pick, PickKind, panel_extensions, panel_folder, panel_name};
pub use fourcc::{
    CV_420V, CV_BGRA, CV_RGBA, CV_X420, CV_Y420, cv_pixel_format, fourcc, fourcc_str, os_status,
    pixel_format_from_cv,
};
#[cfg(target_os = "macos")]
pub use gpu::MetalGpu;
#[cfg(target_os = "macos")]
pub use hotkeys::GlobalHotkeys;
pub use hotkeys::Held as HotkeyHeld;
pub use hotkeys::{
    HotkeyChord, NEEDS_ACCESSIBILITY, WHEEL_DELTA, WheelChord, WheelChords, key_code, parse_chord,
    parse_wheel_chord, scroll_delta, wheel_needs_accessibility,
};
pub use keychain::KeychainItem;
#[cfg(target_os = "macos")]
pub use keychain::MacosKeychain;
pub use media_file::{
    AvReaderSettings, audio_layout, av_error_is_unsupported, av_reader_settings, bgra_to_rgba,
};
#[cfg(target_os = "macos")]
pub use process::{MacosProcessCpu, MacosThreadCpu};
#[cfg(target_os = "macos")]
pub use sandbox::{confine_media_host, take_reply_channel};
pub use unbuilt::NoGpuInterop;
pub use version::{Arch, Feature, MacosVersion, SupportTier, check_floor, support_tier};
#[cfg(target_os = "macos")]
pub use video_device::AvFoundationVideoDevices;
