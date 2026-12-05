use super::*;
use jstream_jtunnel::wire::{AudioHeader, FrameOut};
use std::net::Ipv6Addr;
use std::sync::mpsc::{Receiver as Rx, Sender as Tx, channel};

/// The media clock: time since the test started.
struct Clock(Instant);

impl MediaClock for Clock {
    fn timebase(&self) -> Timebase {
        Timebase::NANOS
    }

    fn now(&self) -> MediaTime {
        MediaTime::new(
            i64::try_from(self.0.elapsed().as_nanos()).unwrap_or(i64::MAX),
            Timebase::NANOS,
        )
    }
}

/// A media clock that moves only when a test moves it, so a stream's arrivals and
/// playout follow the test's schedule however slowly the runner runs its threads.
struct StepClock(AtomicU64);

impl StepClock {
    /// A clock at 1 s, clear of the clamp at the media clock's start.
    fn new() -> Arc<Self> {
        Arc::new(Self(AtomicU64::new(1_000_000_000)))
    }

    fn set_ns(&self, ns: u64) {
        self.0.store(ns, Ordering::Release);
    }

    fn ns(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}

impl MediaClock for StepClock {
    fn timebase(&self) -> Timebase {
        Timebase::NANOS
    }

    fn now(&self) -> MediaTime {
        MediaTime::new(
            i64::try_from(self.ns()).unwrap_or(i64::MAX),
            Timebase::NANOS,
        )
    }
}

fn v4(a: u8, b: u8, c: u8, d: u8) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(a, b, c, d))
}

#[test]
fn only_loopback_private_and_link_local_addresses_are_lan() {
    for ip in [
        v4(127, 0, 0, 1),
        v4(10, 1, 2, 3),
        v4(172, 16, 0, 1),
        v4(172, 31, 255, 255),
        v4(192, 168, 1, 20),
        v4(169, 254, 7, 7),
        IpAddr::V6(Ipv6Addr::LOCALHOST),
        IpAddr::V6(Ipv4Addr::new(192, 168, 0, 9).to_ipv6_mapped()),
    ] {
        assert!(is_lan(ip), "{ip}");
    }
    for ip in [
        v4(8, 8, 8, 8),
        v4(172, 32, 0, 1),
        v4(100, 64, 0, 1),
        v4(224, 0, 0, 251),
        v4(0, 0, 0, 0),
        "fe80::1".parse().expect("an address"),
        "2001:db8::1".parse().expect("an address"),
        IpAddr::V6(Ipv4Addr::new(8, 8, 4, 4).to_ipv6_mapped()),
    ] {
        assert!(!is_lan(ip), "{ip}");
    }
}

#[test]
fn an_accepted_sender_is_a_named_lan_address() {
    let sender: AcceptedSender = "Bitwig 2@192.168.1.5:9000".parse().expect("accepted");
    assert_eq!(sender.name(), "Bitwig 2");
    assert_eq!(
        sender.addr(),
        "192.168.1.5:9000".parse().expect("an address")
    );
    // The last `@` splits, so a name may hold one.
    let at: AcceptedSender = "a@b@127.0.0.1:1".parse().expect("accepted");
    assert_eq!(at.name(), "a@b");
    for bad in [
        "Bitwig@8.8.8.8:9000",
        "Bitwig@192.168.1.5:0",
        "@192.168.1.5:9000",
        "Bitwig 192.168.1.5:9000",
        "Bitwig@192.168.1.5",
        "a\nb@192.168.1.5:9000",
        // White space at either end: a source's `sender` is trimmed (review N6).
        " Bitwig@192.168.1.5:9000",
        "Bitwig @192.168.1.5:9000",
        // The socket is IPv4 (review N1).
        "Bitwig@[::1]:9000",
        "Bitwig@[fe80::1]:9000",
        &format!("{}@192.168.1.5:9000", "x".repeat(32)),
    ] {
        assert!(bad.parse::<AcceptedSender>().is_err(), "{bad:?}");
    }
    // An IPv4 address mapped into IPv6 is taken as itself.
    let mapped: AcceptedSender = "Bitwig@[::ffff:192.168.1.5]:9000"
        .parse()
        .expect("accepted");
    assert_eq!(
        mapped.addr(),
        "192.168.1.5:9000".parse().expect("an address")
    );
}

#[test]
fn a_setup_names_each_sender_once_and_at_most_the_limit() {
    let one = |name: &str, port: u16| {
        AcceptedSender::new(name, SocketAddr::new(v4(127, 0, 0, 1), port)).expect("a sender")
    };
    assert!(JtunnelSetup::new(vec![one("a", 1), one("b", 2)]).is_ok());
    assert!(JtunnelSetup::new(vec![one("a", 1), one("a", 2)]).is_err());
    // Two names at one address and port: datagrams couldn't tell them apart (review N2).
    assert!(JtunnelSetup::new(vec![one("a", 1), one("b", 1)]).is_err());
    let many = (0..=MAX_SENDERS)
        .map(|n| one(&format!("s{n}"), u16::try_from(n + 1).expect("a port")))
        .collect();
    assert!(JtunnelSetup::new(many).is_err());
}

/// What an input handler was given.
enum Got {
    Packet {
        samples: Vec<f32>,
        position: u64,
        time: Option<MediaTime>,
        silent: bool,
    },
    Error,
}

struct Collect(Tx<Got>);

impl AudioInputHandler for Collect {
    fn on_packet(&mut self, packet: &AudioPacket<'_>) {
        let _ = self.0.send(Got::Packet {
            samples: packet.samples.to_vec(),
            position: packet.device_position,
            time: packet.time,
            silent: packet.flags.silent,
        });
    }

    fn on_error(&mut self, _: &PlatformError) {
        let _ = self.0.send(Got::Error);
    }
}

/// 24-bit PCM for `frames` stereo frames, every sample at `value` (of 2^23 - 1).
fn pcm(frames: usize, value: i32) -> Vec<u8> {
    let bytes = value.to_le_bytes();
    (0..frames * 2)
        .flat_map(|_| [bytes[0], bytes[1], bytes[2]])
        .collect()
}

/// A fake JTunnel sender on loopback.
struct FakeSender {
    socket: UdpSocket,
}

impl FakeSender {
    fn new() -> Self {
        let socket = UdpSocket::bind("127.0.0.1:0").expect("a socket");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .expect("a timeout");
        Self { socket }
    }

    fn addr(&self) -> SocketAddr {
        self.socket.local_addr().expect("an address")
    }

    /// The next packet a receiver sends, and where from.
    fn next(&self) -> (Vec<u8>, SocketAddr) {
        let mut buf = [0; 128];
        let (n, from) = self.socket.recv_from(&mut buf).expect("a packet");
        (buf[..n].to_vec(), from)
    }

    /// Sends frame `seq` of a 48 kHz PCM stream, 96 samples at `value`, to `to`.
    fn send(&self, to: SocketAddr, rate: u32, seq: u32, value: i32) {
        let audio = pcm(96, value);
        let header = AudioHeader {
            stream_id: 7,
            seq,
            sample_rate: rate,
            codec: Codec::Pcm24,
            frame_samples: 96,
        };
        let frames = [FrameOut {
            events: &[],
            audio: &audio,
        }];
        let mut out = [0; wire::MAX_PACKET_BYTES];
        let n = wire::write_audio(&mut out, &header, &frames).expect("a packet");
        self.socket.send_to(&out[..n], to).expect("sent");
    }
}

/// Waits until the receiver has taken everything `sender` sent it so far: it reads one
/// datagram at a time, in order, so once a datagram it counts as malformed is counted,
/// those before it were taken, each stamped with the media clock as it was then.
fn taken(receiver: &Receiver, sender: &FakeSender, to: SocketAddr) {
    let before = receiver.stats().malformed;
    sender.socket.send_to(b"sync", to).expect("sent");
    assert!(
        eventually(|| receiver.stats().malformed > before),
        "the receiver took what was sent"
    );
}

/// Waits until the receiver's thread has taken the open input for sender `index`.
fn recording(receiver: &Receiver, index: usize) {
    assert!(
        eventually(|| receiver.senders[index]
            .seen
            .recording
            .load(Ordering::Relaxed)),
        "the input is open on the thread"
    );
}

fn setup(name: &str, sender: &FakeSender) -> JtunnelSetup {
    let mut setup = JtunnelSetup::new(vec![
        AcceptedSender::new(name, sender.addr()).expect("accepted"),
    ])
    .expect("a setup");
    setup.bind = "127.0.0.1:0".parse().expect("an address");
    // Tests ask no network for senders; the discovery test names its own responder.
    setup.discover = None;
    setup
}

/// An mDNS answer naming the JTunnel sender `name` on `port`, as one SRV record (all
/// `parse_announcements` needs); a `ttl` of 0 is its goodbye.
fn answer(name: &str, port: u16, ttl: u32) -> Vec<u8> {
    let mut m = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
    m.push(u8::try_from(name.len()).expect("a short name"));
    m.extend_from_slice(name.as_bytes());
    for label in dnssd::SERVICE.split('.') {
        m.push(u8::try_from(label.len()).expect("a label"));
        m.extend_from_slice(label.as_bytes());
    }
    m.push(0);
    m.extend_from_slice(&33_u16.to_be_bytes()); // SRV
    m.extend_from_slice(&0x8001_u16.to_be_bytes()); // IN, cache flush
    m.extend_from_slice(&ttl.to_be_bytes());
    let host = b"\x07jtunnel\x05local\x00";
    m.extend_from_slice(&u16::try_from(6 + host.len()).expect("short").to_be_bytes());
    m.extend_from_slice(&[0, 0, 0, 0]);
    m.extend_from_slice(&port.to_be_bytes());
    m.extend_from_slice(host);
    m
}

/// A port no socket holds now, for a test's mDNS group.
fn free_port() -> u16 {
    UdpSocket::bind("127.0.0.1:0")
        .and_then(|s| s.local_addr())
        .expect("a port")
        .port()
}

/// The mDNS listener shares its port, as the system's own responder holds
/// 5353 beside it, and two receivers on one machine can both listen.
#[test]
fn the_mdns_listener_shares_its_port() {
    let group = SocketAddrV4::new(Ipv4Addr::new(239, 255, 77, 11), free_port());
    let first = mdns_listener(group).expect("a listener");
    let second = mdns_listener(group).expect("a second listener on the same port");
    assert_eq!(
        first.local_addr().expect("bound").port(),
        second.local_addr().expect("bound").port()
    );
}

/// JTunnel answers a query, and announces, to the mDNS group rather than to
/// the asker, so a receiver that discovers on a group lists what arrives on the group's
/// port from a LAN address's mDNS port, and drops the rest uncounted. Linux only: the
/// answer comes from 127.0.0.2 at the group's port, which only Linux sets up.
#[cfg(target_os = "linux")]
#[test]
fn senders_announced_on_the_group_are_listed() {
    use socket2::{Domain, Protocol, Socket, Type};
    let sender = FakeSender::new();
    let port = free_port();
    let mut setup = setup("Bitwig", &sender);
    setup.discover = Some(SocketAddr::new(v4(239, 255, 77, 12), port));
    let receiver = Receiver::start(
        &setup,
        Arc::new(Clock(Instant::now())),
        None,
        LiveData::new(),
        None,
    )
    .expect("a receiver");
    // A responder elsewhere on the LAN: its own address, the group's port.
    let responder = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP)).expect("a socket");
    responder.set_reuse_address(true).expect("reuse");
    responder.set_reuse_port(true).expect("reuse");
    responder
        .bind(&SocketAddr::new(v4(127, 0, 0, 2), port).into())
        .expect("bound beside the listener");
    let responder: UdpSocket = responder.into();
    let to = SocketAddr::new(v4(127, 0, 0, 1), port);
    responder
        .send_to(&answer("Bitwig", sender.addr().port(), 30), to)
        .expect("sent");
    assert!(
        eventually(|| receiver.heard().len() == 1),
        "listed from the group's port"
    );
    let heard = receiver.heard();
    assert_eq!(heard[0].remote_name, "Bitwig");
    assert_eq!(
        heard[0].address,
        SocketAddr::new(v4(127, 0, 0, 2), sender.addr().port()).to_string()
    );
    // From another port it is someone's query or stray traffic: not listed, not counted.
    let stray = UdpSocket::bind("127.0.0.3:0").expect("a socket");
    stray.send_to(&answer("Stray", 9000, 30), to).expect("sent");
    stray.send_to(&[0, 0, 0x84, 0], to).expect("sent");
    thread::sleep(Duration::from_millis(100));
    assert_eq!(receiver.heard().len(), 1);
    assert_eq!(receiver.stats().malformed, 0);
    assert_eq!(receiver.stats().unaccepted, 0);
    // Its goodbye on the group takes it off.
    responder
        .send_to(&answer("Bitwig", sender.addr().port(), 0), to)
        .expect("sent");
    assert!(eventually(|| receiver.heard().is_empty()));
}

/// The receiver asks for senders from its own socket (a legacy unicast
/// query), lists those that answer with whether they are accepted, drops one on its
/// goodbye, says when the list changed, and keeps the list bounded.
#[test]
fn senders_that_answer_the_query_are_listed_and_trusted_with_nothing() {
    let sender = FakeSender::new();
    let responder = FakeSender::new();
    let mut setup = setup("Bitwig", &sender);
    setup.discover = Some(responder.addr());
    let (changed, heard) = sync_channel(1);
    let receiver = Receiver::start(
        &setup,
        Arc::new(Clock(Instant::now())),
        None,
        LiveData::new(),
        Some(changed),
    )
    .expect("a receiver");
    // The first query goes out at once, from the receive socket.
    let (query, from) = responder.next();
    assert_eq!(from, receiver.local_addr());
    assert_eq!(
        dnssd::parse_announcements(&query),
        Ok(Vec::new()),
        "a query, not an answer"
    );
    let send = |datagram: &[u8]| {
        responder
            .socket
            .send_to(datagram, receiver.local_addr())
            .expect("sent");
    };
    // The accepted sender announces the port it sends from; another isn't accepted.
    send(&answer("Bitwig", sender.addr().port(), 30));
    send(&answer("Laptop", 9000, 30));
    assert!(
        heard.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the list changed"
    );
    assert!(eventually(|| receiver.heard().len() == 2));
    let heard_now = receiver.heard();
    assert_eq!(heard_now[0].remote_name, "Bitwig");
    assert_eq!(heard_now[0].address, sender.addr().to_string());
    assert!(heard_now[0].accepted);
    assert_eq!(heard_now[1].remote_name, "Laptop");
    assert_eq!(heard_now[1].address, "127.0.0.1:9000");
    assert!(!heard_now[1].accepted, "listed, never subscribed to");
    // The goodbye takes it off; a broken answer is counted.
    send(&answer("Laptop", 9000, 0));
    send(&[0, 0, 0x84, 0, 0, 0, 0, 1]);
    assert!(eventually(|| receiver.heard().len() == 1));
    assert!(eventually(|| receiver.stats().malformed == 1));
    assert_eq!(
        receiver.stats().unaccepted,
        0,
        "answers are not unaccepted datagrams"
    );
    // An answer longer than a JTunnel packet is read whole, not malformed (review N2).
    let mut long = answer("Long", 9100, 30);
    long.resize(wire::MAX_PACKET_BYTES + 200, 0);
    let malformed = receiver.stats().malformed;
    send(&long);
    assert!(eventually(|| receiver
        .heard()
        .iter()
        .any(|s| s.remote_name == "Long")));
    assert_eq!(receiver.stats().malformed, malformed);
    // Many names from one host list only as many as one host may have (review N3).
    for n in 0..MAX_LISTED_PER_HOST + 10 {
        send(&answer(
            &format!("s{n}"),
            1000 + u16::try_from(n).expect("a port"),
            30,
        ));
    }
    assert!(eventually(|| receiver.heard().len() == MAX_LISTED_PER_HOST));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(receiver.heard().len(), MAX_LISTED_PER_HOST);
    // Many hosts together fill the list only to its bound. Linux answers from any 127/8
    // address; elsewhere only 127.0.0.1 is set up.
    #[cfg(target_os = "linux")]
    {
        let port = responder.addr().port();
        for host in 2..=u8::try_from(MAX_LISTED / MAX_LISTED_PER_HOST + 2).expect("few") {
            let from = UdpSocket::bind((Ipv4Addr::new(127, 0, 0, host), port)).expect("a host");
            for n in 0..MAX_LISTED_PER_HOST {
                let name = format!("h{host}s{n}");
                let datagram = answer(&name, 2000 + u16::try_from(n).expect("a port"), 30);
                from.send_to(&datagram, receiver.local_addr())
                    .expect("sent");
            }
        }
        assert!(eventually(|| receiver.heard().len() == MAX_LISTED));
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(receiver.heard().len(), MAX_LISTED);
    }
}

fn start(setup: &JtunnelSetup) -> Receiver {
    Receiver::start(
        setup,
        Arc::new(Clock(Instant::now())),
        None,
        LiveData::new(),
        None,
    )
    .expect("a receiver")
}

/// Waits up to 5 s for `check`.
fn eventually(mut check: impl FnMut() -> bool) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if check() {
            return true;
        }
        thread::sleep(Duration::from_millis(2));
    }
    false
}

fn packets(rx: &Rx<Got>, want: usize) -> Vec<(Vec<f32>, u64, Option<MediaTime>, bool)> {
    let mut got = Vec::new();
    while got.len() < want {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Got::Packet {
                samples,
                position,
                time,
                silent,
            }) => got.push((samples, position, time, silent)),
            Ok(Got::Error) => panic!("the input failed"),
            Err(err) => panic!("only {} packets: {err}", got.len()),
        }
    }
    got
}

#[test]
fn a_sender_is_subscribed_to_by_name_and_its_frames_play_in_order() {
    let sender = FakeSender::new();
    // The media clock steps with the frames sent, 2 ms each, so none is late or
    // concealed however the runner schedules this test and the receiver (#1853).
    let clock = StepClock::new();
    let start_ns = clock.ns();
    let receiver = Receiver::start(
        &setup("Studio", &sender),
        Arc::clone(&clock) as Arc<dyn MediaClock>,
        None,
        LiveData::new(),
        None,
    )
    .expect("a receiver");
    // The receiver subscribes by name, and keeps doing so.
    let (subscribe, to) = sender.next();
    assert_eq!(
        wire::parse(&subscribe),
        Ok(Packet::Subscribe { name: b"Studio" })
    );
    assert_eq!(to, receiver.local_addr());
    let (again, _) = sender.next();
    assert_eq!(again, subscribe, "a keepalive every half second");

    // Not heard from yet: the source is unavailable.
    assert!(receiver.input_format("Studio").is_err());
    assert!(receiver.input_format("Other").is_err(), "not accepted");
    sender.send(to, 48_000, 0, 1 << 22);
    assert!(eventually(|| receiver.input_format("Studio").is_ok()));
    let format = receiver.input_format("Studio").expect("a format");
    assert_eq!(format.sample_rate(), 48_000);
    assert_eq!(format.layout(), ChannelLayout::Stereo);

    let (tx, rx) = channel();
    let stream = receiver
        .open("Studio", 10, Box::new(Collect(tx)))
        .expect("an input");
    assert_eq!(stream.format(), format);
    recording(&receiver, 0);
    const FRAME_NS: u64 = 2_000_000;
    for seq in 1..=20 {
        clock.set_ns(start_ns + u64::from(seq) * FRAME_NS);
        sender.send(to, 48_000, seq, 1 << 22);
        taken(&receiver, &sender, to);
    }
    // Past the last frame's turn, so every frame sent plays.
    clock.set_ns(start_ns + 40 * FRAME_NS);
    let got = packets(&rx, 10);
    // Each frame's position follows the last, and its time never goes back.
    for pair in got.windows(2) {
        assert_eq!(pair[1].1, pair[0].1 + 96);
        assert!(pair[1].2 >= pair[0].2);
    }
    // Every frame arrived on time: none of the first ten is concealed.
    assert!(got.iter().all(|p| !p.3), "each frame arrived in its turn");
    let heard = &got[0];
    assert_eq!(heard.0.len(), 192);
    assert!(
        heard.0.iter().all(|&s| (s - 0.5).abs() < 1e-3),
        "half scale"
    );
    assert!(receiver.stats().played >= 10);

    // Dropping the stream stops the input; dropping the receiver says bye.
    drop(stream);
    drop(receiver);
    let mut bye = false;
    for _ in 0..8 {
        if wire::parse(&sender.next().0) == Ok(Packet::Bye) {
            bye = true;
            break;
        }
    }
    assert!(bye, "a bye on stopping");
}

/// With no address named, the receiver binds the interface that routes to its senders,
/// not every interface: a sender on loopback is received on loopback alone, and the
/// subscribe goes out from there.
#[test]
fn with_no_address_named_the_route_to_the_senders_is_bound() {
    let sender = FakeSender::new();
    let mut setup = setup("Studio", &sender);
    setup.bind = JtunnelSetup::new(Vec::new()).expect("a setup").bind;
    assert!(setup.bind.ip().is_unspecified(), "the default names none");
    let receiver = start(&setup);
    assert_eq!(receiver.local_addr().ip(), Ipv4Addr::LOCALHOST);
    let (subscribe, from) = sender.next();
    assert_eq!(
        wire::parse(&subscribe),
        Ok(Packet::Subscribe { name: b"Studio" })
    );
    assert_eq!(from, receiver.local_addr());
}

#[test]
fn datagrams_from_other_addresses_or_not_jtunnel_are_dropped_and_counted() {
    let sender = FakeSender::new();
    let receiver = start(&setup("Studio", &sender));
    let (_, to) = sender.next();
    // Another LAN address the receiver never subscribed to.
    let stranger = FakeSender::new();
    stranger.send(to, 48_000, 0, 1);
    // The accepted sender, but not a JTunnel packet, and a receiver's packet.
    sender.socket.send_to(b"hello", to).expect("sent");
    let mut out = [0; 64];
    let n = wire::write_subscribe(&mut out, b"x").expect("a packet");
    sender.socket.send_to(&out[..n], to).expect("sent");
    // Longer than any packet: counted, not parsed cut short (review N5).
    let long = vec![0_u8; wire::MAX_PACKET_BYTES + 1];
    sender.socket.send_to(&long, to).expect("sent");
    assert!(eventually(|| {
        let stats = receiver.stats();
        stats.unaccepted == 1 && stats.malformed == 3
    }));
    assert!(
        receiver.input_format("Studio").is_err(),
        "nothing accepted arrived"
    );
}

#[test]
fn a_rate_change_fails_the_input_so_it_reopens() {
    let sender = FakeSender::new();
    let receiver = start(&setup("Studio", &sender));
    let (_, to) = sender.next();
    sender.send(to, 48_000, 0, 0);
    assert!(eventually(|| receiver.input_format("Studio").is_ok()));
    let (tx, rx) = channel();
    let _stream = receiver
        .open("Studio", 10, Box::new(Collect(tx)))
        .expect("an input");
    sender.send(to, 44_100, 0, 0);
    let failed =
        (0..50).any(|_| matches!(rx.recv_timeout(Duration::from_millis(100)), Ok(Got::Error)));
    assert!(failed, "the input reports the change");
    assert_eq!(
        receiver
            .input_format("Studio")
            .expect("a format")
            .sample_rate(),
        44_100
    );
}

/// Review N3: one source records a sender at a time, so a second is refused rather than
/// take it over (and be taken over back on its own reopen); and a source whose receiver
/// stops is told so, rather than keep recording silence.
#[test]
fn a_second_input_is_refused_and_a_stopped_one_told_why() {
    let sender = FakeSender::new();
    let receiver = start(&setup("Studio", &sender));
    let (_, to) = sender.next();
    sender.send(to, 48_000, 0, 0);
    assert!(eventually(|| receiver.input_format("Studio").is_ok()));
    let (first_tx, first) = channel();
    let opened = receiver
        .open("Studio", 10, Box::new(Collect(first_tx)))
        .expect("an input");
    let (second_tx, _second) = channel();
    let refused = receiver.open("Studio", 10, Box::new(Collect(second_tx)));
    assert!(
        refused.is_err_and(|err| err.contains("another source")),
        "a second source for the sender is unavailable"
    );
    // Once the first closes, the sender is free.
    drop(opened);
    let (third_tx, third) = channel();
    let _third = receiver
        .open("Studio", 10, Box::new(Collect(third_tx)))
        .expect("the sender is free again");
    let failed = |rx: &Rx<Got>| {
        (0..50).any(|_| matches!(rx.recv_timeout(Duration::from_millis(100)), Ok(Got::Error)))
    };
    assert!(
        !matches!(first.try_recv(), Ok(Got::Error)),
        "a closed input isn't failed"
    );
    drop(receiver);
    assert!(failed(&third), "the stopped receiver's input reports it");
}

/// An Opus stream, JTunnel's default, plays its audio and feeds its MIDI, each
/// frame decoded once though every packet carries the one before it again.
#[test]
fn an_opus_stream_plays_and_feeds_its_midi() {
    use rusty_opus::{Application, OpusEncoder};
    const N: usize = wire::OPUS_FRAME_SAMPLES as usize;
    let sender = FakeSender::new();
    let midi = Arc::new(MidiInputs::new());
    // The media clock steps with the frames sent, so a stalled runner thread can't make
    // a frame late and drop it, events and all (#1853).
    let clock = StepClock::new();
    let start_ns = clock.ns();
    let receiver = Receiver::start(
        &setup("Studio", &sender),
        Arc::clone(&clock) as Arc<dyn MediaClock>,
        Some(Arc::clone(&midi)),
        LiveData::new(),
        None,
    )
    .expect("a receiver");
    let (_, to) = sender.next();
    let mut encoder = OpusEncoder::new(48_000, 2, Application::Audio).expect("an encoder");
    // A controller, not a note: a held note is let go once the sender falls silent,
    // which may be before the check below.
    let cc: &[u8] = &[0xB0, 20, 77];
    // Coded before any is sent, and sent on JTunnel's own 5 ms schedule on the stepped
    // clock: each frame arrives in its turn, as from a sender keeping time.
    let coded: Vec<Vec<u8>> = (0..200)
        .map(|f| {
            let pcm: Vec<f32> = (0..N)
                .flat_map(|i| {
                    let t = (f * N + i) as f32 / 48_000.0;
                    let v = 0.5 * (std::f32::consts::TAU * 1_000.0 * t).sin();
                    [v, v]
                })
                .collect();
            let mut packet = vec![0_u8; 1_000];
            let n = encoder.encode(&pcm, N, &mut packet).expect("encoded");
            packet.truncate(n);
            packet
        })
        .collect();
    // Well into the stream, once the decoder and the clock estimate have settled.
    const EVENT_AT: u32 = 100;
    let (tx, rx) = channel();
    let mut stream = None;
    const FRAME_NS: u64 = 5_000_000;
    for seq in 0..200_u32 {
        let header = AudioHeader {
            stream_id: 9,
            seq,
            sample_rate: 48_000,
            codec: Codec::Opus,
            frame_samples: wire::OPUS_FRAME_SAMPLES,
        };
        let events = [(5_u16, cc)];
        let i = seq as usize;
        let mut frames = vec![FrameOut {
            events: if seq == EVENT_AT { &events } else { &[] },
            audio: &coded[i],
        }];
        if i > 0 {
            frames.push(FrameOut {
                events: if seq == EVENT_AT + 1 { &events } else { &[] },
                audio: &coded[i - 1],
            });
        }
        clock.set_ns(start_ns + u64::from(seq) * FRAME_NS);
        let mut out = [0; wire::MAX_PACKET_BYTES];
        let n = wire::write_audio(&mut out, &header, &frames).expect("a packet");
        sender.socket.send_to(&out[..n], to).expect("sent");
        taken(&receiver, &sender, to);
        if stream.is_none() && receiver.input_format("Studio").is_ok() {
            stream = Some(
                receiver
                    .open("Studio", 10, Box::new(Collect(tx.clone())))
                    .expect("opened"),
            );
            recording(&receiver, 0);
        }
    }
    assert!(
        stream.is_some(),
        "the Opus stream's format is known once heard"
    );
    let format = receiver.input_format("Studio").expect("a format");
    assert_eq!(format.sample_rate(), 48_000);
    // Past the last frame's turn, so every frame sent plays; concealed frames follow it,
    // so it reads up to the last one sent.
    clock.set_ns(start_ns + 220 * FRAME_NS);
    let last = 199 * N as u64;
    let mut peak = 0.0_f32;
    loop {
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Got::Packet {
                samples,
                position,
                silent,
                ..
            }) => {
                assert!(!silent, "frame at {position} arrived in its turn");
                peak = samples.iter().fold(peak, |p, v| p.max(v.abs()));
                if position >= last {
                    break;
                }
            }
            Ok(Got::Error) => panic!("the input failed"),
            Err(err) => panic!("the last frame never played: {err}"),
        }
    }
    assert!(
        (0.3..0.7).contains(&peak),
        "the half-scale sine plays at about half scale: {peak}"
    );
    // The controller came twice (the frame and its redundant copy) and is drawn once.
    assert!(eventually(|| midi.drawn("Studio").controller(0, 20) == 77));
    assert_eq!(receiver.stats().midi, 1);
    assert_eq!(receiver.stats().unsupported, 0);
}

#[test]
fn ipv4_addresses_match_mapped_or_not() {
    let plain: SocketAddr = "192.168.1.5:9000".parse().expect("an address");
    let mapped = SocketAddr::new(
        IpAddr::V6(Ipv4Addr::new(192, 168, 1, 5).to_ipv6_mapped()),
        9000,
    );
    assert!(same(plain, mapped));
    assert!(same(mapped, plain));
    assert!(!same(
        plain,
        "192.168.1.5:9001".parse().expect("an address")
    ));
}

/// A sender's MIDI reaches its own MIDI input and the every-input one, from a
/// MIDI-only stream that no source records, stamped on the media clock.
#[test]
fn a_senders_midi_feeds_its_midi_input_without_a_source() {
    let sender = FakeSender::new();
    let midi = Arc::new(MidiInputs::new());
    let started = Instant::now();
    let receiver = Receiver::start(
        &setup("Keys", &sender),
        Arc::new(Clock(started)),
        Some(Arc::clone(&midi)),
        LiveData::new(),
        None,
    )
    .expect("a receiver");
    let (_, to) = sender.next();
    let note_on: &[u8] = &[0x90, 60, 100];
    let cc: &[u8] = &[0xB3, 7, 99];
    let start: &[u8] = &[0xFA];
    let clock: &[u8] = &[0xF8];
    let events = [(0_u16, note_on), (10, cc), (20, start), (30, clock)];
    let first_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    for seq in 0..40 {
        let header = AudioHeader {
            stream_id: 3,
            seq,
            sample_rate: 48_000,
            codec: Codec::None,
            frame_samples: 48,
        };
        let frames = [FrameOut {
            events: if seq == 0 { &events } else { &[] },
            audio: &[],
        }];
        let mut out = [0; wire::MAX_PACKET_BYTES];
        let n = wire::write_audio(&mut out, &header, &frames).expect("a packet");
        sender.socket.send_to(&out[..n], to).expect("sent");
        thread::sleep(Duration::from_millis(1));
    }
    let keys = midi.drawn("Keys");
    assert!(eventually(
        || keys.held(0, 60) == 100 && keys.controller(3, 7) == 99
    ));
    assert_eq!(midi.any().held(0, 60), 100);
    assert!(eventually(|| receiver.stats().midi == 4));
    // Each frame it plays keeps the sender alive, MIDI or not, so a press it holds stays
    // held while it is linked.
    assert!(eventually(|| keys.alive_ms().is_some_and(|at| at
        >= first_ms
        && keys.last_ms().is_some_and(|last| at > last))));
    // Its clock runs the input's tempo.
    let tempo = keys.tempo().expect("a tempo from the sender's clock");
    assert!(tempo.playing);
    assert_eq!(midi.any().tempo(), Some(tempo));
    assert_eq!(
        receiver.stats().played,
        0,
        "a MIDI-only stream feeds no input"
    );
    // Stamped on the media clock: the sender's frames are due at the receiver's clock
    // time, so every stamp lies between the first send and the clock's now.
    let now_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
    let last = keys.last_ms().expect("a stamp");
    assert!(
        (first_ms..=now_ms).contains(&last),
        "stamped {last} ms, sent from {first_ms} ms, clock at {now_ms} ms"
    );
}

/// #1223: `profile.get`'s `network` reads each sender's playout and the drops.
#[test]
fn the_profile_reads_each_senders_playout() {
    let sender = FakeSender::new();
    let receiver = start(&setup("Studio", &sender));
    let before = receiver.profile();
    assert_eq!(before.inputs.len(), 1);
    assert_eq!(before.inputs[0].sender, "Studio");
    assert_eq!(before.inputs[0].sample_rate, 0, "nothing heard yet");
    assert!(!before.inputs[0].recording);
    let (_, to) = sender.next();
    sender.send(to, 48_000, 0, 0);
    assert!(eventually(|| receiver.input_format("Studio").is_ok()));
    let (tx, rx) = channel();
    let _stream = receiver
        .open("Studio", 20, Box::new(Collect(tx)))
        .expect("an input");
    for seq in 1..=4 {
        sender.send(to, 48_000, seq, 1000);
    }
    packets(&rx, 4);
    FakeSender::new().send(to, 48_000, 0, 1);
    assert!(eventually(|| {
        let profile = receiver.profile();
        let input = &profile.inputs[0];
        profile.unaccepted == 1 && input.recording && input.played >= 4
    }));
    let input = &receiver.profile().inputs[0];
    assert_eq!(input.sample_rate, 48_000);
    assert_eq!(input.lead_ms.get(), 20.0);
}

impl FakeSender {
    /// Sends one state piece to `to`.
    fn state(&self, to: SocketAddr, piece: &wire::StatePiece<'_>) {
        let mut out = [0; wire::MAX_PACKET_BYTES];
        let n = wire::write_state(&mut out, piece).expect("a packet");
        self.socket.send_to(&out[..n], to).expect("sent");
    }
}

fn piece<'a>(
    stream: u32,
    id: u32,
    i: u8,
    n: u8,
    key: &'a str,
    data: &'a [u8],
) -> wire::StatePiece<'a> {
    wire::StatePiece {
        stream_id: stream,
        message_id: id,
        piece: i,
        pieces: n,
        key,
        data,
    }
}

/// An accepted sender's state is used by default, and counted and
/// dropped while "Use this sender's state" is off for it.
#[test]
fn a_senders_state_is_dropped_while_its_switch_is_off() {
    let sender = FakeSender::new();
    let data = LiveData::new();
    let mut setup = setup("Bitwig", &sender);
    assert!(setup.accepted[0].uses_state(), "on once accepted");
    setup.accepted[0] = setup.accepted[0].clone().with_state(false);
    let receiver = Receiver::start(
        &setup,
        Arc::new(Clock(Instant::now())),
        None,
        data.clone(),
        None,
    )
    .expect("a receiver");
    sender.state(
        receiver.local_addr(),
        &piece(1, 1, 0, 1, "transport", b"{\"playing\":true}"),
    );
    assert!(eventually(|| receiver.stats().state_off == 1));
    assert!(data.list().is_empty());
    assert_eq!(receiver.stats().malformed, 0);
}

/// With the switch on, as it is once a sender is accepted,
/// whole messages reach the live data
/// under the sender's name, a piece at a time or at once; a message that isn't JSON is
/// counted; a new stream forgets the old one; a stopped receiver forgets them all.
#[test]
fn a_senders_state_reaches_the_live_data_once_its_switch_is_on() {
    let sender = FakeSender::new();
    let data = LiveData::new();
    let setup = setup("Bitwig", &sender);
    let receiver = Receiver::start(
        &setup,
        Arc::new(Clock(Instant::now())),
        None,
        data.clone(),
        None,
    )
    .expect("a receiver");
    let to = receiver.local_addr();
    let volume = data.watch(&jstream_sources::DataWatch {
        input: Some("Bitwig".into()),
        key: "track/0".into(),
        field: "volume".into(),
        color: false,
    });
    sender.state(to, &piece(1, 1, 0, 1, "transport", b"{\"playing\":true}"));
    // In two pieces, the second first.
    sender.state(to, &piece(1, 2, 1, 2, "track/0", b"0.5}"));
    sender.state(to, &piece(1, 2, 0, 2, "track/0", b"{\"volume\":"));
    assert!(eventually(|| receiver.stats().state == 2));
    assert_eq!(volume.read(), jstream_sources::DataReading::Number(0.5));
    assert_eq!(
        data.get("Bitwig", "transport").as_deref(),
        Some(&serde_json::json!({"playing": true}))
    );
    // A reader naming no sender reads it: with one sender received, the live one.
    assert_eq!(
        data.get_from(None, "transport"),
        data.get("Bitwig", "transport")
    );
    sender.state(to, &piece(1, 3, 0, 1, "mixer", b"{not json"));
    assert!(eventually(|| receiver.stats().state_dropped == 1));
    assert_eq!(
        data.list()[0].1,
        vec!["track/0".to_owned(), "transport".to_owned()]
    );
    // The sender starts again: what it sent before is gone.
    sender.state(to, &piece(2, 1, 0, 1, "clock", b"{\"tempo\":120}"));
    assert!(eventually(|| receiver.stats().state == 3));
    assert_eq!(
        data.list(),
        vec![("Bitwig".to_owned(), vec!["clock".to_owned()])]
    );
    assert_eq!(volume.read(), jstream_sources::DataReading::Absent);
    drop(receiver);
    assert!(data.list().is_empty());
}

/// The media clock, moved on by hand on top of real time.
struct Shifted(Instant, Arc<AtomicU64>);

impl MediaClock for Shifted {
    fn timebase(&self) -> Timebase {
        Timebase::NANOS
    }

    fn now(&self) -> MediaTime {
        let ns = u64::try_from(self.0.elapsed().as_nanos()).unwrap_or(u64::MAX / 2)
            + self.1.load(Ordering::Relaxed);
        MediaTime::new(i64::try_from(ns).unwrap_or(i64::MAX), Timebase::NANOS)
    }
}

/// #1597 review B1: a key that expired after a gap comes back with the sender's next
/// resend of the same message, rather than staying absent until the message changes.
#[test]
fn an_expired_key_comes_back_with_its_next_resend() {
    let sender = FakeSender::new();
    let data = LiveData::new();
    let setup = setup("Bitwig", &sender);
    let shift = Arc::new(AtomicU64::new(0));
    let receiver = Receiver::start(
        &setup,
        Arc::new(Shifted(Instant::now(), Arc::clone(&shift))),
        None,
        data.clone(),
        None,
    )
    .expect("a receiver");
    let to = receiver.local_addr();
    let track = piece(1, 1, 0, 1, "track/0", b"{\"name\":\"Drums\"}");
    sender.state(to, &track);
    assert!(eventually(|| data.get("Bitwig", "track/0").is_some()));
    // Four seconds pass with nothing resent: the key goes.
    shift.store(4_000_000_000, Ordering::Relaxed);
    assert!(eventually(|| data.get("Bitwig", "track/0").is_none()));
    // The resend of the same message brings it back.
    sender.state(to, &track);
    assert!(eventually(|| data.get("Bitwig", "track/0").is_some()));
    assert_eq!(receiver.stats().state, 2);
}

/// A source with no sender named records the first accepted one, the
/// desktop app's one live sender.
#[test]
fn an_unnamed_sender_is_the_first_accepted() {
    let accepted = |names: &[&str]| {
        let mut setup = JtunnelSetup::new(
            names
                .iter()
                .zip(9100_u16..)
                .map(|(name, port)| {
                    AcceptedSender::new(name, SocketAddr::new(v4(127, 0, 0, 1), port))
                        .expect("accepted")
                })
                .collect(),
        )
        .expect("a setup");
        setup.bind = "127.0.0.1:0".parse().expect("an address");
        setup.discover = None;
        start(&setup)
    };
    let two = accepted(&["Bitwig", "Laptop"]);
    assert_eq!(two.sender(""), Ok(0));
    assert_eq!(two.sender("Laptop"), Ok(1));
    assert!(two.sender("Other").is_err());
    assert!(accepted(&[]).sender("").is_err());
}

/// The receive socket asks for a buffer far past the system's default, so a heavy
/// sender's burst waits in it instead of being dropped: at least the default, and on
/// Linux all that `rmem_max` lets a program ask for (which the kernel doubles).
#[test]
fn the_receive_socket_asks_for_a_big_buffer() {
    use socket2::SockRef;
    let plain = UdpSocket::bind("127.0.0.1:0").expect("a socket");
    let plain = SockRef::from(&plain).recv_buffer_size().expect("a size");
    let socket = receive_socket("127.0.0.1:0".parse().expect("an address")).expect("a socket");
    let got = SockRef::from(&socket).recv_buffer_size().expect("a size");
    assert!(got >= plain, "{got} < the default {plain}");
    #[cfg(target_os = "linux")]
    if let Some(max) = std::fs::read_to_string("/proc/sys/net/core/rmem_max")
        .ok()
        .and_then(|m| m.trim().parse::<usize>().ok())
    {
        assert!(got >= 2 * RECV_BUFFER.min(max), "{got} for a max of {max}");
    }
}

/// A burst of state, as a heavy DAW session's whole state sent at once, arrives whole:
/// 400 messages back to back.
#[test]
fn a_burst_of_state_arrives_whole() {
    use socket2::SockRef;
    let sender = FakeSender::new();
    let data = LiveData::new();
    let setup = setup("Bitwig", &sender);
    // What the system lets any socket have, asked of one of the test's own.
    let room = {
        let probe = UdpSocket::bind("127.0.0.1:0").expect("a socket");
        let probe = SockRef::from(&probe);
        let _ = probe.set_recv_buffer_size(RECV_BUFFER);
        probe.recv_buffer_size().expect("a size")
    };
    // 400 messages of 1.1 KB, about twice that of the buffer as the kernel counts it:
    // over every system's default. A system that caps the buffer below that can't hold
    // the burst, whatever the receiver does.
    let count = 400;
    if room < 2 << 20 {
        // Too small a cap here to tell anything (a Linux whose `rmem_max` is low).
        return;
    }
    let receiver = Receiver::start(
        &setup,
        Arc::new(Clock(Instant::now())),
        None,
        data.clone(),
        None,
    )
    .expect("a receiver");
    let to = receiver.local_addr();
    let body = format!("{{\"name\":\"{}\"}}", "x".repeat(1100));
    for i in 0..count {
        let key = format!("track/{i}");
        let id = u32::try_from(i + 1).expect("an id");
        sender.state(to, &piece(1, id, 0, 1, &key, body.as_bytes()));
    }
    assert!(
        eventually(|| receiver.stats().state == count as u64),
        "{} of {count} arrived",
        receiver.stats().state
    );
    assert_eq!(data.list()[0].1.len(), count);
}

/// A `clock` message is a tempo reading, its beat moved back by the
/// lead while it plays, its bar the time signature's quarter notes; one JStream can't use
/// is none.
#[test]
fn a_daw_clock_message_is_a_tempo_reading() {
    let reading = super::daw_clock(
        br#"{"available":true,"playing":true,"tempo":120.0,"beats":10.0,"timeSignature":[6,8]}"#,
        5_000,
        40,
    )
    .expect("a reading");
    assert_eq!(reading.at_ms, 5_000);
    assert_eq!(reading.bpm, Some(120.0));
    assert!(reading.playing);
    // 40 ms at 120 BPM is 0.08 of a beat.
    assert!((reading.beat - 9.92).abs() < 1e-9, "{}", reading.beat);
    assert_eq!(reading.bar, 3.0, "6/8 is three quarter notes");
    assert!((reading.reach - 0.3).abs() < 1e-9, "0.15 s at 120 BPM");
    // It runs on between messages, and holds once past its reach.
    assert!((reading.beat_at(5_100) - 10.12).abs() < 1e-9);
    assert!((reading.beat_at(9_000) - 10.22).abs() < 1e-9);

    let stopped = super::daw_clock(
        br#"{"available":true,"playing":false,"tempo":90,"beats":4}"#,
        0,
        40,
    )
    .expect("a reading");
    assert!(!stopped.playing);
    assert_eq!(stopped.beat, 4.0, "a stopped song isn't moved back");
    assert_eq!(stopped.bar, 4.0, "no time signature reads 4/4");

    for refused in [
        &br#"{"available":false}"#[..],
        br#"{"available":true,"beats":1}"#,
        br#"{"available":true,"tempo":0,"beats":1}"#,
        br#"{"available":true,"tempo":120}"#,
        b"not json",
    ] {
        assert_eq!(super::daw_clock(refused, 0, 0), None);
    }
}
