//! Finding Cast devices: a one-shot mDNS query for `_googlecast._tcp.local` from an
//! ordinary UDP port, and the answers devices send straight back to it.
//!
//! The query goes out once a second for as long as the scan runs, since a datagram can
//! be lost. It goes out on the interface the system routes the mDNS group through, so a
//! machine on several networks finds the devices on that one. Nothing is announced.
//!
//! The query goes where the caller says: [`MDNS`] for the network, or a unicast address,
//! where a test's fake device answers on loopback without the system's multicast.

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use jstream_cast::dnssd::{self, Device, MDNS_GROUP, MDNS_PORT};

use super::CastError;

/// The mDNS group, where a scan of the network asks.
pub const MDNS: SocketAddrV4 = SocketAddrV4::new(MDNS_GROUP, MDNS_PORT);

/// How often a scan repeats its query.
const REQUERY_EVERY: Duration = Duration::from_secs(1);

/// Every device that answers a query sent to `to` within `timeout`, by ID, sorted by
/// name.
pub fn scan(to: SocketAddrV4, timeout: Duration) -> Result<Vec<Device>, CastError> {
    let mut found = BTreeMap::new();
    run(to, timeout, |d| {
        found.insert(d.id.clone(), d);
        false
    })?;
    let mut devices: Vec<Device> = found.into_values().collect();
    devices.sort_by_key(|d| d.name.to_lowercase());
    Ok(devices)
}

/// The device with this ID, as soon as it answers a query sent to `to`, or
/// [`CastError::NotFound`] after `timeout`.
pub fn find(to: SocketAddrV4, id: &str, timeout: Duration) -> Result<Device, CastError> {
    let mut hit = None;
    run(to, timeout, |d| {
        if d.id == id {
            hit = Some(d);
            true
        } else {
            false
        }
    })?;
    hit.ok_or_else(|| CastError::NotFound(id.to_owned()))
}

/// Queries `to` until `timeout` or until `each` returns `true` for a device.
fn run(
    to: SocketAddrV4,
    timeout: Duration,
    mut each: impl FnMut(Device) -> bool,
) -> Result<(), CastError> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .map_err(|e| CastError::io("opening the mDNS query socket", e))?;
    socket
        .set_multicast_ttl_v4(255)
        .map_err(|e| CastError::io("setting the mDNS TTL", e))?;
    let mut query = [0u8; 64];
    let len = dnssd::write_query(&mut query).unwrap_or(0);
    let deadline = Instant::now() + timeout;
    let mut next_query = Instant::now();
    let mut buf = [0u8; 9000];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        if now >= next_query {
            if let Err(e) = socket.send_to(&query[..len], to) {
                // No route to the group (no network): the scan finds nothing.
                tracing::warn!(error = %e, "sending the Cast mDNS query");
                return Ok(());
            }
            next_query = now + REQUERY_EVERY;
        }
        let wait = deadline.min(next_query).saturating_duration_since(now);
        socket
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))))
            .map_err(|e| CastError::io("setting the mDNS read timeout", e))?;
        match socket.recv_from(&mut buf) {
            Ok((n, SocketAddr::V4(from))) => match dnssd::parse_answer(&buf[..n], from) {
                Ok(devices) => {
                    for d in devices {
                        if each(d) {
                            return Ok(());
                        }
                    }
                }
                Err(e) => tracing::debug!(error = %e, %from, "ignoring an mDNS answer"),
            },
            Ok(_) => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) => {}
            Err(e) => return Err(CastError::io("reading mDNS answers", e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        out.extend_from_slice(&[0x80, 0x01, 0, 0, 0, 120]);
        out.extend_from_slice(&u16::try_from(data.len()).expect("short").to_be_bytes());
        out.extend_from_slice(data);
    }

    /// A device's answer with no A record: PTR, SRV on `port`, and TXT naming it, so
    /// its address is the one the answer came from.
    fn answer(id: &str, name: &str, port: u16) -> Vec<u8> {
        let instance = format!("Fake-{id}.{}", dnssd::SERVICE);
        let mut out = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 2];
        let mut ptr = Vec::new();
        put_name(&mut ptr, &instance);
        put_record(&mut out, dnssd::SERVICE, 12, &ptr);
        let mut srv = vec![0, 0, 0, 0];
        srv.extend_from_slice(&port.to_be_bytes());
        put_name(&mut srv, "fake.local");
        put_record(&mut out, &instance, 33, &srv);
        let mut txt = Vec::new();
        for entry in [format!("id={id}"), format!("fn={name}")] {
            txt.push(u8::try_from(entry.len()).expect("a short entry"));
            txt.extend_from_slice(entry.as_bytes());
        }
        put_record(&mut out, &instance, 16, &txt);
        out
    }

    #[test]
    fn a_device_that_never_answers_is_not_found() {
        // Whatever the network, no device has this ID.
        let err = find(MDNS, "no-such-device-id", Duration::from_millis(50)).unwrap_err();
        assert!(matches!(err, CastError::NotFound(id) if id == "no-such-device-id"));
    }

    #[test]
    fn a_device_answering_on_loopback_is_found_there() {
        // A responder on loopback answers the query straight back, as a device does.
        let responder = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).expect("a responder");
        let SocketAddr::V4(at) = responder.local_addr().expect("its address") else {
            unreachable!("bound to an IPv4 address");
        };
        let answering = std::thread::spawn(move || {
            let mut buf = [0u8; 512];
            let (_, from) = responder.recv_from(&mut buf).expect("the query");
            responder
                .send_to(&answer("loop-id", "Loop TV", 8009), from)
                .expect("the answer");
        });
        let device = find(at, "loop-id", Duration::from_secs(5)).expect("found on loopback");
        answering.join().expect("the responder");
        assert_eq!(device.name, "Loop TV");
        assert_eq!(device.addr, SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8009));
    }
}
