//! The JTunnel receiver (ADR-0122, ADR-0123): the engine's one socket for JTunnel
//! senders, a DAW plugin's audio and MIDI over the LAN, and the thread that plays their
//! frames out to the `network_audio` sources' mixer inputs.
//!
//! It is off unless the host turns it on with the senders it accepts
//! ([`JtunnelSetup`]): each is a tunnel name and the address it sends from, both chosen
//! by the person (ADR-0123 §3). The thread subscribes to each accepted sender by name
//! every half second, as JTunnel's keepalive asks, and says bye when it stops. It
//! drops, and counts, every datagram from outside the LAN ranges, from an address it
//! did not subscribe to, or that isn't a JTunnel packet it accepts. It never announces
//! itself and never sends audio or MIDI; besides subscribes and byes it sends only names
//! packets (below).
//!
//! **Finding senders** (ADR-0123 §3). Every 10 s the thread asks the LAN for JTunnel
//! senders: an mDNS PTR query for `_jtunnel._udp.local` sent to mDNS's group
//! (224.0.0.251:5353) from the receive socket, a legacy unicast query (RFC 6762 §6.7).
//! JTunnel answers every query, and announces every 10 s, to the group rather than to
//! the asker, so the thread also listens there: a second socket, the mDNS listener,
//! shares port 5353 with the system's own responder (address reuse) and joins the group.
//! It only reads: nothing is ever sent from it. Without it no JTunnel sender is ever
//! heard; if it can't be opened (another program holds 5353 alone), the receiver runs
//! on and hears only a sender that answers the asker directly. An answer from a LAN
//! address's port 5353, on either socket, goes to a
//! [`Directory`]: a sender is listed when it answers, dropped on its goodbye, and
//! forgotten 35 s after it last answered, at most [`MAX_LISTED`] at a time. Listing a
//! sender trusts it with nothing: only an accepted sender is subscribed to, and
//! `jtunnel.senders` reports the list. Each change to it is sent on the host's
//! `changed` channel, which the engine turns into `jtunnel.senders_changed`.
//!
//! **The live sender needs no name** ([ADR-0221](../../../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)).
//! The desktop app receives from one sender at a time, so a reader that names no input
//! (a binding, a channel input, a page grant) already reads it, whatever its tunnel
//! name, and a `network_audio` source with an empty `sender` records the first accepted
//! sender, the app's live one. A reader that names the sender keeps working.
//!
//! **Naming a sender's params** ([ADR-0181](../../../../docs/adr/0181-jstream-names-a-jtunnel-senders-params.md)).
//! The engine hands the receiver what the collection calls each sender's 32 modulation
//! params ([`names::param_names`], [`Receiver::set_names`]). To each accepted sender
//! whose state it uses, the thread sends a names packet beside every keepalive while any
//! slot is named, and an empty list four more times once none is; a sender it never
//! named gets none, so names its DAW saved stay. This is the one thing it sends besides
//! queries, subscribes and byes.
//!
//! **Keeping up with a heavy sender.** A busy DAW session's state (a 32 x 32 clip grid,
//! every meter and note, the modulation params, each changing every tick) runs to a few
//! megabytes a second beside the audio, and comes in bursts: what changed each tick, and
//! the whole state at once to a new listener. So the receive socket asks the system for a
//! buffer of [`RECV_BUFFER`] (the default holds a fraction of one burst, and a datagram
//! that finds it full is dropped unseen), and once a datagram comes the thread reads what
//! else is waiting, up to [`READ_PER_TURN`], before it plays out what is due.
//!
//! Each accepted sender has a [`Playout`] (its jitter buffer, sequence tracking and
//! clock estimate, from `jstream-jtunnel`). The thread pushes each frame in as it
//! arrives and pops each one when it is due, handing its samples to the mixer input of
//! the source that records the sender: an [`AudioInputHandler`], as a device's stream
//! would, with the sender's stream position as the device position and the frame's
//! media-clock time, so the input's own drift estimate and resampling (ADR-0014) apply.
//! A source opens only once its sender has been heard, since the stream's rate is only
//! known then; until then it is unavailable and tried again on every tick, like an
//! unplugged device. A stream that changes rate fails the input, which reopens at the
//! new rate. 24-bit PCM, Opus ([`OpusFrames`], ADR-0253) and MIDI-only streams play; an
//! Opus frame the decoder refuses is held as silence, its MIDI kept, and counted.
//!
//! **State** (ADR-0171 decisions 1 and 2). A sender's state packets (JTunnel's side
//! channel: JSON messages under keys) are taken only from a sender whose "Use this
//! sender's state" is on ([`AcceptedSender::with_state`]), on by default for an accepted
//! sender (the maintainer's call: an accepted JTunnel is one the person set up); off,
//! each is counted and dropped. The thread joins their pieces per key
//! ([`StateAssembler`]) and puts each whole message in the engine's [`LiveData`] under
//! the sender's name, where a message that is not one JSON value or is over a bound is
//! counted and dropped. A new stream ID forgets what the sender sent before, a key it
//! stops resending goes after 3 s (and comes back with its next resend), and a receiver
//! that stops forgets its senders' state. A message refused for room is taken again
//! when it is resent.

pub(crate) mod names;

use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver as Inbox, SyncSender, TryRecvError, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::lan::is_lan;
use jstream_jtunnel::dnssd::{self, Directory};
use jstream_jtunnel::wire::{self, Codec, Packet};
use jstream_jtunnel::{Decoded, OpusFrames, Playout, StateAssembler, StateStep};
use jstream_media::{AudioFormat, ChannelLayout, MediaTime, Rounding, SampleFormat, Timebase};
use jstream_platform::{
    AudioInputHandler, AudioPacket, AudioPacketFlags, AudioStream, MediaClock, PlatformError,
    ThreadPriority, ThreadRole,
};
use jstream_sources::{DataRefused, LiveData, MidiFeed, MidiInputs, TempoReading};

/// How often a sender is subscribed to again: JTunnel's keepalive.
const SUBSCRIBE_EVERY: Duration = Duration::from_millis(500);
/// The longest the thread waits for a datagram before it checks what is due.
const MAX_WAIT: Duration = Duration::from_millis(5);
/// The shortest wait: a socket timeout of zero would block for ever.
const MIN_WAIT: Duration = Duration::from_micros(500);
/// The most senders one machine accepts.
pub const MAX_SENDERS: usize = 32;
/// Opens and closes waiting for the thread.
const COMMANDS: usize = 64;
/// How often the LAN is asked for senders: three times in the 35 s a listed sender
/// lasts unheard.
const QUERY_EVERY: Duration = Duration::from_secs(10);
/// How often senders not heard lately are forgotten.
const EXPIRE_EVERY: Duration = Duration::from_secs(1);
/// The most senders listed at a time, so a host on the LAN that answers with many names
/// can't grow the list without bound.
pub const MAX_LISTED: usize = 64;
/// The most senders listed from one IP address, so one host can't fill the list.
pub const MAX_LISTED_PER_HOST: usize = 8;
/// The longest datagram read whole: mDNS's largest message (RFC 6762 §17), since an
/// answer can be longer than a JTunnel packet may be.
const MAX_DATAGRAM: usize = 9000;
/// The most datagrams read from the mDNS listener each turn of the thread (at most every
/// 5 ms), so mDNS chatter on a busy LAN can't hold up playout.
const LISTEN_PER_TURN: usize = 16;
/// The receive socket's buffer, asked of the system: room for about a second of a heavy
/// DAW session's state beside its audio (a 32 x 32 clip grid changing every tick is
/// about 2 MB/s), so a burst (a sender's whole state at once, or the thread held up
/// a moment) waits in it rather than being dropped. The system's default holds far
/// less (64 KiB on Windows, 208 KiB on Linux); a system that caps it lower gives
/// what it allows.
const RECV_BUFFER: usize = 4 << 20;
/// The most datagrams read one after another, without waiting, once one has come, before
/// the thread plays out what is due: a burst is taken off the socket at once, while one
/// read at a time with a timeout set before each would fall behind it.
const READ_PER_TURN: usize = 64;
/// mDNS's group and port, where the thread sends its queries.
pub const MDNS: SocketAddr = SocketAddr::new(
    IpAddr::V4(Ipv4Addr::new(
        dnssd::MDNS_GROUP[0],
        dnssd::MDNS_GROUP[1],
        dnssd::MDNS_GROUP[2],
        dnssd::MDNS_GROUP[3],
    )),
    dnssd::MDNS_PORT,
);

/// A sender the person accepted on this machine: its tunnel name, and the address and
/// port it sends from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AcceptedSender {
    name: String,
    addr: SocketAddr,
    /// "Use this sender's state" (ADR-0171 decision 1): on once the sender is accepted,
    /// unless the person turns it off.
    state: bool,
    /// "Use this sender's MIDI" ([ADR-0123](../../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)
    /// §3): off until the person turns it on. Its MIDI is drawn either way; only on
    /// does it run action bindings (ADR-0207).
    midi: bool,
}

impl AcceptedSender {
    /// A sender called `name` at `addr`. An IPv4 address mapped into IPv6 is taken as
    /// itself, since the receive socket is IPv4.
    ///
    /// # Errors
    /// A name that is empty, longer than JTunnel's 31 bytes, holds a control character
    /// or starts or ends with white space (a source's `sender` is trimmed, so it could
    /// never match), or an address that is IPv6, outside the LAN ranges ([`is_lan`]) or
    /// with port 0.
    pub fn new(name: &str, addr: SocketAddr) -> Result<Self, String> {
        if name.is_empty()
            || name.len() > wire::MAX_TUNNEL_NAME
            || name.chars().any(char::is_control)
            || name.trim() != name
        {
            return Err(format!(
                "a JTunnel sender's name must be 1 to {} bytes with no control characters \
                 and no white space at either end",
                wire::MAX_TUNNEL_NAME
            ));
        }
        let addr = match addr.ip() {
            IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
                Some(v4) => SocketAddr::new(IpAddr::V4(v4), addr.port()),
                None => {
                    return Err(format!(
                        "{addr} is an IPv6 address: JTunnel is received on IPv4 only"
                    ));
                }
            },
            IpAddr::V4(_) => addr,
        };
        if !is_lan(addr.ip()) || addr.port() == 0 {
            return Err(format!(
                "{addr} is not a LAN address and port: JTunnel is received only from \
                 loopback, private and link-local addresses"
            ));
        }
        Ok(Self {
            name: name.to_owned(),
            addr,
            state: true,
            midi: false,
        })
    }

    /// The same sender with "Use this sender's MIDI" on or off (ADR-0123 §3). Off is
    /// the default; on, its notes and control changes run the action bindings that
    /// listen to it or to every input (ADR-0207).
    #[must_use]
    pub fn with_midi(mut self, on: bool) -> Self {
        self.midi = on;
        self
    }

    /// Whether its MIDI runs action bindings.
    #[must_use]
    pub fn uses_midi(&self) -> bool {
        self.midi
    }

    /// The same sender with "Use this sender's state" on or off (ADR-0171 decision 1).
    /// On is the default; off, its state packets are counted and dropped.
    #[must_use]
    pub fn with_state(mut self, on: bool) -> Self {
        self.state = on;
        self
    }

    /// Whether its state is used.
    #[must_use]
    pub fn uses_state(&self) -> bool {
        self.state
    }

    /// The tunnel name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The address it sends from.
    #[must_use]
    pub fn addr(&self) -> SocketAddr {
        self.addr
    }
}

impl std::str::FromStr for AcceptedSender {
    type Err = String;

    /// Parses `name@address:port`, as the daemon's `--jtunnel-accept` takes it.
    fn from_str(text: &str) -> Result<Self, String> {
        let (name, addr) = text
            .rsplit_once('@')
            .ok_or_else(|| format!("`{text}` is not `name@address:port`"))?;
        let addr = addr
            .parse::<SocketAddr>()
            .map_err(|err| format!("`{addr}` is not an address and port: {err}"))?;
        Self::new(name, addr)
    }
}

/// What the host turns the receiver on with: the senders it accepts, and the local
/// address to receive on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JtunnelSetup {
    /// The accepted senders; a name appears once.
    pub accepted: Vec<AcceptedSender>,
    /// The address the receive socket binds: any IPv4 interface on a port the system
    /// picks, unless the host names one.
    pub bind: SocketAddr,
    /// Where it asks for senders, the mDNS group (`MDNS`) unless the host names another (a test's
    /// responder); `None` asks nobody. Answers are read from this port. A multicast
    /// group is also listened to, on its port, by the mDNS listener (`mdns_listener`).
    pub discover: Option<SocketAddr>,
}

impl JtunnelSetup {
    /// Receives from `accepted` on any interface, on a port the system picks.
    ///
    /// # Errors
    /// More than [`MAX_SENDERS`], or one name or one address and port twice: the
    /// receiver tells senders apart by where their datagrams come from.
    pub fn new(accepted: Vec<AcceptedSender>) -> Result<Self, String> {
        if accepted.len() > MAX_SENDERS {
            return Err(format!(
                "at most {MAX_SENDERS} JTunnel senders are accepted"
            ));
        }
        for (n, sender) in accepted.iter().enumerate() {
            if accepted[..n].iter().any(|s| s.name == sender.name) {
                return Err(format!(
                    "the JTunnel sender `{}` is named twice",
                    sender.name
                ));
            }
            if let Some(other) = accepted[..n].iter().find(|s| same(s.addr, sender.addr)) {
                return Err(format!(
                    "the JTunnel senders `{}` and `{}` both send from {}",
                    other.name, sender.name, sender.addr
                ));
            }
        }
        Ok(Self {
            accepted,
            bind: SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0),
            discover: Some(MDNS),
        })
    }
}

/// What the receiver has dropped and why, and what it played, since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct JtunnelStats {
    /// Datagrams from outside the LAN ranges.
    pub outside_lan: u64,
    /// Datagrams from a LAN address it didn't subscribe to.
    pub unaccepted: u64,
    /// Datagrams that aren't a JTunnel packet it accepts, or an mDNS answer it can read.
    pub malformed: u64,
    /// Opus frames the decoder refused, held as silence.
    pub unsupported: u64,
    /// Frames handed to a source's input.
    pub played: u64,
    /// Of those, frames concealed with silence.
    pub concealed: u64,
    /// MIDI messages handed to the MIDI inputs.
    pub midi: u64,
    /// Whole state messages put in the live data (ADR-0171).
    pub state: u64,
    /// State packets from a sender whose state isn't used.
    pub state_off: u64,
    /// State messages refused: not one JSON value, or over a bound, or forgotten
    /// part-way because too many others were waiting.
    pub state_dropped: u64,
}

/// The receiver's counters, shared with its thread.
#[derive(Debug, Default)]
struct JtunnelCounters {
    outside_lan: AtomicU64,
    unaccepted: AtomicU64,
    malformed: AtomicU64,
    unsupported: AtomicU64,
    played: AtomicU64,
    concealed: AtomicU64,
    midi: AtomicU64,
    state: AtomicU64,
    state_off: AtomicU64,
    state_dropped: AtomicU64,
}

/// One accepted sender, as both sides see it.
struct Sender {
    accepted: AcceptedSender,
    /// What the collection calls its modulation params (ADR-0181).
    naming: Mutex<Naming>,
    /// Its stream's sample rate, from its latest audio packet; 0 before one.
    rate: AtomicU32,
    /// The open stream that records it; 0 for none. One source at a time.
    recorder: AtomicU64,
    /// Its playout as the thread last read it, for `profile.get` (#1223).
    seen: Seen,
}

/// The names a sender's modulation params get (ADR-0181), and whether they still go out.
#[derive(Debug, Default)]
struct Naming {
    /// [`wire::MOD_SLOTS`] names, empty for none; empty until the collection names one.
    names: Vec<String>,
    /// How many more keepalives carry an empty list after the last name went, so the
    /// sender drops names this receiver gave even if a packet is lost. A receiver that
    /// never named anything sends nothing, and leaves names a project saved alone.
    clearing: u8,
}

/// How many keepalives (half a second apart) carry an empty list after the last name goes.
const CLEAR_ROUNDS: u8 = 4;

/// A sender's playout as its thread last published it: each a plain counter or reading,
/// read one at a time, so a profile may mix two of the thread's turns.
#[derive(Default)]
struct Seen {
    recording: AtomicBool,
    held_ns: AtomicU64,
    lead_ns: AtomicU64,
    /// The drift's bits; 0 for none (0.0 drift is stored as -0.0).
    drift: AtomicU64,
    played: AtomicU64,
    concealed: AtomicU64,
    late: AtomicU64,
    repeats: AtomicU64,
    restarts: AtomicU64,
}

impl Seen {
    fn publish(&self, stream: &Stream, now_ns: u64) {
        let r = Ordering::Relaxed;
        let stats = stream.playout.stats();
        self.recording.store(stream.handler.is_some(), r);
        self.held_ns.store(stream.playout.held_ns(now_ns), r);
        self.lead_ns.store(stream.playout.lead_ns(), r);
        let drift = stream.playout.clock().drift_ppm().map_or(0, |ppm| {
            if ppm == 0.0 {
                (-0.0_f64).to_bits()
            } else {
                ppm.to_bits()
            }
        });
        self.drift.store(drift, r);
        self.played.store(stats.played, r);
        self.concealed.store(stats.concealed, r);
        self.late.store(stats.late, r);
        self.repeats.store(stats.repeats, r);
        self.restarts.store(stats.restarts, r);
    }
}

/// What the receiver's thread is asked to do.
enum Command {
    Open {
        sender: usize,
        id: u64,
        rate: u32,
        lead_ns: u64,
        handler: Box<dyn AudioInputHandler>,
    },
    Close {
        sender: usize,
        id: u64,
    },
}

/// The running receiver. Dropping it stops the thread, which says bye to every sender.
pub(crate) struct Receiver {
    senders: Arc<[Sender]>,
    directory: Arc<Mutex<Directory>>,
    counters: Arc<JtunnelCounters>,
    commands: SyncSender<Command>,
    next_id: AtomicU64,
    local: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl std::fmt::Debug for Receiver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Receiver")
            .field("local", &self.local)
            .field("senders", &self.senders.len())
            .finish_non_exhaustive()
    }
}

impl Receiver {
    /// Binds the receive socket and starts the thread, stamping arrivals with `clock`.
    /// Each change to the senders heard is sent on `changed`, without waiting: one
    /// message stands for any number of changes not yet taken.
    ///
    /// # Errors
    /// The socket could not be bound or set up, or the thread could not start.
    #[cfg(test)]
    pub(crate) fn start(
        setup: &JtunnelSetup,
        clock: Arc<dyn MediaClock>,
        midi: Option<Arc<MidiInputs>>,
        data: LiveData,
        changed: Option<SyncSender<()>>,
    ) -> io::Result<Self> {
        Self::start_raised(setup, clock, midi, data, changed, None)
    }

    /// [`start`](Self::start), with the thread raised by `priority` for audio
    /// ([ADR-0276](../../../../docs/adr/0276-audio-devices-are-sources-and-jtunnel-plays-like-a-device.md)):
    /// it stands in for a device's capture thread, so it is scheduled like one, and a
    /// busy machine doesn't hold a frame past its turn.
    ///
    /// # Errors
    /// As [`start`](Self::start).
    pub(crate) fn start_raised(
        setup: &JtunnelSetup,
        clock: Arc<dyn MediaClock>,
        midi: Option<Arc<MidiInputs>>,
        data: LiveData,
        changed: Option<SyncSender<()>>,
        priority: Option<Arc<dyn ThreadPriority>>,
    ) -> io::Result<Self> {
        let socket = receive_socket(setup.bind)?;
        socket.set_read_timeout(Some(MAX_WAIT))?;
        let local = socket.local_addr()?;
        // Senders answer and announce to the group, so discovery hears them only there.
        let listener = match setup.discover {
            Some(SocketAddr::V4(group)) if group.ip().is_multicast() => {
                match mdns_listener(group) {
                    Ok(listener) => Some(listener),
                    Err(error) => {
                        tracing::warn!(%group, %error, "could not listen for JTunnel senders on the mDNS group; only senders that answer directly are listed");
                        None
                    }
                }
            }
            _ => None,
        };
        let senders: Arc<[Sender]> = setup
            .accepted
            .iter()
            .map(|accepted| Sender {
                accepted: accepted.clone(),
                naming: Mutex::new(Naming::default()),
                rate: AtomicU32::new(0),
                recorder: AtomicU64::new(0),
                seen: Seen::default(),
            })
            .collect();
        let counters = Arc::new(JtunnelCounters::default());
        let directory = Arc::new(Mutex::new(Directory::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (commands, inbox) = sync_channel(COMMANDS);
        let thread = {
            let mut run = Run {
                socket,
                listener,
                senders: Arc::clone(&senders),
                counters: Arc::clone(&counters),
                clock,
                inbox,
                directory: Arc::clone(&directory),
                discover: setup.discover,
                changed,
                data,
                stop: Arc::clone(&stop),
                streams: senders
                    .iter()
                    .map(|sender| Stream::new(midi.as_deref(), &sender.accepted.name))
                    .collect(),
            };
            thread::Builder::new()
                .name("jstream-jtunnel".into())
                .spawn(move || {
                    let _raised = priority.as_deref().and_then(|p| p.raise(ThreadRole::Audio));
                    run.run();
                })?
        };
        Ok(Self {
            senders,
            directory,
            counters,
            commands,
            next_id: AtomicU64::new(1),
            local,
            stop,
            thread: Mutex::new(Some(thread)),
        })
    }

    /// Names each accepted sender's modulation params as `names` says (ADR-0181), from
    /// its next keepalive on: only a sender whose state it uses, since the names are for
    /// the `params` key it reads there. Names that didn't change change nothing.
    pub(crate) fn set_names(&self, names: &names::ParamNames) {
        for sender in self.senders.iter() {
            let wanted = if sender.accepted.uses_state() {
                names::for_sender(names, &sender.accepted.name)
            } else {
                Vec::new()
            };
            let wanted = if wanted.iter().all(String::is_empty) {
                Vec::new()
            } else {
                wanted
            };
            let mut naming = sender.naming.lock().unwrap_or_else(PoisonError::into_inner);
            if naming.names == wanted {
                continue;
            }
            if wanted.is_empty() {
                naming.clearing = CLEAR_ROUNDS;
            }
            naming.names = wanted;
        }
    }

    /// The address it receives on.
    pub(crate) fn local_addr(&self) -> SocketAddr {
        self.local
    }

    /// What its counters read now.
    pub(crate) fn stats(&self) -> JtunnelStats {
        let c = &*self.counters;
        let read = |n: &AtomicU64| n.load(Ordering::Relaxed);
        JtunnelStats {
            outside_lan: read(&c.outside_lan),
            unaccepted: read(&c.unaccepted),
            malformed: read(&c.malformed),
            unsupported: read(&c.unsupported),
            played: read(&c.played),
            concealed: read(&c.concealed),
            midi: read(&c.midi),
            state: read(&c.state),
            state_off: read(&c.state_off),
            state_dropped: read(&c.state_dropped),
        }
    }

    /// Its senders and counters for `profile.get` (#1223): counts since it started.
    pub(crate) fn profile(&self) -> jstream_protocol::NetworkProfile {
        let r = Ordering::Relaxed;
        let ms = |ns: u64| finite(ns as f32 / 1e6);
        let stats = self.stats();
        jstream_protocol::NetworkProfile {
            inputs: self
                .senders
                .iter()
                .map(|sender| {
                    let seen = &sender.seen;
                    let drift = seen.drift.load(r);
                    jstream_protocol::NetworkInputProfile {
                        sender: sender.accepted.name.clone(),
                        sample_rate: sender.rate.load(Ordering::Acquire),
                        recording: seen.recording.load(r),
                        latency_ms: ms(seen.held_ns.load(r)),
                        lead_ms: ms(seen.lead_ns.load(r)),
                        drift_ppm: (drift != 0)
                            .then(|| jstream_protocol::Finite32::new(f64::from_bits(drift) as f32))
                            .flatten(),
                        played: seen.played.load(r),
                        concealed: seen.concealed.load(r),
                        late: seen.late.load(r),
                        repeats: seen.repeats.load(r),
                        restarts: seen.restarts.load(r),
                    }
                })
                .collect(),
            outside_lan: stats.outside_lan,
            unaccepted: stats.unaccepted,
            malformed: stats.malformed,
            unsupported: stats.unsupported,
            midi: stats.midi,
            state: stats.state,
            state_off: stats.state_off,
            state_dropped: stats.state_dropped,
        }
    }

    /// The senders heard on the LAN, for `jtunnel.senders`: ordered by name, then
    /// address, each with whether this machine accepts it.
    pub(crate) fn heard(&self) -> Vec<jstream_protocol::JtunnelSenderInfo> {
        let heard = self
            .directory
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .senders();
        heard
            .into_iter()
            .map(|sender| {
                let address = SocketAddr::V4(sender.address);
                jstream_protocol::JtunnelSenderInfo {
                    accepted: self
                        .senders
                        .iter()
                        .any(|s| s.accepted.name == sender.name && same(s.accepted.addr, address)),
                    remote_name: sender.name,
                    address: address.to_string(),
                }
            })
            .collect()
    }

    /// The sender called `name`, or for an empty name the first accepted one: the
    /// desktop app's one live sender (ADR-0221).
    fn sender(&self, name: &str) -> Result<usize, String> {
        if name.is_empty() {
            return if self.senders.is_empty() {
                Err("no JTunnel sender is accepted on this machine".into())
            } else {
                Ok(0)
            };
        }
        self.senders
            .iter()
            .position(|s| s.accepted.name == name)
            .ok_or_else(|| format!("the JTunnel sender `{name}` is not accepted on this machine"))
    }

    /// The format the sender `name`'s audio arrives in: stereo at its stream's rate.
    ///
    /// # Errors
    /// A sender not accepted, or not heard from yet.
    pub(crate) fn input_format(&self, name: &str) -> Result<AudioFormat, String> {
        let sender = &self.senders[self.sender(name)?];
        let rate = sender.rate.load(Ordering::Acquire);
        if rate == 0 {
            return Err(format!(
                "nothing has arrived from the JTunnel sender `{name}` at {} yet",
                sender.accepted.addr
            ));
        }
        AudioFormat::new(rate, ChannelLayout::Stereo, SampleFormat::F32Interleaved)
            .map_err(|err| err.to_string())
    }

    /// Starts handing the sender `name`'s frames to `handler`, each held `latency_ms`
    /// past its jitter-free arrival, until the returned stream is dropped. One source
    /// records a sender at a time: a second one is refused until the first stream is
    /// dropped, so it shows as unavailable rather than take the sender over (and be
    /// taken over back on its own reopen).
    ///
    /// # Errors
    /// As for [`input_format`](Self::input_format), a sender another stream records, or
    /// the thread has stopped.
    pub(crate) fn open(
        &self,
        name: &str,
        latency_ms: u32,
        handler: Box<dyn AudioInputHandler>,
    ) -> Result<Box<dyn AudioStream>, String> {
        let format = self.input_format(name)?;
        let sender = self.sender(name)?;
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let recorder = &self.senders[sender].recorder;
        if recorder
            .compare_exchange(0, id, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            return Err(format!(
                "another source already records the JTunnel sender `{name}`"
            ));
        }
        let opened = self.commands.try_send(Command::Open {
            sender,
            id,
            rate: format.sample_rate(),
            lead_ns: u64::from(latency_ms) * 1_000_000,
            handler,
        });
        if opened.is_err() {
            recorder.store(0, Ordering::Release);
            return Err("the JTunnel receiver is not taking inputs".to_owned());
        }
        Ok(Box::new(NetworkStream {
            format,
            senders: Arc::clone(&self.senders),
            sender,
            id,
            commands: self.commands.clone(),
        }))
    }
}

impl Drop for Receiver {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        let thread = self
            .thread
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(thread) = thread {
            let _ = thread.join();
        }
    }
}

/// A sender's audio, flowing into one handler until dropped.
struct NetworkStream {
    format: AudioFormat,
    senders: Arc<[Sender]>,
    sender: usize,
    id: u64,
    commands: SyncSender<Command>,
}

impl AudioStream for NetworkStream {
    fn format(&self) -> AudioFormat {
        self.format
    }
}

impl Drop for NetworkStream {
    fn drop(&mut self) {
        // The sender is free for another source.
        let _ = self.senders[self.sender].recorder.compare_exchange(
            self.id,
            0,
            Ordering::AcqRel,
            Ordering::Relaxed,
        );
        // A full queue or a stopped thread: the handler goes when the thread does, or
        // when the next open for this sender replaces it.
        let _ = self.commands.try_send(Command::Close {
            sender: self.sender,
            id: self.id,
        });
    }
}

/// One sender's stream on the thread.
struct Stream {
    playout: Playout,
    handler: Option<Handler>,
    /// Where its MIDI goes: its own input's state and the every-input one, looked up
    /// once so the thread takes no lock per message, and its clock's tempo (ADR-0142).
    midi: Option<MidiFeed>,
    /// Its Opus decoder (ADR-0253).
    opus: OpusFrames,
    /// Its state messages part-way (ADR-0171).
    state: StateAssembler,
    /// How many of `state`'s part-way messages were forgotten, as last counted.
    evicted: u64,
}

struct Handler {
    id: u64,
    rate: u32,
    handler: Box<dyn AudioInputHandler>,
}

impl Stream {
    fn new(midi: Option<&MidiInputs>, name: &str) -> Self {
        Self {
            playout: Playout::new(u64::from(jstream_sources::LATENCY_MS.2) * 1_000_000),
            handler: None,
            midi: midi.map(|inputs| inputs.feed(name)),
            opus: OpusFrames::new(),
            state: StateAssembler::new(),
            evicted: 0,
        }
    }
}

/// The thread's state.
struct Run {
    socket: UdpSocket,
    /// The mDNS listener: the group's port, joined to the group, non-blocking. Read only.
    listener: Option<UdpSocket>,
    senders: Arc<[Sender]>,
    counters: Arc<JtunnelCounters>,
    clock: Arc<dyn MediaClock>,
    inbox: Inbox<Command>,
    directory: Arc<Mutex<Directory>>,
    discover: Option<SocketAddr>,
    changed: Option<SyncSender<()>>,
    /// Where state messages go.
    data: LiveData,
    stop: Arc<AtomicBool>,
    streams: Vec<Stream>,
}

impl Run {
    fn run(&mut self) {
        // One byte more than a datagram may be, so a longer one shows as one.
        let mut datagram = vec![0_u8; MAX_DATAGRAM + 1];
        let mut samples = [0.0_f32; wire::MAX_FRAME_SAMPLES as usize * wire::CHANNELS as usize];
        let mut next_subscribe = Instant::now();
        let mut next_query = Instant::now();
        let mut next_expire = Instant::now() + EXPIRE_EVERY;
        // Whether the socket was left non-blocking by a failed switch back.
        let mut stuck = false;
        while !self.stop.load(Ordering::Acquire) {
            if stuck {
                stuck = self.socket.set_nonblocking(false).is_err();
                if stuck {
                    thread::sleep(self.wait());
                }
            }
            if Instant::now() >= next_subscribe {
                self.send_all(wire::write_subscribe);
                self.send_names();
                next_subscribe += SUBSCRIBE_EVERY;
                // After a stall, the next keepalive goes out now and then on time.
                next_subscribe = next_subscribe.max(Instant::now());
            }
            if Instant::now() >= next_query {
                self.query();
                next_query = Instant::now() + QUERY_EVERY;
            }
            if Instant::now() >= next_expire {
                self.expire();
                next_expire = Instant::now() + EXPIRE_EVERY;
            }
            self.commands();
            self.listen(&mut datagram);
            let _ = self.socket.set_read_timeout(Some(self.wait()));
            // An error is a timeout, or an ICMP port-unreachable from a sender not
            // running yet, reported on the next receive on some systems.
            if let Ok((len, from)) = self.socket.recv_from(&mut datagram) {
                self.take(&datagram, len, from, &mut samples);
                // What else is waiting, without waiting for more: a burst comes off the
                // socket now, before it can fill.
                if self.socket.set_nonblocking(true).is_ok() {
                    for _ in 1..READ_PER_TURN {
                        let Ok((len, from)) = self.socket.recv_from(&mut datagram) else {
                            break;
                        };
                        self.take(&datagram, len, from, &mut samples);
                    }
                    if let Err(error) = self.socket.set_nonblocking(false) {
                        // Left non-blocking, the wait below would return at once and the
                        // thread would spin: it tries again each turn, sleeping meanwhile.
                        tracing::warn!(%error, "the JTunnel receive socket could not be set to wait again");
                        stuck = true;
                    }
                }
            }
            self.play();
        }
        self.send_all(|out, _| wire::write_bye(out));
        // What it no longer receives reads as absent at once, not after 3 s.
        for sender in self.senders.iter() {
            self.data.restart(&sender.accepted.name);
        }
        // A receiver stopped or replaced (the host started JTunnel again) leaves no
        // source recording silently: each reopens on the receiver now running. Opens
        // still queued count too.
        self.commands();
        for (index, stream) in self.streams.iter_mut().enumerate() {
            if let Some(mut gone) = stream.handler.take() {
                gone.handler.on_error(&PlatformError::DeviceLost {
                    what: format!("the JTunnel sender `{}`", self.senders[index].accepted.name),
                    reason: "the JTunnel receiver stopped".into(),
                });
            }
        }
    }

    /// Reads what waits on the mDNS listener, a bounded number of datagrams per turn so
    /// a busy LAN can't hold up playout: mDNS answers from a LAN address's port 5353 go
    /// to the list like answers to the receive socket. Anything else there (a query,
    /// ours included, or a host outside the LAN) is someone else's traffic, dropped
    /// uncounted.
    fn listen(&mut self, datagram: &mut [u8]) {
        let Some(listener) = &self.listener else {
            return;
        };
        let port = listener.local_addr().map_or(0, |local| local.port());
        for _ in 0..LISTEN_PER_TURN {
            let Ok((len, from)) = listener.recv_from(datagram) else {
                return;
            };
            if len > MAX_DATAGRAM || !is_lan(from.ip()) || from.port() != port {
                continue;
            }
            if let Some(ip) = ipv4(from.ip()) {
                self.discovered(&datagram[..len], ip);
            }
        }
    }

    /// Asks the LAN for JTunnel senders, from the receive socket.
    fn query(&self) {
        let Some(to) = self.discover else {
            return;
        };
        let mut out = [0_u8; 64];
        if let Some(len) = dnssd::write_query(&mut out) {
            // A network with no route to the group fails here; the next query tries
            // again.
            let _ = self.socket.send_to(&out[..len], to);
        }
    }

    /// The listed senders as the list's clock counts: milliseconds of media time.
    fn now_ms(&self) -> u64 {
        self.now_ns() / 1_000_000
    }

    /// Forgets the senders not heard lately, and says so if any went.
    fn expire(&self) {
        let now = self.now_ms();
        self.data.expire(now);
        let mut directory = self
            .directory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = directory.len();
        directory.expire(now);
        let gone = directory.len() != before;
        drop(directory);
        if gone {
            self.changed();
        }
    }

    /// Tells the host the senders heard changed, without waiting.
    fn changed(&self) {
        if let Some(changed) = &self.changed {
            // Full means a change is already waiting to be taken; that one covers this.
            let _ = changed.try_send(());
        }
    }

    /// Takes an mDNS answer from `from`'s address: the senders it announces join the
    /// list, or leave it on a goodbye.
    fn discovered(&self, datagram: &[u8], from: Ipv4Addr) {
        let Ok(announcements) = dnssd::parse_announcements(datagram) else {
            self.counters.malformed.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if announcements.is_empty() {
            return;
        }
        let now = self.now_ms();
        let mut directory = self
            .directory
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let before = directory.senders();
        let room = MAX_LISTED.saturating_sub(directory.len()).min(
            MAX_LISTED_PER_HOST
                .saturating_sub(before.iter().filter(|s| *s.address.ip() == from).count()),
        );
        // A full list still takes refreshes and goodbyes of the senders on it.
        let mut fresh = 0;
        let taken: Vec<_> = announcements
            .into_iter()
            .filter(|a| {
                let known = before.iter().any(|s| {
                    s.address.port() == a.port
                        && *s.address.ip() == from
                        && s.name.eq_ignore_ascii_case(&a.name)
                });
                if known || a.ttl == 0 {
                    return true;
                }
                fresh += 1;
                fresh <= room
            })
            .collect();
        directory.observe(from, &taken, now);
        let after = directory.senders();
        drop(directory);
        let moved = before.len() != after.len()
            || before
                .iter()
                .zip(&after)
                .any(|(a, b)| a.name != b.name || a.address != b.address);
        if moved {
            self.changed();
        }
    }

    /// How long to wait for a datagram: until the next frame is due, within bounds.
    fn wait(&self) -> Duration {
        let now = self.now_ns();
        self.streams
            .iter()
            .filter(|s| s.handler.is_some())
            .filter_map(|s| s.playout.next_due_ns())
            .min()
            .map_or(MAX_WAIT, |due| {
                Duration::from_nanos(due.saturating_sub(now))
            })
            .clamp(MIN_WAIT, MAX_WAIT)
    }

    fn send_all(&self, write: impl Fn(&mut [u8], &[u8]) -> Option<usize>) {
        let mut out = [0_u8; 64];
        for sender in self.senders.iter() {
            if let Some(len) = write(&mut out, sender.accepted.name.as_bytes()) {
                // ADR-0123 §2: only to LAN addresses, which `AcceptedSender` ensures.
                let _ = self.socket.send_to(&out[..len], sender.accepted.addr);
            }
        }
    }

    /// Sends each sender its modulation params' names (ADR-0181) beside its keepalive,
    /// so a lost packet is put right half a second later: while the collection names
    /// any, and a few times more with none once the last one goes.
    fn send_names(&self) {
        let mut out = [0_u8; wire::MAX_PACKET_BYTES];
        let none = vec![String::new(); wire::MOD_SLOTS];
        for sender in self.senders.iter() {
            let len = {
                let mut naming = sender.naming.lock().unwrap_or_else(PoisonError::into_inner);
                if naming.names.is_empty() {
                    if naming.clearing == 0 {
                        continue;
                    }
                    naming.clearing -= 1;
                    wire::write_names(&mut out, &none)
                } else {
                    wire::write_names(&mut out, &naming.names)
                }
            };
            if let Some(len) = len {
                // ADR-0123 §2: only to LAN addresses, which `AcceptedSender` ensures.
                let _ = self.socket.send_to(&out[..len], sender.accepted.addr);
            }
        }
    }

    fn commands(&mut self) {
        loop {
            match self.inbox.try_recv() {
                Ok(Command::Open {
                    sender,
                    id,
                    rate,
                    lead_ns,
                    handler,
                }) => {
                    if let Some(stream) = self.streams.get_mut(sender) {
                        stream.playout.set_lead_ns(lead_ns);
                        // `open` lets one stream record a sender at a time, so this
                        // replaces only a closed one whose close is still queued.
                        stream.handler = Some(Handler { id, rate, handler });
                    }
                }
                Ok(Command::Close { sender, id }) => {
                    if let Some(stream) = self.streams.get_mut(sender)
                        && stream.handler.as_ref().is_some_and(|h| h.id == id)
                    {
                        stream.handler = None;
                    }
                }
                Err(TryRecvError::Empty | TryRecvError::Disconnected) => return,
            }
        }
    }

    fn now_ns(&self) -> u64 {
        self.clock
            .now()
            .rescale(Timebase::NANOS, Rounding::Down)
            .map_or(0, |t| u64::try_from(t.ticks()).unwrap_or(0))
    }

    /// Takes a datagram of `len` bytes read into `datagram`.
    fn take(&mut self, datagram: &[u8], len: usize, from: SocketAddr, samples: &mut [f32]) {
        if len > MAX_DATAGRAM {
            // Cut short by the buffer: never parsed as if it were whole.
            self.counters.malformed.fetch_add(1, Ordering::Relaxed);
        } else {
            self.receive(&datagram[..len], from, samples);
        }
    }

    fn receive(&mut self, datagram: &[u8], from: SocketAddr, samples: &mut [f32]) {
        let counters = &self.counters;
        if !is_lan(from.ip()) {
            counters.outside_lan.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let Some(index) = self
            .senders
            .iter()
            .position(|s| same(s.accepted.addr, from))
        else {
            if let Some(discover) = self.discover
                && from.port() == discover.port()
                && let Some(ip) = ipv4(from.ip())
            {
                self.discovered(datagram, ip);
                return;
            }
            counters.unaccepted.fetch_add(1, Ordering::Relaxed);
            return;
        };
        if datagram.len() > wire::MAX_PACKET_BYTES {
            // Longer than a packet may be: never parsed as if it were one.
            counters.malformed.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let (header, frames) = match wire::parse(datagram) {
            Ok(Packet::Audio { header, frames }) => (header, frames),
            Ok(Packet::State(piece)) => {
                self.state(index, &piece);
                return;
            }
            // A subscribe or bye is a receiver's, never a sender's.
            _ => {
                counters.malformed.fetch_add(1, Ordering::Relaxed);
                return;
            }
        };
        self.senders[index]
            .rate
            .store(header.sample_rate, Ordering::Release);
        let arrival = self.now_ns();
        let stream = &mut self.streams[index];
        // Oldest first: the redundant copy of the frame before, then the newest.
        for frame in frames.iter().rev().flatten() {
            let decoded = match header.codec {
                Codec::Pcm24 => wire::decode_pcm24(frame.audio, samples),
                // A redundant copy of a frame already decoded is pushed with no samples:
                // the playout holds the decoded one, and takes the copy as a repeat. A
                // refused frame is held as silence, its events kept.
                Codec::Opus => match stream.opus.decode(&header, frame, samples) {
                    Decoded::Samples(n) => n,
                    Decoded::Skipped => 0,
                    Decoded::Refused => {
                        counters.unsupported.fetch_add(1, Ordering::Relaxed);
                        0
                    }
                },
                Codec::None => 0,
            };
            stream
                .playout
                .push(&header, frame, &samples[..decoded], arrival);
        }
    }

    /// Takes one state piece from the sender at `index` (ADR-0171 decision 1).
    fn state(&mut self, index: usize, piece: &wire::StatePiece<'_>) {
        let counters = &self.counters;
        let sender = &self.senders[index].accepted;
        if !sender.state {
            counters.state_off.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let now = self.now_ms();
        let stream = &mut self.streams[index];
        let mut pushed = stream.state.push(piece);
        if pushed.restarted {
            self.data.restart(&sender.name);
        }
        if pushed.step == StateStep::Repeat && !self.data.touch(&sender.name, piece.key, now) {
            // A resend of a message the live data no longer has (it expired after a gap,
            // or a stopped receiver forgot it): take it again, at once for one piece and
            // from the next resend round for more (#1597 review B1).
            stream.state.forget(piece.key);
            pushed = stream.state.push(piece);
        }
        if let StateStep::Whole(json) = pushed.step {
            // A DAW's own clock is the engine's tempo too (ADR-0304), heard as the audio
            // it plays beside: the playout's lead later.
            if piece.key == CLOCK_KEY
                && let Some(feed) = &stream.midi
                && let Some(reading) = daw_clock(&json, now, stream.playout.lead_ns() / 1_000_000)
            {
                feed.publish_tempo(&reading);
            }
            match self.data.put(&sender.name, piece.key, &json, now) {
                Ok(()) => {
                    counters.state.fetch_add(1, Ordering::Relaxed);
                }
                Err(refused) => {
                    counters.state_dropped.fetch_add(1, Ordering::Relaxed);
                    // Refused for room, it may fit on a later resend once room frees up;
                    // a message that isn't JSON never will.
                    if matches!(refused, DataRefused::TooManyKeys | DataRefused::TooLarge) {
                        stream.state.forget(piece.key);
                    }
                }
            }
        }
        let evicted = stream.state.evicted();
        if evicted != stream.evicted {
            counters
                .state_dropped
                .fetch_add(evicted - stream.evicted, Ordering::Relaxed);
            stream.evicted = evicted;
        }
    }

    fn play(&mut self) {
        let now = self.now_ns();
        for (index, stream) in self.streams.iter_mut().enumerate() {
            let rate = self.senders[index].rate.load(Ordering::Acquire);
            if let Some(handler) = &stream.handler
                && handler.rate != rate
            {
                // The stream changed rate: the input reopens at the new one.
                let mut gone = stream.handler.take();
                if let Some(h) = gone.as_mut() {
                    h.handler.on_error(&PlatformError::DeviceLost {
                        what: format!("the JTunnel sender `{}`", self.senders[index].accepted.name),
                        reason: format!("its stream changed rate to {rate} Hz"),
                    });
                }
                drop(gone);
            }
            while let Some(due) = stream.playout.pop(now) {
                // MIDI is drawn whether or not a source records the audio, stamped at
                // its sample within the frame.
                if let Some(feed) = &mut stream.midi {
                    // A frame the sender really sent keeps its held presses held; one
                    // concealed for a gap doesn't (ADR-0207).
                    if !due.concealed {
                        feed.alive(due.time_ns);
                    }
                    for (offset, event) in due.events() {
                        if let wire::Event::Midi(message) = event {
                            let ns = due.time_ns.saturating_add(
                                u64::from(offset) * 1_000_000_000 / u64::from(rate.max(1)),
                            );
                            feed.push(ns, &message);
                            self.counters.midi.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
                let Some(handler) = stream.handler.as_mut() else {
                    continue;
                };
                // A MIDI-only stream's frames carry no audio for the mixer.
                if due.samples.is_empty() {
                    continue;
                }
                self.counters.played.fetch_add(1, Ordering::Relaxed);
                if due.concealed {
                    self.counters.concealed.fetch_add(1, Ordering::Relaxed);
                }
                let time = i64::try_from(due.time_ns)
                    .ok()
                    .map(|ns| MediaTime::new(ns, Timebase::NANOS));
                handler.handler.on_packet(&AudioPacket {
                    samples: due.samples,
                    device_position: due.position,
                    time,
                    flags: AudioPacketFlags {
                        discontinuity: due.discontinuity,
                        silent: due.concealed,
                    },
                });
            }
            self.senders[index].seen.publish(stream, now);
        }
    }
}

/// The receive socket, bound to `bind`, with a buffer of [`RECV_BUFFER`] if the system
/// allows it: one it refuses leaves the system's own, which is logged, since a heavy
/// sender then loses packets in bursts.
///
/// # Errors
/// The socket could not be made or bound.
fn receive_socket(bind: SocketAddr) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::for_address(bind), Type::DGRAM, Some(Protocol::UDP))?;
    if let Err(error) = socket.set_recv_buffer_size(RECV_BUFFER) {
        tracing::warn!(%error, "could not enlarge the JTunnel receive buffer; a heavy sender may lose packets");
    }
    socket.bind(&bind.into())?;
    tracing::debug!(
        asked = RECV_BUFFER,
        got = socket.recv_buffer_size().unwrap_or(0),
        "JTunnel receive buffer"
    );
    Ok(socket.into())
}

/// The mDNS listener for `group` (ADR-0123 §3): a non-blocking UDP socket on any IPv4
/// interface at the group's port, sharing it with the system's own mDNS responder
/// (Bonjour, Avahi, Windows' DNS client), as every mDNS program does, and joined to the
/// group on the default interface. A group that can't be joined (no multicast route)
/// leaves a socket that hears only what is sent to this machine directly.
///
/// # Errors
/// The socket could not be made, set up or bound.
pub(crate) fn mdns_listener(group: SocketAddrV4) -> io::Result<UdpSocket> {
    use socket2::{Domain, Protocol, Socket, Type};
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    // macOS's responder holds the port with SO_REUSEPORT, so a second socket needs it
    // too; Linux shares it with either.
    #[cfg(all(
        unix,
        not(any(target_os = "solaris", target_os = "illumos", target_os = "cygwin"))
    ))]
    socket.set_reuse_port(true)?;
    socket.bind(&SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), group.port()).into())?;
    if let Err(error) = socket.join_multicast_v4(group.ip(), &Ipv4Addr::UNSPECIFIED) {
        tracing::warn!(%group, %error, "could not join the mDNS group; JTunnel senders may not be listed");
    }
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// `ip` as IPv4, whether or not it came mapped into IPv6.
fn ipv4(ip: IpAddr) -> Option<Ipv4Addr> {
    match ip {
        IpAddr::V4(v4) => Some(v4),
        IpAddr::V6(v6) => v6.to_ipv4_mapped(),
    }
}

/// `value`, or 0 if it isn't finite.
fn finite(value: f32) -> jstream_protocol::Finite32 {
    jstream_protocol::Finite32::new(value).unwrap_or_default()
}

/// Whether a datagram from `from` is from the sender at `addr`: the same IPv4 address
/// whether or not it came mapped into IPv6, and the same port.
fn same(addr: SocketAddr, from: SocketAddr) -> bool {
    let plain = |ip: IpAddr| match ip {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map_or(IpAddr::V6(v6), IpAddr::V4),
        v4 => v4,
    };
    addr.port() == from.port() && plain(addr.ip()) == plain(from.ip())
}

/// The state key a JTunnel sender puts its host's transport in, about 30 times a second
/// (ADR-0171 context): tempo, playing, beats and time signature.
pub(crate) const CLOCK_KEY: &str = "clock";

/// How far a DAW clock's reading carries on past its beat, in seconds of its tempo: a
/// few of its messages, so one lost message doesn't stall a beat, and a sender that
/// stops sending holds soon after (ADR-0304).
const DAW_CLOCK_REACH_SECONDS: f64 = 0.15;

/// The tempo a `clock` message gives, read at `at_ms` and heard `lead_ms` later, as the
/// audio sent with it is: its beat moved back by the lead while it plays, so the song's
/// position runs with what is heard. `None` for a message that isn't a clock JStream can
/// use (`available` false, or no tempo or beats).
pub(crate) fn daw_clock(json: &[u8], at_ms: u64, lead_ms: u64) -> Option<TempoReading> {
    let value: serde_json::Value = serde_json::from_slice(json).ok()?;
    if value.get("available").and_then(serde_json::Value::as_bool) == Some(false) {
        return None;
    }
    let number = |name: &str| value.get(name).and_then(serde_json::Value::as_f64);
    let bpm = number("tempo").filter(|t| t.is_finite() && *t > 0.0 && *t <= 1_000.0)?;
    let beats = number("beats").filter(|b| b.is_finite())?;
    let playing = value
        .get("playing")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false);
    // A beat is the signature's unit: a bar of 6/8 is three quarter notes.
    let bar = value
        .get("timeSignature")
        .and_then(serde_json::Value::as_array)
        .and_then(|sig| {
            let num = sig.first()?.as_f64()?;
            let den = sig.get(1)?.as_f64()?;
            (num >= 1.0 && den >= 1.0 && num <= 64.0 && den <= 64.0).then(|| num * 4.0 / den)
        })
        .unwrap_or(jstream_sources::DEFAULT_BAR);
    let lead = if playing {
        lead_ms as f64 * bpm / 60_000.0
    } else {
        0.0
    };
    Some(TempoReading {
        at_ms,
        clock_ms: Some(at_ms),
        bpm: Some(bpm),
        playing,
        beat: (beats - lead).max(0.0),
        reach: DAW_CLOCK_REACH_SECONDS * bpm / 60.0,
        bar,
    })
}

#[cfg(test)]
mod tests;
