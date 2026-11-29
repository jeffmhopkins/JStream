//! Finding Cast devices: the mDNS / DNS-SD query for `_googlecast._tcp.local` and the
//! answers to it.
//!
//! The engine sends [`write_query`]'s datagram to the mDNS group from an ordinary UDP
//! port, a one-shot query (RFC 6762 §5.1), so devices answer straight to that port and
//! JStream needs neither port 5353 nor a multicast membership. It announces nothing
//! (ADR-0281).
//!
//! A device answers with a PTR record naming its instance, an SRV record with its port
//! and host name, a TXT record and usually an A record for the host. The TXT keys used
//! are `id` (the device's stable ID, which a cast output is paired to), `fn` (the name
//! the person gave it) and `md` (its model). The address is the A record's, else the
//! datagram's source.
//!
//! This module builds and parses the datagrams; it opens no socket.

use std::fmt;
use std::net::{Ipv4Addr, SocketAddrV4};

/// The DNS-SD service Cast devices announce.
pub const SERVICE: &str = "_googlecast._tcp.local";
/// mDNS's IPv4 multicast group.
pub const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// mDNS's port.
pub const MDNS_PORT: u16 = 5353;
/// The Cast control channel's usual port, when an answer has no SRV record.
pub const CAST_PORT: u16 = 8009;

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_SRV: u16 = 33;
const CLASS_IN: u16 = 1;
/// The most labels a name may have, and the most compression pointers followed, so a
/// hostile packet can't loop.
const MAX_LABELS: usize = 128;
/// The most records a message may declare.
const MAX_RECORDS: u32 = 256;
/// The longest a device's name or ID may be, in bytes; longer values are cut at a
/// character boundary.
pub const MAX_TEXT: usize = 128;

/// Why a datagram isn't an mDNS answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DnsError {
    /// The datagram ends inside a header, name or record.
    Truncated,
    /// A name loops, is too long, or uses a label type DNS doesn't define.
    BadName,
    /// The header declares more records than [`MAX_RECORDS`].
    TooManyRecords,
}

impl fmt::Display for DnsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Truncated => "mDNS answer ends early",
            Self::BadName => "mDNS answer has a bad name",
            Self::TooManyRecords => "mDNS answer declares too many records",
        })
    }
}

impl std::error::Error for DnsError {}

/// A Cast device that answered.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Device {
    /// The device's stable ID (TXT `id`), or the instance name when it has none.
    pub id: String,
    /// The name the person gave it (TXT `fn`), or the instance name.
    pub name: String,
    /// Its model (TXT `md`), empty when it doesn't say.
    pub model: String,
    /// Where its Cast control channel is.
    pub addr: SocketAddrV4,
}

/// Writes the query into `out`: one PTR question for [`SERVICE`]. Returns its length, or
/// `None` if `out` is too small (40 bytes is enough).
pub fn write_query(out: &mut [u8]) -> Option<usize> {
    let mut q = Vec::with_capacity(40);
    q.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    for label in SERVICE.split('.') {
        q.push(label.len() as u8);
        q.extend_from_slice(label.as_bytes());
    }
    q.push(0);
    q.extend_from_slice(&TYPE_PTR.to_be_bytes());
    q.extend_from_slice(&CLASS_IN.to_be_bytes());
    out.get_mut(..q.len())?.copy_from_slice(&q);
    Some(q.len())
}

fn be16(msg: &[u8], at: usize) -> Result<u16, DnsError> {
    msg.get(at..at + 2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .ok_or(DnsError::Truncated)
}

/// Reads the name at `at`, lowercased and dotted, and returns it with the offset just
/// past it in the record (not past any pointer target).
fn read_name(msg: &[u8], mut at: usize) -> Result<(String, usize), DnsError> {
    let mut name = String::new();
    let mut end = None;
    for _ in 0..MAX_LABELS {
        let len = *msg.get(at).ok_or(DnsError::Truncated)?;
        match len & 0xc0 {
            0x00 => {
                if len == 0 {
                    return Ok((name, end.unwrap_or(at + 1)));
                }
                let label = msg
                    .get(at + 1..at + 1 + len as usize)
                    .ok_or(DnsError::Truncated)?;
                if !name.is_empty() {
                    name.push('.');
                }
                name.push_str(&String::from_utf8_lossy(label).to_ascii_lowercase());
                at += 1 + len as usize;
            }
            0xc0 => {
                let low = *msg.get(at + 1).ok_or(DnsError::Truncated)?;
                end.get_or_insert(at + 2);
                at = usize::from(len & 0x3f) << 8 | usize::from(low);
            }
            _ => return Err(DnsError::BadName),
        }
    }
    Err(DnsError::BadName)
}

/// One resource record's name, type and data span.
struct Rr {
    name: String,
    kind: u16,
    data: std::ops::Range<usize>,
}

fn records(msg: &[u8]) -> Result<Vec<Rr>, DnsError> {
    let count = |at| be16(msg, at).map(u32::from);
    let (qd, an, ns, ar) = (count(4)?, count(6)?, count(8)?, count(10)?);
    if qd + an + ns + ar > MAX_RECORDS {
        return Err(DnsError::TooManyRecords);
    }
    let mut at = 12;
    for _ in 0..qd {
        let (_, next) = read_name(msg, at)?;
        at = next + 4;
    }
    let mut out = Vec::new();
    for _ in 0..an + ns + ar {
        let (name, next) = read_name(msg, at)?;
        let kind = be16(msg, next)?;
        let len = usize::from(be16(msg, next + 8)?);
        let start = next + 10;
        if start + len > msg.len() {
            return Err(DnsError::Truncated);
        }
        out.push(Rr {
            name,
            kind,
            data: start..start + len,
        });
        at = start + len;
    }
    Ok(out)
}

fn clip(s: &str) -> String {
    if s.len() <= MAX_TEXT {
        return s.to_owned();
    }
    let mut end = MAX_TEXT;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_owned()
}

/// The Cast devices one answer datagram describes. `from` is the datagram's source.
/// Records for other services are ignored; a response (QR bit) is required.
pub fn parse_answer(datagram: &[u8], from: SocketAddrV4) -> Result<Vec<Device>, DnsError> {
    let flags = be16(datagram, 2)?;
    if flags & 0x8000 == 0 {
        return Ok(Vec::new());
    }
    let rrs = records(datagram)?;
    let suffix = format!(".{SERVICE}");
    let mut instances: Vec<String> = Vec::new();
    for rr in &rrs {
        if rr.kind == TYPE_PTR && rr.name == SERVICE {
            let (target, _) = read_name(datagram, rr.data.start)?;
            if target.ends_with(&suffix) && !instances.contains(&target) {
                instances.push(target);
            }
        }
    }
    let mut devices = Vec::new();
    for instance in instances {
        let label = instance[..instance.len() - suffix.len()].to_owned();
        let (mut port, mut host) = (CAST_PORT, None);
        let (mut id, mut name, mut model) = (None, None, String::new());
        for rr in rrs.iter().filter(|rr| rr.name == instance) {
            match rr.kind {
                TYPE_SRV => {
                    port = be16(datagram, rr.data.start + 4)?;
                    host = Some(read_name(datagram, rr.data.start + 6)?.0);
                }
                TYPE_TXT => {
                    let mut at = rr.data.start;
                    while at < rr.data.end {
                        let len = usize::from(datagram[at]);
                        let Some(entry) = datagram.get(at + 1..at + 1 + len) else {
                            return Err(DnsError::Truncated);
                        };
                        at += 1 + len;
                        let entry = String::from_utf8_lossy(entry);
                        if let Some((k, v)) = entry.split_once('=') {
                            match k.to_ascii_lowercase().as_str() {
                                "id" if !v.is_empty() => id = Some(clip(v)),
                                "fn" if !v.is_empty() => name = Some(clip(v)),
                                "md" => model = clip(v),
                                _ => {}
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let ip = host
            .and_then(|h| {
                rrs.iter()
                    .find(|rr| rr.kind == TYPE_A && rr.name == h && rr.data.len() == 4)
            })
            .map(|rr| {
                let d = &datagram[rr.data.clone()];
                Ipv4Addr::new(d[0], d[1], d[2], d[3])
            })
            .unwrap_or(*from.ip());
        devices.push(Device {
            id: id.unwrap_or_else(|| clip(&label)),
            name: name.unwrap_or_else(|| clip(&label)),
            model,
            addr: SocketAddrV4::new(ip, port),
        });
    }
    Ok(devices)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(out: &mut Vec<u8>, n: &str) {
        for l in n.split('.') {
            out.push(l.len() as u8);
            out.extend_from_slice(l.as_bytes());
        }
        out.push(0);
    }

    fn rr(out: &mut Vec<u8>, owner: &str, kind: u16, data: &[u8]) {
        name(out, owner);
        out.extend_from_slice(&kind.to_be_bytes());
        out.extend_from_slice(&[0x80, 0x01, 0, 0, 0, 120]);
        out.extend_from_slice(&(data.len() as u16).to_be_bytes());
        out.extend_from_slice(data);
    }

    fn answer(txt: &[&str], with_a: bool) -> Vec<u8> {
        let inst = "Chromecast-abc123._googlecast._tcp.local";
        let mut m = vec![
            0,
            0,
            0x84,
            0,
            0,
            0,
            0,
            1,
            0,
            0,
            0,
            if with_a { 3 } else { 2 },
        ];
        let mut ptr = Vec::new();
        name(&mut ptr, inst);
        rr(&mut m, SERVICE, TYPE_PTR, &ptr);
        let mut srv = vec![0, 0, 0, 0, 0x1f, 0x49];
        name(&mut srv, "abc123.local");
        rr(&mut m, inst, TYPE_SRV, &srv);
        let mut t = Vec::new();
        for e in txt {
            t.push(e.len() as u8);
            t.extend_from_slice(e.as_bytes());
        }
        rr(&mut m, inst, TYPE_TXT, &t);
        if with_a {
            rr(&mut m, "abc123.local", TYPE_A, &[192, 168, 1, 40]);
        }
        m
    }

    fn src() -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 99), 5353)
    }

    #[test]
    fn the_query_asks_for_the_cast_service() {
        let mut buf = [0u8; 64];
        let n = write_query(&mut buf).unwrap();
        assert_eq!(&buf[4..6], &[0, 1]);
        assert_eq!(&buf[13..24], b"_googlecast");
        assert_eq!(&buf[n - 4..n], &[0, 12, 0, 1]);
        assert_eq!(write_query(&mut [0u8; 8]), None);
    }

    #[test]
    fn an_answer_names_the_device() {
        let m = answer(
            &["id=4f1e9c", "fn=Living Room TV", "md=Chromecast", "ve=05"],
            true,
        );
        let d = parse_answer(&m, src()).unwrap();
        assert_eq!(
            d,
            [Device {
                id: "4f1e9c".into(),
                name: "Living Room TV".into(),
                model: "Chromecast".into(),
                addr: "192.168.1.40:8009".parse().unwrap(),
            }]
        );
    }

    #[test]
    fn without_an_address_record_the_source_is_used_and_without_txt_the_instance() {
        let m = answer(&[], false);
        let d = parse_answer(&m, src()).unwrap();
        assert_eq!(d[0].addr, "192.168.1.99:8009".parse().unwrap());
        assert_eq!(d[0].id, "chromecast-abc123");
        assert_eq!(d[0].name, "chromecast-abc123");
    }

    #[test]
    fn queries_and_other_services_give_nothing() {
        let mut buf = [0u8; 64];
        let n = write_query(&mut buf).unwrap();
        assert_eq!(parse_answer(&buf[..n], src()), Ok(Vec::new()));
        let mut m = answer(&["id=x"], true);
        // Rename the PTR's owner to another service: same length, different name.
        let at = m.windows(11).position(|w| w == b"_googlecast").unwrap();
        m[at..at + 11].copy_from_slice(b"_googlecasx");
        assert_eq!(parse_answer(&m, src()), Ok(Vec::new()));
    }

    #[test]
    fn hostile_answers_are_refused() {
        let m = answer(&["id=x"], true);
        for cut in 0..m.len() {
            let _ = parse_answer(&m[..cut], src());
        }
        assert_eq!(
            parse_answer(&m[..m.len() - 1], src()),
            Err(DnsError::Truncated)
        );
        // A name that points at itself.
        let mut lp = vec![0, 0, 0x84, 0, 0, 0, 0, 1, 0, 0, 0, 0];
        lp.extend_from_slice(&[0xc0, 12]);
        assert_eq!(parse_answer(&lp, src()), Err(DnsError::BadName));
        let many = [0, 0, 0x84, 0, 0, 1, 1, 0, 0, 0, 0, 0];
        assert_eq!(parse_answer(&many, src()), Err(DnsError::TooManyRecords));
    }

    #[test]
    fn long_names_are_cut_at_a_character() {
        let long = format!("fn={}", "é".repeat(100));
        let d = parse_answer(&answer(&["id=x", &long], true), src()).unwrap();
        assert_eq!(d[0].name.len(), MAX_TEXT);
    }
}
