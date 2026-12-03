//! The cast output's sockets:
//! finding Cast devices with mDNS ([`discover`]), the media server the device fetches the
//! live stream from ([`server`]), and the TLS control channel that drives the device
//! ([`channel`]). The formats and the sender's state machine are `jstream-cast`'s; this
//! module only moves their bytes.
//!
//! Security posture:
//! the server exists only while a cast is live, admits only the device's address, and
//! serves one stream under a fresh random path; the control channel is TLS without a
//! certificate check; discovery queries and never announces.

pub mod channel;
pub mod discover;
mod error;
pub mod server;

pub use error::CastError;
