//! The Cast control channel: TLS to the device's port 8009, carrying the
//! [`Session`]'s messages, on a thread of its own.
//!
//! Cast devices present a certificate they make for themselves, which chains to no
//! public root and changes from time to time, so the channel accepts it without a check
//! (ADR-0281 §5); the handshake's signature is still verified against the certificate's
//! key. The channel carries the receiver launch, the stream URL and playback commands,
//! and nothing secret.
//!
//! [`CastLink::open`] connects, handshakes and starts the session before it returns, so
//! a device that can't be reached fails the start. The thread then reads the channel,
//! ticks the session about every 250 ms, and ends when the cast does or when
//! [`CastLink::stop`] asks.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, SocketAddrV4, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jstream_cast::frame::{CastMessage, FrameReader};
use jstream_cast::session::{Session, SessionConfig, State};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{ClientConfig, ClientConnection, DigitallySignedStruct, SignatureScheme, StreamOwned};

use super::CastError;

/// How long connecting and the TLS handshake may take.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How long one read waits before the session is ticked.
const READ_SLICE: Duration = Duration::from_millis(250);
/// How long a write may take.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Accepts any certificate, but checks the handshake signature with it, as the Cast
/// channel needs (module docs).
#[derive(Debug)]
struct AnyDeviceCert(Arc<CryptoProvider>);

impl ServerCertVerifier for AnyDeviceCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn client_config() -> Result<Arc<ClientConfig>, CastError> {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AnyDeviceCert(provider)))
        .with_no_client_auth();
    Ok(Arc::new(config))
}

type Tls = StreamOwned<ClientConnection, TcpStream>;

/// A live cast's channel. Dropping it stops the cast.
#[derive(Debug)]
pub struct CastLink {
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    ready: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl CastLink {
    /// Connects to the device at `addr` and starts casting `config.url` to it.
    pub fn open(addr: SocketAddrV4, config: SessionConfig) -> Result<Self, CastError> {
        let mut tls = connect(addr)?;
        let mut session = Session::new(config);
        let epoch = Instant::now();
        write_all(&mut tls, session.start(0)).map_err(|e| CastError::io("starting the cast", e))?;
        let state = Arc::new(Mutex::new(session.state().clone()));
        let stop = Arc::new(AtomicBool::new(false));
        let ready = Arc::new(AtomicBool::new(false));
        let (s, st, r) = (state.clone(), stop.clone(), ready.clone());
        let thread = thread::Builder::new()
            .name("cast-channel".into())
            .spawn(move || run(tls, session, epoch, &s, &st, &r))
            .map_err(|e| CastError::io("starting the cast channel", e))?;
        Ok(Self {
            state,
            stop,
            ready,
            thread: Some(thread),
        })
    }

    /// The stream has segments to play: the device is told to load it once its app is
    /// up ([`Session::set_media_ready`]).
    pub fn set_media_ready(&self) {
        self.ready.store(true, Ordering::Relaxed);
    }

    /// Where the cast is.
    pub fn state(&self) -> State {
        self.state.lock().map_or(State::Idle, |s| s.clone())
    }

    /// Stops the receiver app and closes the channel, waiting for the thread.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for CastLink {
    fn drop(&mut self) {
        self.stop();
    }
}

fn connect(addr: SocketAddrV4) -> Result<Tls, CastError> {
    let tcp = TcpStream::connect_timeout(&SocketAddr::V4(addr), CONNECT_TIMEOUT)
        .map_err(|e| CastError::io("connecting to the Cast device", e))?;
    let io = |e| CastError::io("setting up the cast channel", e);
    tcp.set_nodelay(true).map_err(io)?;
    tcp.set_read_timeout(Some(CONNECT_TIMEOUT)).map_err(io)?;
    tcp.set_write_timeout(Some(CONNECT_TIMEOUT)).map_err(io)?;
    let name = ServerName::IpAddress((*addr.ip()).into());
    let conn = ClientConnection::new(client_config()?, name)?;
    let mut tls = StreamOwned::new(conn, tcp);
    while tls.conn.is_handshaking() {
        tls.conn.complete_io(&mut tls.sock).map_err(|e| {
            match e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
                Some(t) => CastError::Tls(t.clone()),
                None => CastError::io("the cast channel's TLS handshake", e),
            }
        })?;
    }
    tls.sock.set_read_timeout(Some(READ_SLICE)).map_err(io)?;
    tls.sock
        .set_write_timeout(Some(WRITE_TIMEOUT))
        .map_err(io)?;
    Ok(tls)
}

fn write_all(tls: &mut Tls, msgs: Vec<CastMessage>) -> io::Result<()> {
    for m in msgs {
        tls.write_all(&m.to_frame())?;
    }
    tls.flush()
}

fn run(
    mut tls: Tls,
    mut session: Session,
    epoch: Instant,
    state: &Mutex<State>,
    stop: &AtomicBool,
    ready: &AtomicBool,
) {
    let mut told_ready = false;
    let mut reader = FrameReader::new();
    let mut buf = [0u8; 16 * 1024];
    let now = || u64::try_from(epoch.elapsed().as_millis()).unwrap_or(u64::MAX);
    let publish = |s: &Session| {
        if let Ok(mut st) = state.lock() {
            *st = s.state().clone();
        }
    };
    loop {
        if stop.load(Ordering::Relaxed) {
            let _ = write_all(&mut tls, session.stop());
            tls.conn.send_close_notify();
            let _ = tls.flush();
            publish(&session);
            return;
        }
        match tls.read(&mut buf) {
            Ok(0) => {
                // The device closed the connection.
                let _ = write_all(&mut tls, session.stop());
                if let Ok(mut st) = state.lock() {
                    *st = State::Ended(jstream_cast::session::EndReason::Closed);
                }
                return;
            }
            Ok(n) => {
                reader.push(&buf[..n]);
                loop {
                    match reader.next_message() {
                        Ok(Some(m)) => {
                            let out = session.on_message(&m, now());
                            if write_all(&mut tls, out).is_err() {
                                break;
                            }
                        }
                        Ok(None) => break,
                        Err(e) => {
                            tracing::warn!(error = %e, "cast channel out of step");
                            if let Ok(mut st) = state.lock() {
                                *st = State::Ended(jstream_cast::session::EndReason::Closed);
                            }
                            return;
                        }
                    }
                }
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => {
                tracing::warn!(error = %e, "cast channel read");
                if let Ok(mut st) = state.lock() {
                    *st = State::Ended(jstream_cast::session::EndReason::Closed);
                }
                return;
            }
        }
        let mut out = session.tick(now());
        if !told_ready && ready.load(Ordering::Relaxed) {
            told_ready = true;
            out.extend(session.set_media_ready());
        }
        let wrote = write_all(&mut tls, out);
        publish(&session);
        if matches!(session.state(), State::Ended(_)) {
            if let State::Ended(reason) = session.state() {
                tracing::info!(?reason, "cast ended");
            }
            return;
        }
        if let Err(e) = wrote {
            tracing::warn!(error = %e, "cast channel write");
            if let Ok(mut st) = state.lock() {
                *st = State::Ended(jstream_cast::session::EndReason::Closed);
            }
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::{Ipv4Addr, TcpListener};
    use std::sync::Arc;

    use jstream_cast::frame::Payload;
    use jstream_cast::session::{
        DEFAULT_MEDIA_RECEIVER, EndReason, NS_MEDIA, NS_RECEIVER, RECEIVER_0,
    };
    use rustls::{ServerConfig, ServerConnection};

    use super::*;

    /// A fake Cast device: a TLS server with a self-signed certificate that launches the
    /// app on `LAUNCH`, plays on `LOAD`, and records what it got.
    fn fake_device() -> (SocketAddrV4, thread::JoinHandle<Vec<String>>) {
        let cert = rcgen::generate_simple_self_signed(vec!["cast-device".into()]).unwrap();
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(cert.signing_key.serialize_der().into());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = Arc::new(
            ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.cert.der().clone()], key)
                .unwrap(),
        );
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        let t = thread::spawn(move || {
            let (tcp, _) = listener.accept().unwrap();
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut tls = StreamOwned::new(ServerConnection::new(config).unwrap(), tcp);
            let mut reader = FrameReader::new();
            let mut seen = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let n = match tls.read(&mut buf) {
                    Ok(0) | Err(_) => return seen,
                    Ok(n) => n,
                };
                reader.push(&buf[..n]);
                while let Ok(Some(m)) = reader.next_message() {
                    let Payload::Utf8(body) = &m.payload else {
                        continue;
                    };
                    let v: serde_json::Value = serde_json::from_str(body).unwrap();
                    let kind = v["type"].as_str().unwrap().to_owned();
                    seen.push(kind.clone());
                    let reply = |ns: &str, src: &str, body: serde_json::Value| {
                        CastMessage::utf8(src, m.source.clone(), ns, body.to_string()).to_frame()
                    };
                    let out = match kind.as_str() {
                        "LAUNCH" => reply(
                            NS_RECEIVER,
                            RECEIVER_0,
                            serde_json::json!({
                                "type": "RECEIVER_STATUS", "requestId": v["requestId"],
                                "status": { "applications": [{ "appId": DEFAULT_MEDIA_RECEIVER, "transportId": "web-1", "sessionId": "s-1" }] }
                            }),
                        ),
                        "LOAD" => reply(
                            NS_MEDIA,
                            "web-1",
                            serde_json::json!({
                                "type": "MEDIA_STATUS", "requestId": v["requestId"], "status": [{ "playerState": "PLAYING" }]
                            }),
                        ),
                        _ => continue,
                    };
                    let _ = tls.write_all(&out);
                }
                if seen.last().is_some_and(|k| k == "STOP") {
                    // Read on to the CLOSEs.
                    continue;
                }
            }
        });
        (addr, t)
    }

    #[test]
    fn a_cast_launches_loads_plays_and_stops_over_tls() {
        let (addr, device) = fake_device();
        let mut link = CastLink::open(
            addr,
            SessionConfig {
                sender_id: "sender-jstream".into(),
                url: "http://127.0.0.1:1/t/live.m3u8".into(),
                title: "JStream".into(),
            },
        )
        .unwrap();
        link.set_media_ready();
        let deadline = Instant::now() + Duration::from_secs(5);
        while link.state() != State::Playing && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(link.state(), State::Playing);
        link.stop();
        assert_eq!(link.state(), State::Ended(EndReason::Stopped));
        let seen = device.join().unwrap();
        assert_eq!(
            seen,
            [
                "CONNECT", "LAUNCH", "CONNECT", "LOAD", "STOP", "CLOSE", "CLOSE"
            ]
        );
    }

    #[test]
    fn an_unreachable_device_fails_the_open() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        drop(listener);
        let err = CastLink::open(
            addr,
            SessionConfig {
                sender_id: "s".into(),
                url: "u".into(),
                title: "t".into(),
            },
        )
        .unwrap_err();
        assert!(matches!(err, CastError::Io { .. }), "{err}");
    }
}
