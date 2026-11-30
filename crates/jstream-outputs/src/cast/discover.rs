//! Finding Cast devices: a one-shot mDNS query for `_googlecast._tcp.local` from an
//! ordinary UDP port, and the answers devices send straight back to it.
//!
//! The query goes out once a second for as long as the scan runs, since a datagram can
//! be lost. It goes out on the interface the system routes the mDNS group through, so a
//! machine on several networks finds the devices on that one. Nothing is announced.

use std::collections::BTreeMap;
use std::io;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use jstream_cast::dnssd::{self, Device, MDNS_GROUP, MDNS_PORT};

use super::CastError;

/// How often a scan repeats its query.
const REQUERY_EVERY: Duration = Duration::from_secs(1);

/// Every device that answers within `timeout`, by ID, sorted by name.
pub fn scan(timeout: Duration) -> Result<Vec<Device>, CastError> {
    let mut found = BTreeMap::new();
    run(timeout, |d| {
        found.insert(d.id.clone(), d);
        false
    })?;
    let mut devices: Vec<Device> = found.into_values().collect();
    devices.sort_by_key(|d| d.name.to_lowercase());
    Ok(devices)
}

/// The device with this ID, as soon as it answers, or [`CastError::NotFound`] after
/// `timeout`.
pub fn find(id: &str, timeout: Duration) -> Result<Device, CastError> {
    let mut hit = None;
    run(timeout, |d| {
        if d.id == id {
            hit = Some(d);
            true
        } else {
            false
        }
    })?;
    hit.ok_or_else(|| CastError::NotFound(id.to_owned()))
}

/// Queries until `timeout` or until `each` returns `true` for a device.
fn run(timeout: Duration, mut each: impl FnMut(Device) -> bool) -> Result<(), CastError> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))
        .map_err(|e| CastError::io("opening the mDNS query socket", e))?;
    socket
        .set_multicast_ttl_v4(255)
        .map_err(|e| CastError::io("setting the mDNS TTL", e))?;
    let mut query = [0u8; 64];
    let len = dnssd::write_query(&mut query).unwrap_or(0);
    let group = SocketAddrV4::new(MDNS_GROUP, MDNS_PORT);
    let deadline = Instant::now() + timeout;
    let mut next_query = Instant::now();
    let mut buf = [0u8; 9000];
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Ok(());
        }
        if now >= next_query {
            if let Err(e) = socket.send_to(&query[..len], group) {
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

    #[test]
    fn a_device_that_never_answers_is_not_found() {
        // Whatever the network, no device has this ID.
        let err = find("no-such-device-id", Duration::from_millis(50)).unwrap_err();
        assert!(matches!(err, CastError::NotFound(id) if id == "no-such-device-id"));
    }
}
