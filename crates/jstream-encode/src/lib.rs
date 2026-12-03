//! Encoder sessions. A session owns one platform encoder (`jstream-platform`'s
//! `VideoEncoder` or `AudioEncoder`) and runs it on its own encode thread. The render or
//! mixer side pushes frames or sample blocks into a bounded queue that never blocks and
//! drops (and counts) when full; the encode thread paces the encoder with `can_accept`
//! and `poll`, and fans each packet out to any number of subscribers, each with its own
//! bounded queue, so a slow output loses packets without stalling the encoder or the
//! other outputs (R-RT-004). [`SessionRegistry`] shares one session between outputs
//! with the same mix and settings. Layer 3: depends only on `jstream-platform`.
//!
//! # Threads and pacing
//!
//! Each session spawns one named thread (`jstream-encode-video` or `-audio`) that owns the
//! encoder, the input queue's receiving end and every subscriber's sending end. It takes
//! an input only when the encoder's `can_accept` is true, and calls `poll` after every
//! input and at least every [`SessionOptions::poll_interval`] (4 ms by default), input or
//! not, because Media Foundation's asynchronous encoders only make progress when their
//! events are pumped. When the encoder can't accept, the thread parks for one interval
//! and leaves inputs in the queue. It never waits on the control plane (R-RT-002).
//! Packets are fanned out by cloning an `Arc`, and the packet and subscriber vectors are
//! reused, so this crate's loop doesn't allocate per frame (the encoder itself may).
//!
//! Handles reach the thread only through `std::sync::mpsc` channels, atomics and set-once
//! cells: a bounded channel for inputs, an unbounded one for new subscribers, atomic
//! counters, and `finishing` and `aborting` flags, with a wake message and `unpark` so a
//! flag is seen without waiting out the interval.
//!
//! # Queues and drops (R-RT-004)
//!
//! - **Input queue** ([`SessionOptions::input_capacity`], 8 by default). `push` never
//!   blocks: a full queue drops the input and counts it (`dropped_queue_full`). A slow
//!   encoder backs up into this queue, so the newest inputs are dropped at the source.
//! - **Video drops need no repair.** The encoder places keyframes by counting the frames it
//!   is given, so a dropped frame never removes one. A keyframe request is passed to the
//!   encoder just before the input it applies to, so a dropped input doesn't lose it.
//! - **Audio drops are filled with silence.** Audio encoders time packets by counting
//!   samples, so a dropped block would pull every later packet earlier. The block after a
//!   drop is marked, and the thread encodes silence from the end of the last block it
//!   encoded to that block's `pts`, when the gap is positive and at most
//!   [`SessionOptions::max_audio_gap`] (1 s by default). Gaps without a drop are left
//!   alone, so rounding upstream never inserts samples. A block the encoder refuses as
//!   busy, or the silence before it, marks the next block the same way. Filled frames are
//!   counted (`silence_frames`), and are not drops.
//! - **Encoder busy.** An encoder that answers busy despite `can_accept` drops the input
//!   (`dropped_encoder_busy`). At `finish`, inputs the encoder can't take within
//!   [`SessionOptions::finish_timeout`] (2 s) are dropped the same way.
//! - **Subscriber queues** ([`SessionOptions::subscriber_capacity`], 512 packets by default,
//!   or per subscription). A full queue drops the packet for that subscriber only. After a
//!   video drop the subscriber gets nothing until the next keyframe, and the skipped
//!   packets count as dropped too.
//!
//! # Joining late, and the codec configuration
//!
//! A new subscriber joins on the encode thread before the next packet is published and
//! starts at the next keyframe, so its stream decodes from its first packet. Every AAC
//! packet is a keyframe, so audio subscribers start at once. Joining also asks the encoder
//! for a keyframe, so with an encoder that can force one the subscriber's first packet is
//! the next frame; requests coalesce, and a subscriber resynchronising after its own drop
//! doesn't ask, or a slow subscriber would make every subscriber pay for extra keyframes.
//! [`Subscription::info`] carries what a muxer's track header needs: the opened codec and
//! the [`EncoderSettings`]. H.264's parameter sets come in-band with each keyframe.
//!
//! # Ending a session
//!
//! [`VideoSession::finish`] and [`AudioSession::finish`] refuse further input, encode what
//! is queued, finish the encoder, publish the tail, then end every subscription with
//! [`StreamEnd::Finished`] once its packets are read. Any encoder error but busy stops the
//! session, and a panic on the encode thread is caught there; subscribers get the packets
//! already published, then [`StreamEnd::Failed`], and `finish` returns the error. Dropping
//! a session without finishing it aborts: subscribers get [`StreamEnd::Closed`] and the
//! drop joins the thread. The thread records how the session ended before it drops any
//! subscriber queue, so a subscriber that sees its queue close always finds the reason.
//!
//! # Stats
//!
//! [`SessionStats`] are atomic counters read without stopping the thread. A snapshot can
//! be mid-update but never ahead of itself: an input is counted `received` before it is
//! queued, later stages count with release ordering, and a snapshot reads them in reverse
//! with acquire. So it never shows more `encoded` plus `dropped_encoder_busy` than
//! `received`, nor more `keyframes` than `packets`; for video, nor more `packets` than
//! `received`. An audio session can, since a block may give several packets and gap-fill
//! gives packets for blocks never received. The engine reports the drops in `stats.tick`.
//!
//! # GPU frames
//!
//! [`VideoSession::open_on`] asks the codec backend for encoders on the platform's GPU
//! context. If the backend has a GPU path and its encoder opens, the session takes the
//! platform's NV12 encode targets ([`VideoPath::Gpu`]). Otherwise it opens the CPU encoder
//! as configured ([`VideoPath::Cpu`], with the reason), and only that failing is an error.
//! A CPU session opened in NV12 also takes RGBA8 and BGRA8 frames and converts them on the
//! encode thread. Sessions pass frames through untouched and drop a frame they don't
//! encode, so the producer gets its encode target back without waiting for the encoder.

#![forbid(unsafe_code)]

mod audio;
mod error;
mod fanout;
mod registry;
mod session;
mod video;

pub use audio::{AudioInput, AudioSession};
pub use error::{EncodeError, PushError, StreamEnd};
pub use fanout::{SubscriberStats, Subscription};
pub use registry::{SessionKey, SessionRegistry};
pub use session::{EncoderSettings, SessionOptions, SessionStats, StatsHandle, StreamInfo};
pub use video::{VideoInput, VideoPath, VideoSession};

#[cfg(test)]
mod gpu_tests;
#[cfg(test)]
mod tests;
