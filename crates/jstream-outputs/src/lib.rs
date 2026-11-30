//! Stream outputs. For now these are the RTMP publish client ([`rtmp`]), which sends
//! already-built FLV tag bodies to an ingest server such as YouTube's, over TCP
//! (`rtmp://`) or TLS (`rtmps://`, rustls with the `ring` provider), and reconnects
//! with backoff when the connection drops, and the recording file sink ([`record`]),
//! which writes encoded packets as fragmented MP4, and the cast output's sockets
//! ([`cast`]): the mDNS scan for Cast devices, the media server they fetch the live
//! stream from, and the TLS channel that drives them. The `Output` trait comes
//! later; the virtual-camera output runs in `jstream-core`'s runtime.
//!
//! Docs: docs/ARCHITECTURE.md#crate-map, crates/jstream-outputs/README.md#purpose, crates/jstream-outputs/README.md#cast, docs/security/threat-model.md#cast, docs/adr/0058-youtube-sign-in-with-a-jstream-client.md, docs/adr/0140-source-types-and-decoding-scope-v3.md

#![forbid(unsafe_code)]

pub mod cast;
pub mod record;
pub mod rtmp;
