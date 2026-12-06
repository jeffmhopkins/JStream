//! The Cast control channel: TLS to the device's port 8009, carrying the
//! [`Session`]'s messages, on a thread of its own.
//!
//! Cast devices present a TLS certificate they make for themselves, which chains to no
//! public root and changes from time to time, so the handshake accepts it, still
//! verifying the handshake's signature against its key. Then the device must pass Cast
//! device authentication ([`jstream_cast::auth`]): it signs a fresh challenge and that
//! TLS certificate with a device key whose certificate chains to Google's Cast roots.
//! A device that doesn't, such as a host on the network answering mDNS in a real
//! device's name, fails the start and is sent nothing, the stream URL included. The
//! channel carries the receiver launch, the stream URL and playback commands, and
//! nothing secret.
//!
//! [`CastLink::open`] connects, handshakes, authenticates the device and starts the
//! session before it returns, so a device that can't be reached or doesn't prove it is
//! a Cast device fails the start. The thread then reads the channel,
//! ticks the session about every 250 ms, and ends when the cast does or when
//! [`CastLink::stop`] asks.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, SocketAddrV4, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jstream_cast::auth::{self, CAST_ROOTS, NONCE_LEN, SignatureAlgorithm};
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

/// How long the device may take to answer the authentication challenge.
const AUTH_TIMEOUT: Duration = Duration::from_secs(5);

/// Verifies an RSA PKCS #1 v1.5 signature for device authentication; aws-lc-rs refuses keys
/// under 2048 bits.
fn verify_rsa(algorithm: SignatureAlgorithm, key: &[u8], message: &[u8], signature: &[u8]) -> bool {
    use aws_lc_rs::signature::{
        RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY, RSA_PKCS1_2048_8192_SHA256,
        RSA_PKCS1_2048_8192_SHA384, RSA_PKCS1_2048_8192_SHA512, RsaParameters, UnparsedPublicKey,
    };
    let parameters: &'static RsaParameters = match algorithm {
        SignatureAlgorithm::RsaPkcs1Sha1 => &RSA_PKCS1_2048_8192_SHA1_FOR_LEGACY_USE_ONLY,
        SignatureAlgorithm::RsaPkcs1Sha256 => &RSA_PKCS1_2048_8192_SHA256,
        SignatureAlgorithm::RsaPkcs1Sha384 => &RSA_PKCS1_2048_8192_SHA384,
        SignatureAlgorithm::RsaPkcs1Sha512 => &RSA_PKCS1_2048_8192_SHA512,
    };
    UnparsedPublicKey::new(parameters, key)
        .verify(message, signature)
        .is_ok()
}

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
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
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
    /// Connects to the device at `addr`, checks it is a Cast device, and starts casting
    /// `config.url` to it.
    ///
    /// # Errors
    /// [`CastError::NotACastDevice`] when it fails device authentication, and the
    /// connection's errors.
    pub fn open(addr: SocketAddrV4, config: SessionConfig) -> Result<Self, CastError> {
        Self::open_trusting(addr, config, &CAST_ROOTS)
    }

    /// [`open`](Self::open), with the device certificate checked against `roots` (DER)
    /// instead of Google's Cast roots. Test support, not a product option: a fake device
    /// signs with a test chain.
    ///
    /// # Errors
    /// As [`open`](Self::open).
    #[doc(hidden)]
    pub fn open_trusting(
        addr: SocketAddrV4,
        config: SessionConfig,
        roots: &[&[u8]],
    ) -> Result<Self, CastError> {
        let mut tls = connect(addr)?;
        authenticate(&mut tls, roots)?;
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

/// Runs Cast device authentication on a new channel: sends a challenge with a fresh
/// nonce and checks the device's answer against `roots` and the TLS certificate it
/// presented (module docs). Other messages before the answer are dropped.
fn authenticate(tls: &mut Tls, roots: &[&[u8]]) -> Result<(), CastError> {
    let peer = tls
        .conn
        .peer_certificates()
        .and_then(|certs| certs.first())
        .map(|cert| cert.as_ref().to_vec())
        .ok_or(auth::AuthError::PeerCertificate("is missing"))?;
    let mut nonce = [0u8; NONCE_LEN];
    getrandom::fill(&mut nonce).map_err(|_| CastError::Random)?;
    write_all(tls, vec![auth::challenge(&nonce)])
        .map_err(|e| CastError::io("sending the Cast device authentication challenge", e))?;
    let deadline = Instant::now() + AUTH_TIMEOUT;
    let mut reader = FrameReader::new();
    let mut buf = [0u8; 16 * 1024];
    let reply = loop {
        match reader.next_message() {
            Ok(Some(m)) if m.namespace == auth::NS_DEVICE_AUTH => break m,
            Ok(Some(_)) => continue,
            Ok(None) => {}
            Err(_) => return Err(auth::AuthError::Reply("is malformed").into()),
        }
        if Instant::now() >= deadline {
            return Err(auth::AuthError::Reply("never came").into());
        }
        match tls.read(&mut buf) {
            Ok(0) => return Err(auth::AuthError::Reply("never came: it closed the channel").into()),
            Ok(n) => reader.push(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => {
                return Err(CastError::io(
                    "reading the device's authentication answer",
                    e,
                ));
            }
        }
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    auth::authenticate(&reply, &peer, &nonce, now, roots, &verify_rsa)?;
    Ok(())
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

    const TEST_ROOT: &[u8] = include_bytes!("../../../jstream-cast/src/auth/testdata/root.der");
    const TEST_INTERMEDIATE: &[u8] =
        include_bytes!("../../../jstream-cast/src/auth/testdata/inter.der");
    const TEST_DEVICE: &[u8] = include_bytes!("../../../jstream-cast/src/auth/testdata/device.der");
    const TEST_DEVICE_KEY: &[u8] =
        include_bytes!("../../../jstream-cast/src/auth/testdata/device-key.pk8");

    /// How a fake device answers the authentication challenge.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Answer {
        /// As a Cast device does: the test chain, and the device key's signature.
        Signed,
        /// With the device certificate, but a signature over another TLS certificate.
        WrongConnection,
        /// With an error, as a device without TLS would.
        Error,
    }

    /// A TLS certificate for a fake device, valid from an hour ago for a day, as Cast
    /// devices' are short-lived.
    fn short_lived_cert() -> (rcgen::Certificate, rcgen::KeyPair) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let ymd = |secs: u64| {
            // Civil date from days since the epoch (Howard Hinnant's algorithm).
            let z = i64::try_from(secs / 86_400).unwrap() + 719_468;
            let era = z.div_euclid(146_097);
            let doe = z - era * 146_097;
            let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
            let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
            let mp = (5 * doy + 2) / 153;
            let day = u8::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap();
            let month = u8::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap();
            let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).unwrap();
            rcgen::date_time_ymd(year, month, day)
        };
        let mut params = rcgen::CertificateParams::new(vec!["cast-device".into()]).unwrap();
        // Midnight yesterday to midnight tomorrow: valid now, for under four days.
        params.not_before = ymd(now - 86_400);
        params.not_after = ymd(now + 86_400);
        let key = rcgen::KeyPair::generate().unwrap();
        (params.self_signed(&key).unwrap(), key)
    }

    /// The device key's answer to `challenge` on a connection whose TLS certificate is
    /// `peer`.
    fn answer(challenge: &[u8], peer: &[u8], how: Answer) -> CastMessage {
        if how == Answer::Error {
            return CastMessage {
                source: RECEIVER_0.into(),
                destination: "sender-0".into(),
                namespace: auth::NS_DEVICE_AUTH.into(),
                payload: Payload::Binary(vec![0x1a, 2, 0x08, 0]),
            };
        }
        // DeviceAuthMessage { challenge (1) { sender_nonce (2) = 16 bytes, … } }
        let nonce = &challenge[4..4 + NONCE_LEN];
        let signed_peer: &[u8] = if how == Answer::WrongConnection {
            TEST_DEVICE
        } else {
            peer
        };
        let key = aws_lc_rs::signature::RsaKeyPair::from_pkcs8(TEST_DEVICE_KEY).unwrap();
        let mut signature = vec![0; key.public_modulus_len()];
        key.sign(
            &aws_lc_rs::signature::RSA_PKCS1_SHA256,
            &aws_lc_rs::rand::SystemRandom::new(),
            &[nonce, signed_peer].concat(),
            &mut signature,
        )
        .unwrap();
        auth::AuthResponse {
            signature,
            device_certificate: TEST_DEVICE.to_vec(),
            intermediates: vec![TEST_INTERMEDIATE.to_vec()],
            sender_nonce: nonce.to_vec(),
            signature_algorithm: Some(SignatureAlgorithm::RsaPkcs1Sha256),
        }
        .to_message("sender-0")
    }

    /// A fake Cast device: a TLS server with a short-lived self-signed certificate that
    /// answers the authentication challenge as `how` says, launches the app on
    /// `LAUNCH`, plays on `LOAD`, and records what it got.
    fn fake_device(how: Answer) -> (SocketAddrV4, thread::JoinHandle<Vec<String>>) {
        let (cert, key) = short_lived_cert();
        let peer = cert.der().to_vec();
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into());
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let config = Arc::new(
            ServerConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()
                .unwrap()
                .with_no_client_auth()
                .with_single_cert(vec![cert.der().clone()], key)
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
                    let body = match &m.payload {
                        Payload::Binary(challenge) if m.namespace == auth::NS_DEVICE_AUTH => {
                            seen.push("AUTH".to_owned());
                            let _ = tls.write_all(&answer(challenge, &peer, how).to_frame());
                            continue;
                        }
                        Payload::Binary(_) => continue,
                        Payload::Utf8(body) => body,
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
            }
        });
        (addr, t)
    }

    fn config() -> SessionConfig {
        SessionConfig {
            sender_id: "sender-jstream".into(),
            url: "http://127.0.0.1:1/t/live.m3u8".into(),
            title: "JStream".into(),
        }
    }

    #[test]
    fn a_cast_authenticates_launches_loads_plays_and_stops_over_tls() {
        let (addr, device) = fake_device(Answer::Signed);
        let mut link = CastLink::open_trusting(addr, config(), &[TEST_ROOT]).unwrap();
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
                "AUTH", "CONNECT", "LAUNCH", "CONNECT", "LOAD", "STOP", "CLOSE", "CLOSE"
            ]
        );
    }

    /// #2078: a device that doesn't prove it is a Cast device gets nothing after the
    /// challenge: no launch, no stream URL.
    #[test]
    fn a_device_that_fails_authentication_is_sent_nothing() {
        for (how, roots, expected) in [
            // The test chain isn't Google's.
            (
                Answer::Signed,
                &CAST_ROOTS[..],
                "doesn't chain to a Cast root",
            ),
            // A signature from another connection, replayed.
            (Answer::WrongConnection, &[TEST_ROOT][..], "doesn't verify"),
            (
                Answer::Error,
                &[TEST_ROOT][..],
                "answered the challenge with error 0",
            ),
        ] {
            let (addr, device) = fake_device(how);
            let err = CastLink::open_trusting(addr, config(), roots).unwrap_err();
            assert!(matches!(err, CastError::NotACastDevice(_)), "{err}");
            assert!(err.to_string().contains(expected), "{err}");
            assert_eq!(device.join().unwrap(), ["AUTH"]);
        }
    }

    /// The embedded Cast roots read, and their own signatures verify through the same
    /// path a device's do.
    #[test]
    fn the_cast_roots_verify_their_own_signatures() {
        auth::check_roots(&CAST_ROOTS, &verify_rsa).unwrap();
        auth::check_roots(&[TEST_ROOT], &verify_rsa).unwrap();
        // A signature check that always fails, fails them.
        assert!(auth::check_roots(&CAST_ROOTS, &|_, _, _, _| false).is_err());
    }

    #[test]
    fn an_unreachable_device_fails_the_open() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let SocketAddr::V4(addr) = listener.local_addr().unwrap() else {
            unreachable!()
        };
        drop(listener);
        let err = CastLink::open(addr, config()).unwrap_err();
        assert!(matches!(err, CastError::Io { .. }), "{err}");
    }
}
