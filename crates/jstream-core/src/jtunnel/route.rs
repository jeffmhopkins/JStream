//! Which local address the receive socket binds when the host names none: the address of
//! the interface that routes to the accepted senders, so a datagram that comes in on
//! another interface (one a host beyond the LAN can reach, sent with a spoofed private
//! source) is addressed to an address the socket isn't bound to, and never reaches it.
//!
//! The route is asked of the system the way every UDP program can: a throwaway socket on
//! any interface is connected to the sender (which sends nothing) and its local address
//! read. The thread asks again every `QUERY_EVERY`, so a new DHCP lease or a network
//! switched follows on its own.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

/// The local IPv4 address the system routes to `to` from, or `None` with no route (no
/// network yet, or none that reaches it).
fn route_from(to: SocketAddr) -> Option<Ipv4Addr> {
    let probe = UdpSocket::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0)).ok()?;
    probe.connect(to).ok()?;
    match probe.local_addr().ok()?.ip() {
        IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        IpAddr::V4(_) | IpAddr::V6(_) => None,
    }
}

/// The address to bind for receiving from `targets`, given each one's route (`None`
/// where there is none):
/// - every target with a route goes out of one address: that address;
/// - none has a route: loopback, which nothing beyond this machine reaches, until the
///   next look finds one;
/// - they go out of different addresses (senders on two networks): every interface,
///   since one socket binds one address, and the source check alone guards it.
pub(crate) fn pick(routes: impl IntoIterator<Item = Option<Ipv4Addr>>) -> Ipv4Addr {
    let mut found: Option<Ipv4Addr> = None;
    for ip in routes.into_iter().flatten() {
        match found {
            None => found = Some(ip),
            Some(other) if other == ip => {}
            Some(_) => return Ipv4Addr::UNSPECIFIED,
        }
    }
    found.unwrap_or(Ipv4Addr::LOCALHOST)
}

/// The address to bind for receiving from `targets`, asked of the system now.
pub(crate) fn bind_for(targets: &[SocketAddr]) -> Ipv4Addr {
    pick(targets.iter().map(|&to| route_from(to)))
}

#[cfg(test)]
mod tests {
    use super::{bind_for, pick};
    use std::net::Ipv4Addr;

    #[test]
    fn one_route_is_bound_and_two_fall_back_to_every_interface() {
        let lan = Ipv4Addr::new(192, 168, 1, 20);
        let other = Ipv4Addr::new(10, 0, 0, 5);
        assert_eq!(pick([Some(lan), Some(lan)]), lan);
        // A sender with no route doesn't widen the bind.
        assert_eq!(pick([None, Some(lan)]), lan);
        assert_eq!(pick([Some(lan), Some(other)]), Ipv4Addr::UNSPECIFIED);
        assert_eq!(pick([None, None]), Ipv4Addr::LOCALHOST);
        assert_eq!(pick([]), Ipv4Addr::LOCALHOST);
    }

    #[test]
    fn a_sender_on_loopback_is_received_on_loopback() {
        let sender = "127.0.0.1:5004".parse().expect("an address");
        assert_eq!(bind_for(&[sender]), Ipv4Addr::LOCALHOST);
    }
}
