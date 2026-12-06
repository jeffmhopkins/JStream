//! The cast output's errors.

use std::io;

/// Why a cast couldn't start or went on.
#[derive(Debug, thiserror::Error)]
pub enum CastError {
    /// A socket operation failed.
    #[error("{context}: {source}")]
    Io {
        /// What was being done.
        context: &'static str,
        /// The OS error.
        #[source]
        source: io::Error,
    },
    /// The TLS handshake or record layer failed.
    #[error("cast channel TLS: {0}")]
    Tls(#[from] rustls::Error),
    /// The device didn't answer an mDNS query in time.
    #[error("no Cast device with ID `{0}` answered on the network")]
    NotFound(String),
    /// The device didn't pass Cast device authentication, so it may not be a Cast
    /// device: nothing is cast to it.
    #[error("the device didn't prove it is a Cast device: {0}")]
    NotACastDevice(#[from] jstream_cast::auth::AuthError),
    /// The operating system's random source failed.
    #[error("the system random source failed")]
    Random,
}

impl CastError {
    pub(crate) fn io(context: &'static str, source: io::Error) -> Self {
        Self::Io { context, source }
    }
}
