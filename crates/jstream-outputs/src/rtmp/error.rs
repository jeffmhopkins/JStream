//! The RTMP client's error type.

use std::io;
use std::time::Duration;

use jstream_media::MediaError;
use jstream_mux::MuxError;

/// Why an RTMP operation failed.
///
/// No variant carries the stream key or the full URL (which may hold credentials in its
/// query), so errors are safe to log (docs/RULES.md#R-SEC-001).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum RtmpError {
    /// Reading from or writing to the transport failed.
    #[error("I/O error while {during}")]
    Io {
        /// What the client was doing.
        during: &'static str,
        /// The underlying error.
        #[source]
        source: io::Error,
    },
    /// The peer closed the connection.
    #[error("connection closed by the server while {during}")]
    ConnectionClosed {
        /// What the client was doing.
        during: &'static str,
    },
    /// The URL is not `rtmp://host[:port]/app[/...]` or `rtmps://…`.
    #[error("invalid RTMP URL: {reason}")]
    InvalidUrl {
        /// What is wrong with it.
        reason: &'static str,
    },
    /// The stream key is empty.
    #[error("the stream key is empty")]
    EmptyStreamKey,
    /// The TLS handshake for `rtmps://` failed: for example the server's certificate
    /// does not name the URL's host, has expired, or chains to no trusted root. Also
    /// used for a TLS configuration the `aws-lc-rs` provider can't build.
    #[error("TLS failed")]
    Tls(#[source] rustls::Error),
    /// `rtmps://` needs trusted root certificates, and the operating system's trust
    /// store yielded none that could be used.
    #[error("no usable root certificates in the operating system's trust store")]
    NoRootCertificates,
    /// The server answered the handshake with an RTMP version other than 3.
    #[error("server handshake used RTMP version {version}, expected 3")]
    HandshakeVersion {
        /// The version byte S0 carried.
        version: u8,
    },
    /// The peer broke the chunk-stream or message format.
    #[error("RTMP protocol violation: {reason}")]
    Protocol {
        /// What was wrong.
        reason: String,
    },
    /// An AMF0 value could not be encoded, or a server message could not be decoded.
    /// The source is one of `jstream_mux`'s AMF0 errors, with the byte offset in the
    /// message body where there is one.
    #[error("AMF0 value could not be encoded or decoded")]
    Amf0(#[source] MuxError),
    /// The server answered a command with `_error`, or with a status of level `error`.
    #[error("server rejected `{command}`: {code} ({description})")]
    Rejected {
        /// The command that was rejected (`connect`, `createStream`, `publish`, …).
        command: &'static str,
        /// The status code, e.g. `NetConnection.Connect.Rejected` or
        /// `NetStream.Publish.BadName`; empty when the server sent none.
        code: String,
        /// The server's description; empty when it sent none.
        description: String,
    },
    /// A command's `_result` did not have the expected shape.
    #[error("unexpected reply to `{command}`: {reason}")]
    UnexpectedReply {
        /// The command that was answered.
        command: &'static str,
        /// What was wrong with the reply.
        reason: &'static str,
    },
    /// A chunk size outside 1..=0x7FFF_FFFF was requested.
    #[error("chunk size {size} is outside 1..=2147483647")]
    InvalidChunkSize {
        /// The size given.
        size: u32,
    },
    /// A message payload was empty or longer than RTMP's 24-bit length field allows.
    #[error("message payload of {len} bytes is not in 1..=16777215")]
    PayloadSize {
        /// The payload length given.
        len: usize,
    },
    /// A media timestamp could not be turned into RTMP milliseconds.
    #[error("timestamp cannot be sent as RTMP milliseconds")]
    Timestamp(#[from] MediaError),
    /// A media timestamp was negative.
    #[error("timestamp {ms} ms is negative; RTMP timestamps start at 0")]
    NegativeTimestamp {
        /// The timestamp in milliseconds.
        ms: i64,
    },
    /// A [`ReconnectingPublisher`](super::ReconnectingPublisher) reached its policy's
    /// attempt or outage limit and stopped retrying. Why each attempt failed is logged.
    #[error("gave up reconnecting after {attempts} attempts and {outage:?} without a connection")]
    ReconnectGaveUp {
        /// Reconnect attempts made in the outage.
        attempts: u32,
        /// How long the connection had been down.
        outage: Duration,
    },
}

impl RtmpError {
    /// An I/O error, or [`RtmpError::ConnectionClosed`] for an unexpected end of stream.
    pub(crate) fn io(during: &'static str, source: io::Error) -> Self {
        if source.kind() == io::ErrorKind::UnexpectedEof {
            Self::ConnectionClosed { during }
        } else {
            Self::Io { during, source }
        }
    }

    pub(crate) fn protocol(reason: impl Into<String>) -> Self {
        Self::Protocol {
            reason: reason.into(),
        }
    }
}
