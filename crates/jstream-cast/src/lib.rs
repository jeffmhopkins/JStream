//! The Google Cast sender side of the cast output, without I/O
//! (docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md).
//!
//! Docs: crates/jstream-cast/README.md#purpose, docs/ARCHITECTURE.md#crate-map, docs/adr/0281-cast-outputs-serve-the-program-to-one-device-on-the-lan.md, docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md
//!
//! A cast output plays the live program on a Google Cast device on the local network. The
//! engine finds the device with mDNS, opens the Cast control channel to it (TLS on port
//! 8009), launches the Default Media Receiver there and hands it the URL of a live HLS
//! stream that the engine serves; the device then fetches the stream itself. This crate
//! is every piece of that which isn't a socket, so the engine, the tests and the fuzzer
//! drive the same code:
//!
//! - [`frame`]: the Cast v2 `CastMessage` protobuf and its length-prefixed framing.
//! - [`session`]: the sender's [`Session`](session::Session): connect, launch, load,
//!   heartbeat, stop, and why a cast ended.
//! - [`dnssd`]: the mDNS query that finds `_googlecast._tcp` devices and the
//!   [`Device`](dnssd::Device)s an answer names.
//! - [`hls`]: the [`LiveWindow`](hls::LiveWindow): the live playlist over fMP4 segments
//!   and the bodies the media server answers with.
//!
//! ```
//! use jstream_cast::frame::{CastMessage, FrameReader};
//! use jstream_cast::session::{Session, SessionConfig, State};
//!
//! let mut s = Session::new(SessionConfig {
//!     sender_id: "sender-jstream".into(),
//!     url: "http://192.168.1.10:41234/3f…/live.m3u8".into(),
//!     title: "JStream".into(),
//! });
//! let mut wire = Vec::new();
//! for m in s.start(0) {
//!     wire.extend(m.to_frame());
//! }
//! let mut r = FrameReader::new();
//! r.push(&wire);
//! assert_eq!(r.next_message().unwrap().unwrap().namespace, jstream_cast::session::NS_CONNECTION);
//! assert_eq!(s.state(), &State::Launching);
//! # let _ = CastMessage::decode(&[]);
//! ```

#![forbid(unsafe_code)]

pub mod dnssd;
pub mod frame;
pub mod hls;
pub mod session;
