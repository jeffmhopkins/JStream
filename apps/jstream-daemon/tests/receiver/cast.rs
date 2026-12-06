//! A fake Google Cast device, for testing the cast output without a TV.
//!
//! It plays the device's three parts as a real one does, over real sockets:
//!
//! - **Discovery**: it answers the engine's mDNS query for `_googlecast._tcp.local` on the
//!   mDNS group (224.0.0.251:5353) with PTR, SRV, TXT (`id`, `fn`, `md`) and A records,
//!   sent straight back to the query's port, as Cast devices do. It answers the same
//!   query sent to [`FakeCastDevice::loopback`] too, for an engine aimed there
//!   (`Engine::discover_cast_at`) where the test can't use the system's multicast.
//! - **Control**: a TLS listener with a short-lived self-signed certificate, speaking
//!   Cast v2 (length-prefixed `CastMessage` frames). It answers the sender's device
//!   authentication challenge with the test chain in `jstream-cast`'s `auth/testdata`,
//!   which the engine trusts once the test calls `Engine::trust_cast_roots` with
//!   [`TEST_ROOT`]. It plays the Default Media Receiver: a
//!   `LAUNCH` gets a `RECEIVER_STATUS` listing the app, a `LOAD` starts the player and
//!   gets `MEDIA_STATUS` `BUFFERING`, then `PLAYING` once the player has segments. It
//!   pings the sender every 5 s, answers its pings, and, like a TV, repeats its receiver
//!   and media status to every sender (`*`) on a timer ([`Behaviour::status_every`]).
//! - **Playback**: the player fetches the playlist URL the `LOAD` named about once a
//!   second, as the receiver app does, and every init and media segment it lists, from
//!   the engine's media server, and counts what it got.
//!
//! [`FakeCastDevice::cast_elsewhere`] and [`FakeCastDevice::power_off`] play someone else
//! casting to the device and the device going away.

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jstream_cast::auth::{self, AuthResponse, NONCE_LEN, SignatureAlgorithm};
use jstream_cast::dnssd::{MDNS_GROUP, MDNS_PORT, SERVICE};
use jstream_cast::frame::{CastMessage, FrameReader, Payload};
use jstream_cast::session::{
    DEFAULT_MEDIA_RECEIVER, NS_CONNECTION, NS_HEARTBEAT, NS_MEDIA, NS_RECEIVER, RECEIVER_0,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use serde_json::{Value, json};

/// The root of the test chain the device authenticates with, for
/// `Engine::trust_cast_roots`.
pub(crate) const TEST_ROOT: &[u8] =
    include_bytes!("../../../../crates/jstream-cast/src/auth/testdata/root.der");
const TEST_INTERMEDIATE: &[u8] =
    include_bytes!("../../../../crates/jstream-cast/src/auth/testdata/inter.der");
const TEST_DEVICE: &[u8] =
    include_bytes!("../../../../crates/jstream-cast/src/auth/testdata/device.der");
const TEST_DEVICE_KEY: &[u8] =
    include_bytes!("../../../../crates/jstream-cast/src/auth/testdata/device-key.pk8");

/// The receiver app's transport ID and session ID on the fake device.
const TRANSPORT: &str = "web-1";
const APP_SESSION: &str = "fake-session-1";
/// The media session the player reports.
const MEDIA_SESSION: u64 = 1;
/// How often the device pings the sender.
const PING_EVERY: Duration = Duration::from_secs(5);
/// How often the player re-reads the playlist.
const POLL_EVERY: Duration = Duration::from_millis(1000);
/// The segments the player holds before it reports `PLAYING`.
const PLAY_AFTER: usize = 2;

/// How the fake device behaves.
#[derive(Clone, Debug)]
pub(crate) struct Behaviour {
    /// The device's ID, as its TXT record gives it.
    pub id: String,
    /// The name its TXT record gives it.
    pub name: String,
    /// While the app runs, the device sends an unsolicited `RECEIVER_STATUS` and
    /// `MEDIA_STATUS` to every sender this often, as TVs do. `None` sends them only when
    /// asked or when something changes.
    pub status_every: Option<Duration>,
}

impl Behaviour {
    /// A device with a random ID that repeats its status every second.
    pub(crate) fn chatty(name: &str) -> Self {
        let mut raw = [0u8; 8];
        getrandom::fill(&mut raw).expect("random bytes");
        let id: String = raw.iter().map(|b| format!("{b:02x}")).collect();
        Self {
            id,
            name: name.to_owned(),
            status_every: Some(Duration::from_secs(1)),
        }
    }
}

/// What the device has seen.
#[derive(Clone, Debug, Default)]
pub(crate) struct Seen {
    /// mDNS queries answered.
    pub queries: usize,
    /// Control connections accepted.
    pub connections: usize,
    /// `LAUNCH`es, `LOAD`s and `STOP`s received.
    pub launches: usize,
    pub loads: usize,
    pub stops: usize,
    /// The URL the latest `LOAD` named.
    pub url: Option<String>,
    /// Pings and pongs from the sender.
    pub pings: usize,
    pub pongs: usize,
    /// Playlist reads, and the init and media segments fetched, with their bytes.
    pub playlists: usize,
    pub inits: usize,
    pub segments: usize,
    pub bytes: u64,
    /// The player's failed fetches, each as `<path>: <why>`.
    pub fetch_errors: Vec<String>,
    /// Whether the player reports `PLAYING`.
    pub playing: bool,
}

struct Shared {
    behaviour: Behaviour,
    seen: Mutex<Seen>,
    stop: AtomicBool,
    /// Set by [`FakeCastDevice::power_off`]: nothing more is read, answered or sent.
    off: AtomicBool,
    /// Set by [`FakeCastDevice::cast_elsewhere`]: the next status names another app.
    replaced: AtomicBool,
}

impl Shared {
    fn seen(&self) -> std::sync::MutexGuard<'_, Seen> {
        self.seen.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn running(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && !self.off.load(Ordering::Acquire)
    }
}

/// A running fake device. Dropping it stops it.
pub(crate) struct FakeCastDevice {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
    /// Where it answers queries sent to it alone, on loopback.
    loopback: SocketAddrV4,
}

impl FakeCastDevice {
    /// Starts answering mDNS and listening for the control channel.
    ///
    /// # Panics
    /// When port 5353 can't be bound or the mDNS group joined, or the listener can't
    /// open.
    pub(crate) fn start(behaviour: Behaviour) -> Self {
        let shared = Arc::new(Shared {
            behaviour,
            seen: Mutex::default(),
            stop: AtomicBool::new(false),
            off: AtomicBool::new(false),
            replaced: AtomicBool::new(false),
        });
        let listener = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a control port");
        listener
            .set_nonblocking(true)
            .expect("a non-blocking listener");
        let port = listener.local_addr().expect("the control port").port();
        let mdns = mdns_socket();
        mdns.join_multicast_v4(&MDNS_GROUP, &Ipv4Addr::UNSPECIFIED)
            .expect("the mDNS group");
        mdns.set_read_timeout(Some(Duration::from_millis(50)))
            .expect("a read timeout");
        let unicast = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("a loopback port");
        unicast
            .set_read_timeout(Some(Duration::from_millis(50)))
            .expect("a read timeout");
        let SocketAddr::V4(loopback) = unicast.local_addr().expect("the loopback port") else {
            unreachable!("bound to an IPv4 address");
        };
        let (config, certificate) = server_config();
        let tls = Arc::new(config);
        let certificate: Arc<[u8]> = certificate.into();
        let mut threads = Vec::new();
        for (name, socket) in [("fake-cast-mdns", mdns), ("fake-cast-unicast", unicast)] {
            let s = Arc::clone(&shared);
            threads.push(
                thread::Builder::new()
                    .name(name.into())
                    .spawn(move || answer_mdns(&socket, port, &s))
                    .expect("the mDNS thread"),
            );
        }
        let s = Arc::clone(&shared);
        threads.push(
            thread::Builder::new()
                .name("fake-cast-accept".into())
                .spawn(move || accept(&listener, &tls, &certificate, &s))
                .expect("the accept thread"),
        );
        Self {
            shared,
            threads,
            loopback,
        }
    }

    /// The device's ID, which a cast output is paired to.
    pub(crate) fn id(&self) -> &str {
        &self.shared.behaviour.id
    }

    /// Where it answers a query sent to it alone, on loopback: its address there is
    /// `127.0.0.1`, which the engine then opens the cast to.
    pub(crate) fn loopback(&self) -> SocketAddrV4 {
        self.loopback
    }

    /// What it has seen so far.
    pub(crate) fn seen(&self) -> Seen {
        self.shared.seen().clone()
    }

    /// Someone else casts to the device: its next status lists another app, and the
    /// player stops.
    pub(crate) fn cast_elsewhere(&self) {
        self.shared.replaced.store(true, Ordering::Release);
    }

    /// The device goes away: it stops answering anything, without closing the channel.
    pub(crate) fn power_off(&self) {
        self.shared.off.store(true, Ordering::Release);
    }
}

impl Drop for FakeCastDevice {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

// ---------------------------------------------------------------------------------------
// Discovery

fn answer_mdns(socket: &UdpSocket, port: u16, shared: &Shared) {
    let mut buf = [0u8; 9000];
    while shared.running() {
        let (n, from) = match socket.recv_from(&mut buf) {
            Ok((n, SocketAddr::V4(from))) => (n, from),
            Ok(_) => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                continue;
            }
            Err(e) => panic!("reading mDNS: {e}"),
        };
        let query = &buf[..n];
        // A query (QR clear) that names the Cast service.
        let is_query = query.len() > 12 && query[2] & 0x80 == 0;
        if !is_query || !contains(query, b"_googlecast") {
            continue;
        }
        let answer = mdns_answer(&shared.behaviour, port, *from.ip());
        // Straight back to the query's port: the engine asks from an ordinary port.
        if socket.send_to(&answer, from).is_ok() {
            shared.seen().queries += 1;
        }
    }
}

/// Port 5353, shared with the system's own mDNS responder where there is one (macOS's
/// mDNSResponder, Avahi): with the address and port reusable, each gets the group's
/// datagrams.
fn mdns_socket() -> UdpSocket {
    let socket = socket2::Socket::new(
        socket2::Domain::IPV4,
        socket2::Type::DGRAM,
        Some(socket2::Protocol::UDP),
    )
    .expect("a UDP socket");
    socket.set_reuse_address(true).expect("SO_REUSEADDR");
    #[cfg(unix)]
    socket.set_reuse_port(true).expect("SO_REUSEPORT");
    socket
        .bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT).into())
        .expect("the mDNS port, for the fake device's answers");
    socket.into()
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

fn put_name(out: &mut Vec<u8>, name: &str) {
    for label in name.split('.') {
        out.push(u8::try_from(label.len()).expect("a short label"));
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
}

fn put_record(out: &mut Vec<u8>, owner: &str, kind: u16, data: &[u8]) {
    put_name(out, owner);
    out.extend_from_slice(&kind.to_be_bytes());
    // Class IN with the cache-flush bit, TTL 120 s.
    out.extend_from_slice(&[0x80, 0x01, 0, 0, 0, 120]);
    out.extend_from_slice(&u16::try_from(data.len()).expect("short data").to_be_bytes());
    out.extend_from_slice(data);
}

/// An mDNS response: PTR to the instance, then its SRV, TXT and the host's A record.
fn mdns_answer(device: &Behaviour, port: u16, ip: Ipv4Addr) -> Vec<u8> {
    let instance = format!("FakeCast-{}.{SERVICE}", device.id);
    let host = format!("fake-{}.local", device.id);
    // ID 0, flags: response, authoritative; 1 answer, 3 additional.
    let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 3];
    let mut ptr = Vec::new();
    put_name(&mut ptr, &instance);
    put_record(&mut out, SERVICE, 12, &ptr);
    let mut srv = vec![0, 0, 0, 0];
    srv.extend_from_slice(&port.to_be_bytes());
    put_name(&mut srv, &host);
    put_record(&mut out, &instance, 33, &srv);
    let mut txt = Vec::new();
    for entry in [
        format!("id={}", device.id),
        format!("fn={}", device.name),
        "md=Fake Cast".to_owned(),
    ] {
        txt.push(u8::try_from(entry.len()).expect("a short entry"));
        txt.extend_from_slice(entry.as_bytes());
    }
    put_record(&mut out, &instance, 16, &txt);
    put_record(&mut out, &host, 1, &ip.octets());
    out
}

// ---------------------------------------------------------------------------------------
// Control

/// The device's TLS configuration, and its certificate (DER): valid from midnight
/// yesterday to midnight tomorrow (UTC), as Cast devices' certificates are short-lived
/// and the sender refuses one valid for longer.
fn server_config() -> (ServerConfig, Vec<u8>) {
    let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).expect("a key");
    let mut params = rcgen::CertificateParams::new(vec!["fake-cast.local".to_owned()])
        .expect("certificate params");
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after 1970")
        .as_secs();
    let (year, month, day) = civil_date(now - 86_400);
    params.not_before = rcgen::date_time_ymd(year, month, day);
    let (year, month, day) = civil_date(now + 86_400);
    params.not_after = rcgen::date_time_ymd(year, month, day);
    let cert = params.self_signed(&key).expect("a self-signed certificate");
    let der = cert.der().to_vec();
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_no_client_auth()
        .with_single_cert(
            vec![CertificateDer::from(der.clone())],
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
        )
        .expect("the device's certificate");
    (config, der)
}

/// The UTC date (year, month, day) `secs` (Unix seconds) falls on.
fn civil_date(secs: u64) -> (i32, u8, u8) {
    // Civil date from days since the epoch (Howard Hinnant's algorithm).
    let z = i64::try_from(secs / 86_400).expect("a date in range") + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u8::try_from(doy - (153 * mp + 2) / 5 + 1).expect("a day");
    let month = u8::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).expect("a month");
    let year = i32::try_from(yoe + era * 400 + i64::from(month <= 2)).expect("a year");
    (year, month, day)
}

/// The test device key's answer to the device authentication `challenge` on a
/// connection whose TLS certificate is `peer`.
fn auth_answer(challenge: &CastMessage, peer: &[u8]) -> Option<CastMessage> {
    // DeviceAuthMessage { challenge (1) { sender_nonce (2) = 16 bytes, … } }
    let Payload::Binary(body) = &challenge.payload else {
        return None;
    };
    let nonce = body.get(4..4 + NONCE_LEN)?;
    let key = aws_lc_rs::signature::RsaKeyPair::from_pkcs8(TEST_DEVICE_KEY).expect("the test key");
    let mut signature = vec![0; key.public_modulus_len()];
    key.sign(
        &aws_lc_rs::signature::RSA_PKCS1_SHA256,
        &aws_lc_rs::rand::SystemRandom::new(),
        &[nonce, peer].concat(),
        &mut signature,
    )
    .expect("a signature");
    let response = AuthResponse {
        signature,
        device_certificate: TEST_DEVICE.to_vec(),
        intermediates: vec![TEST_INTERMEDIATE.to_vec()],
        sender_nonce: nonce.to_vec(),
        signature_algorithm: Some(SignatureAlgorithm::RsaPkcs1Sha256),
    };
    Some(response.to_message(&challenge.source))
}

fn accept(
    listener: &TcpListener,
    tls: &Arc<ServerConfig>,
    certificate: &Arc<[u8]>,
    shared: &Arc<Shared>,
) {
    let mut channels = Vec::new();
    while !shared.stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _)) => {
                shared.seen().connections += 1;
                let (tls, s) = (Arc::clone(tls), Arc::clone(shared));
                let certificate = Arc::clone(certificate);
                channels.push(thread::spawn(move || {
                    if let Err(e) = channel(stream, tls, certificate, &s) {
                        eprintln!("fake cast device: channel ended: {e}");
                    }
                }));
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => panic!("accepting on the fake device: {e}"),
        }
    }
    for c in channels {
        let _ = c.join();
    }
}

/// One sender's channel, and the app's player once it loads.
struct Channel {
    tls: StreamOwned<ServerConnection, TcpStream>,
    /// The device's TLS certificate (DER), which its authentication answer signs.
    certificate: Arc<[u8]>,
    /// Senders that connected, by their source ID.
    senders: BTreeSet<String>,
    launched: bool,
    player: Option<Player>,
    last_ping: Instant,
    last_status: Instant,
}

impl Channel {
    fn send(&mut self, to: &str, from: &str, ns: &str, body: &Value) -> io::Result<()> {
        let frame = CastMessage::utf8(from, to, ns, body.to_string()).to_frame();
        self.tls.write_all(&frame)?;
        self.tls.flush()
    }

    fn receiver_status(&self, request_id: u64, replaced: bool) -> Value {
        let applications = if replaced {
            json!([{ "appId": "233637DE", "displayName": "Someone else",
                     "sessionId": "other-session", "transportId": "web-9" }])
        } else if self.launched {
            json!([{ "appId": DEFAULT_MEDIA_RECEIVER, "displayName": "Default Media Receiver",
                     "sessionId": APP_SESSION, "transportId": TRANSPORT,
                     "namespaces": [{ "name": NS_MEDIA }], "statusText": "Ready To Cast" }])
        } else {
            json!([])
        };
        json!({ "type": "RECEIVER_STATUS", "requestId": request_id, "status": {
            "applications": applications,
            "volume": { "level": 0.5, "muted": false },
        }})
    }

    fn media_status(&self, request_id: u64) -> Value {
        let state = if self.player.as_ref().is_some_and(Player::playing) {
            "PLAYING"
        } else {
            "BUFFERING"
        };
        json!({ "type": "MEDIA_STATUS", "requestId": request_id, "status": [{
            "mediaSessionId": MEDIA_SESSION, "playbackRate": 1,
            "playerState": state, "currentTime": 0, "supportedMediaCommands": 0,
        }]})
    }

    /// Sends a status to every sender (destination `*`, request ID 0), as devices do
    /// when nobody asked.
    fn broadcast_status(&mut self, shared: &Shared) -> io::Result<()> {
        let replaced = shared.replaced.load(Ordering::Acquire);
        let status = self.receiver_status(0, replaced);
        self.send("*", RECEIVER_0, NS_RECEIVER, &status)?;
        if self.player.is_some() && !replaced {
            let media = self.media_status(0);
            self.send("*", TRANSPORT, NS_MEDIA, &media)?;
        }
        Ok(())
    }

    fn on_message(&mut self, msg: &CastMessage, shared: &Shared) -> io::Result<()> {
        if msg.namespace == auth::NS_DEVICE_AUTH {
            if let Some(answer) = auth_answer(msg, &self.certificate) {
                self.tls.write_all(&answer.to_frame())?;
                self.tls.flush()?;
            }
            return Ok(());
        }
        let Payload::Utf8(body) = &msg.payload else {
            return Ok(());
        };
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            return Ok(());
        };
        let kind = v["type"].as_str().unwrap_or("");
        let request = v["requestId"].as_u64().unwrap_or(0);
        let from = msg.source.clone();
        let me = msg.destination.clone();
        match (msg.namespace.as_str(), kind) {
            (NS_CONNECTION, "CONNECT") => {
                self.senders.insert(from);
            }
            (NS_CONNECTION, "CLOSE") => {
                if me == RECEIVER_0 {
                    self.senders.remove(&from);
                }
            }
            (NS_HEARTBEAT, "PING") => {
                shared.seen().pings += 1;
                self.send(&from, &me, NS_HEARTBEAT, &json!({ "type": "PONG" }))?;
            }
            (NS_HEARTBEAT, "PONG") => shared.seen().pongs += 1,
            (NS_RECEIVER, "GET_STATUS") => {
                let status = self.receiver_status(request, shared.replaced.load(Ordering::Acquire));
                self.send(&from, RECEIVER_0, NS_RECEIVER, &status)?;
            }
            (NS_RECEIVER, "LAUNCH") => {
                shared.seen().launches += 1;
                if v["appId"].as_str() == Some(DEFAULT_MEDIA_RECEIVER) {
                    self.launched = true;
                    let status = self.receiver_status(request, false);
                    self.send(&from, RECEIVER_0, NS_RECEIVER, &status)?;
                } else {
                    let error = json!({ "type": "LAUNCH_ERROR", "requestId": request,
                                        "reason": "NOT_FOUND" });
                    self.send(&from, RECEIVER_0, NS_RECEIVER, &error)?;
                }
            }
            (NS_RECEIVER, "STOP") => {
                shared.seen().stops += 1;
                self.launched = false;
                self.player = None;
                let status = self.receiver_status(request, false);
                self.send(&from, RECEIVER_0, NS_RECEIVER, &status)?;
            }
            (NS_MEDIA, "GET_STATUS") if me == TRANSPORT => {
                let status = self.media_status(request);
                self.send(&from, TRANSPORT, NS_MEDIA, &status)?;
            }
            (NS_MEDIA, "LOAD") if me == TRANSPORT && self.launched => {
                let url = v["media"]["contentId"].as_str().unwrap_or("").to_owned();
                {
                    let mut seen = shared.seen();
                    seen.loads += 1;
                    seen.url = Some(url.clone());
                }
                self.player = Some(Player::start(url));
                let status = self.media_status(request);
                self.send(&from, TRANSPORT, NS_MEDIA, &status)?;
            }
            _ => {}
        }
        Ok(())
    }
}

fn channel(
    stream: TcpStream,
    tls: Arc<ServerConfig>,
    certificate: Arc<[u8]>,
    shared: &Arc<Shared>,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(100)))?;
    let conn = ServerConnection::new(tls).map_err(io::Error::other)?;
    let mut ch = Channel {
        tls: StreamOwned::new(conn, stream),
        certificate,
        senders: BTreeSet::new(),
        launched: false,
        player: None,
        last_ping: Instant::now(),
        last_status: Instant::now(),
    };
    let mut reader = FrameReader::new();
    let mut buf = [0u8; 16 * 1024];
    let mut was_playing = false;
    let mut was_replaced = false;
    loop {
        if shared.stop.load(Ordering::Acquire) {
            return Ok(());
        }
        if shared.off.load(Ordering::Acquire) {
            // Gone: hold the socket open and say nothing, as a TV that lost power does
            // until the sender gives up. Its player stops fetching.
            ch.player = None;
            thread::sleep(Duration::from_millis(50));
            continue;
        }
        match ch.tls.read(&mut buf) {
            Ok(0) => return Ok(()),
            Ok(n) => reader.push(&buf[..n]),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(e),
        }
        while let Some(msg) = reader.next_message().map_err(io::Error::other)? {
            ch.on_message(&msg, shared)?;
        }
        if let Some(player) = &ch.player {
            let mut seen = shared.seen();
            let got = player.seen();
            seen.playlists = got.playlists;
            seen.inits = got.inits;
            seen.segments = got.segments;
            seen.bytes = got.bytes;
            seen.fetch_errors.clone_from(&got.fetch_errors);
            seen.playing = player.playing();
        }
        // Status goes out when the player starts playing, when someone else casts, and
        // on the device's timer.
        let playing = ch.player.as_ref().is_some_and(Player::playing);
        let replaced = shared.replaced.load(Ordering::Acquire);
        let due = shared
            .behaviour
            .status_every
            .is_some_and(|every| ch.last_status.elapsed() >= every);
        if (playing && !was_playing) || (replaced && !was_replaced) || (due && ch.launched) {
            if replaced {
                ch.player = None;
                ch.launched = false;
            }
            ch.broadcast_status(shared)?;
            ch.last_status = Instant::now();
        }
        was_playing = playing;
        was_replaced = replaced;
        if ch.last_ping.elapsed() >= PING_EVERY {
            ch.last_ping = Instant::now();
            let senders: Vec<String> = ch.senders.iter().cloned().collect();
            for s in senders {
                ch.send(&s, RECEIVER_0, NS_HEARTBEAT, &json!({ "type": "PING" }))?;
            }
        }
    }
}

// ---------------------------------------------------------------------------------------
// Playback

#[derive(Clone, Debug, Default)]
struct Fetched {
    playlists: usize,
    inits: usize,
    segments: usize,
    bytes: u64,
    fetch_errors: Vec<String>,
}

/// The receiver app's player: reads the live playlist about once a second and fetches
/// what it lists, until dropped.
struct Player {
    fetched: Arc<Mutex<Fetched>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Player {
    fn start(url: String) -> Self {
        let fetched = Arc::new(Mutex::new(Fetched::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (f, s) = (Arc::clone(&fetched), Arc::clone(&stop));
        let thread = thread::Builder::new()
            .name("fake-cast-player".into())
            .spawn(move || play(&url, &f, &s))
            .expect("the player thread");
        Self {
            fetched,
            stop,
            thread: Some(thread),
        }
    }

    fn seen(&self) -> Fetched {
        self.fetched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn playing(&self) -> bool {
        let f = self.seen();
        f.inits > 0 && f.segments >= PLAY_AFTER
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn play(url: &str, fetched: &Mutex<Fetched>, stop: &AtomicBool) {
    let Some((authority, playlist_path)) = split_url(url) else {
        fetched
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .fetch_errors
            .push(format!("{url}: not an http:// URL"));
        return;
    };
    let base = playlist_path
        .rfind('/')
        .map_or("/", |i| &playlist_path[..=i])
        .to_owned();
    let mut done: BTreeSet<String> = BTreeSet::new();
    let record = |path: &str, result: Result<Vec<u8>, String>| -> Option<Vec<u8>> {
        let mut f = fetched.lock().unwrap_or_else(PoisonError::into_inner);
        match result {
            Ok(body) => {
                f.bytes += body.len() as u64;
                Some(body)
            }
            Err(why) => {
                f.fetch_errors.push(format!("{path}: {why}"));
                None
            }
        }
    };
    while !stop.load(Ordering::Acquire) {
        let started = Instant::now();
        if let Some(body) = record(&playlist_path, get(&authority, &playlist_path)) {
            fetched
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .playlists += 1;
            let text = String::from_utf8_lossy(&body).into_owned();
            for uri in playlist_uris(&text) {
                if done.contains(&uri) {
                    continue;
                }
                let path = if uri.starts_with('/') {
                    uri.clone()
                } else {
                    format!("{base}{uri}")
                };
                if record(&path, get(&authority, &path)).is_some() {
                    let mut f = fetched.lock().unwrap_or_else(PoisonError::into_inner);
                    if uri.ends_with(".mp4") {
                        f.inits += 1;
                    } else {
                        f.segments += 1;
                    }
                    done.insert(uri);
                }
            }
        }
        let wait = POLL_EVERY.saturating_sub(started.elapsed());
        let until = Instant::now() + wait;
        while Instant::now() < until && !stop.load(Ordering::Acquire) {
            thread::sleep(Duration::from_millis(20));
        }
    }
}

/// The init segment (`EXT-X-MAP`'s URI) and the media segments a playlist lists.
fn playlist_uris(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("#EXT-X-MAP:")
            && let Some(start) = rest.find("URI=\"")
        {
            let rest = &rest[start + 5..];
            if let Some(end) = rest.find('"') {
                out.push(rest[..end].to_owned());
            }
        } else if !line.is_empty() && !line.starts_with('#') {
            out.push(line.to_owned());
        }
    }
    out
}

/// `http://host:port/path` as `("host:port", "/path")`.
fn split_url(url: &str) -> Option<(String, String)> {
    let rest = url.strip_prefix("http://")?;
    let slash = rest.find('/')?;
    Some((rest[..slash].to_owned(), rest[slash..].to_owned()))
}

/// One `GET` over a fresh connection: the body, or why not.
fn get(authority: &str, path: &str) -> Result<Vec<u8>, String> {
    let addr: SocketAddrV4 = authority
        .parse()
        .map_err(|e| format!("bad address {authority}: {e}"))?;
    let mut stream = TcpStream::connect_timeout(&addr.into(), Duration::from_secs(5))
        .map_err(|e| format!("connect: {e}"))?;
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    let request = format!(
        "GET {path} HTTP/1.1\r\nHost: {authority}\r\nOrigin: https://www.gstatic.com\r\n\
         Connection: close\r\n\r\n"
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|e| format!("write: {e}"))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    let (head_end, length) = loop {
        let n = stream.read(&mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            return Err("closed before the head".into());
        }
        raw.extend_from_slice(&buf[..n]);
        if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..i]).into_owned();
            let status = head.split_whitespace().nth(1).unwrap_or("");
            if status != "200" {
                return Err(format!("status {status}"));
            }
            if !head
                .to_ascii_lowercase()
                .contains("access-control-allow-origin: *")
            {
                return Err("no CORS header".into());
            }
            let length = head.lines().find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.eq_ignore_ascii_case("content-length")
                    .then(|| v.trim().parse::<usize>().ok())
                    .flatten()
            });
            break (i + 4, length);
        }
    };
    loop {
        if length.is_some_and(|l| raw.len() - head_end >= l) {
            break;
        }
        let n = stream.read(&mut buf).map_err(|e| format!("read: {e}"))?;
        if n == 0 {
            if length.is_some() {
                return Err("closed before the body ended".into());
            }
            break;
        }
        raw.extend_from_slice(&buf[..n]);
    }
    let end = length.map_or(raw.len(), |l| head_end + l);
    Ok(raw[head_end..end].to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_parses_as_the_device() {
        let device = Behaviour::chatty("Living Room");
        let answer = mdns_answer(&device, 41_000, Ipv4Addr::new(10, 0, 0, 7));
        let found = jstream_cast::dnssd::parse_answer(
            &answer,
            SocketAddrV4::new(Ipv4Addr::new(10, 0, 0, 7), MDNS_PORT),
        )
        .expect("a valid answer");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, device.id);
        assert_eq!(found[0].name, "Living Room");
        assert_eq!(found[0].addr, "10.0.0.7:41000".parse().unwrap());
    }

    #[test]
    fn a_playlist_lists_its_init_and_segments() {
        let text = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-MAP:URI=\"init.mp4\"\n\
                    #EXTINF:2.0,\nseg3.m4s\n#EXTINF:2.0,\nseg4.m4s\n";
        assert_eq!(playlist_uris(text), ["init.mp4", "seg3.m4s", "seg4.m4s"]);
    }
}
