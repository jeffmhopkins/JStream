//! Stream outputs. For now these are the RTMP publish client ([`rtmp`]), which sends
//! already-built FLV tag bodies to an ingest server such as YouTube's, over TCP
//! (`rtmp://`) or TLS (`rtmps://`, rustls with the `aws-lc-rs` provider), and reconnects
//! with backoff when the connection drops, and the recording file sink ([`record`]),
//! which writes encoded packets as fragmented MP4, and the cast output's sockets
//! ([`cast`]): the mDNS scan for Cast devices, the media server they fetch the live
//! stream from, and the TLS channel that drives them. The `Output` trait comes
//! later; the virtual-camera output runs in `jstream-core`'s runtime.
//!
//! **Blocking I/O over `Read + Write`.** Network and file outputs run on the control
//! plane, whose rules allow allocating and waiting. A blocking client over a generic byte
//! stream fits there without tying this crate to an async runtime: each output runs on a
//! thread of its own (a `std` thread, or tokio's `spawn_blocking`), so a slow ingest
//! server or disk never stalls the control runtime, and the same code runs over TCP, TLS
//! or the tests' in-memory pipes. Only a reconnect attempt, which blocks for up to its
//! connect timeouts, gets a further thread, so the output's thread keeps dropping and
//! counting media meanwhile (docs/RULES.md#R-RT-004).

#![forbid(unsafe_code)]

pub mod cast;
pub mod record;
pub mod rtmp;
