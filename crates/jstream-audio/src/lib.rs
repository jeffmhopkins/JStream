//! The JStream real-time audio mixer. Each input (a microphone, desktop loopback) is
//! downmixed to stereo and adaptively resampled from its device's rate and clock onto
//! the engine's time line on its own audio thread; the [`Mixer`] runs each input's
//! filter chain and fader, sums the inputs through a send matrix into stereo buses (the
//! master and up to 15 more, each with its chain and fader) in fixed-size blocks stamped
//! on the engine clock with their latency compensated, and meters inputs and buses. On
//! each bus that feeds an output it runs the master chain, and output taps give an output
//! its own chain after it. Layer 2: no I/O, no platform code;
//! inputs plug into the `jstream-platform` audio handler.
//!
//! **Time line.** Engine frame `n` is media time `n / rate` on the media clock, with
//! `rate` the engine rate (48 kHz by default). Each input is resampled so that the audio
//! it captured at media time `t` lands on engine frame `t · rate`, so inputs line up with
//! each other and with anything else stamped on the clock, and no device is the master.
//!
//! **Limits.** 64 inputs, [`MAX_BUSES`] buses (the master included), 16 output taps, and 8
//! filters and 100 ms of latency per chain. [`Mixer::latency_frames`] is the chains'
//! latency the mixer compensates, and each block's `pts` is its first frame minus it.
//! Errors are [`AudioError`], none of whose variants allocates.
//!
//! **Threads.** Everything that runs on a real-time thread is in `rt`: each input's audio
//! thread calls [`InputProducer::push_packet`], the mixer thread calls [`Mixer::poll`],
//! and a bus monitor's output device thread runs its [`MonitorPlayer`]. None of them
//! allocates, locks, blocks or logs after setup (R-RT-001); what they share is rings and
//! atomics, and what they release is freed on a collector thread (R-RT-003). Nothing here
//! catches a panic: the thread boundaries that call in do (R-RT-006). The platform's audio
//! thread stops its stream and reports the panic; `jstream-core`'s mixer thread treats a
//! panic in [`Mixer::poll`] as fatal and takes the pipeline down.
//!
//! ```
//! use jstream_audio::{Mixer, MixerConfig};
//! use jstream_media::{AudioFormat, ChannelLayout, MediaTime, SampleFormat, Timebase};
//!
//! let mut mixer = Mixer::new(MixerConfig::default())?;
//! let mic = AudioFormat::new(44_100, ChannelLayout::Mono, SampleFormat::F32Interleaved)
//!     .expect("valid format");
//! // `producer` goes to `AudioIo::open_input` as the stream's handler.
//! let (producer, mic_control) = mixer.add_input(mic)?;
//! mic_control.set_gain_db(-6.0);
//! # drop(producer);
//! let mut block = vec![0.0; 2 * mixer.config().block_frames];
//! let now = MediaTime::new(1_000_000, Timebase::MICROS);
//! while let Some(b) = mixer.poll(now, &mut block)? {
//!     // Hand `block` (interleaved stereo at `b.pts`) to the encoder.
//!     # let _ = b;
//! }
//! # Ok::<(), jstream_audio::AudioError>(())
//! ```

#![forbid(unsafe_code)]

mod error;
pub mod filter;
mod handle;
pub mod meter;
mod rt;

pub use error::AudioError;
pub use handle::{
    BusControl, BusId, BusStats, FilterControl, FilterId, InputControl, InputId, InputStats,
    MasterControl, OutputTapControl, OutputTapId,
};
pub use rt::bus::MAX_BUSES;
pub use rt::chain::{FilterParams, FilterSpec};
pub use rt::host::HostMemory;
pub use rt::input::InputProducer;
pub use rt::mixer::{Block, Mixer, MixerConfig, MixerControl, MonitorTap};
pub use rt::monitor::{
    Monitor, MonitorControl, MonitorFeed, MonitorPlayer, MonitorPlug, MonitorSocket, MonitorStats,
    monitor_socket,
};
pub use rt::shared::MeterReading;
