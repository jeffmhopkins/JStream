//! Bytes from a Cast device, read as JStream reads them: the control channel's stream of
//! length-prefixed `CastMessage`s, each handed to a sender session and read as a device
//! authentication answer, and an mDNS answer about `_googlecast._tcp` devices.
//!
//! None may panic. A message that decodes encodes back to a body that decodes to the
//! same message.

#![no_main]

use std::net::{Ipv4Addr, SocketAddrV4};

use jstream_cast::frame::{CastMessage, FrameReader};
use jstream_cast::session::{Session, SessionConfig};
use jstream_cast::{auth, dnssd};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = dnssd::parse_answer(data, SocketAddrV4::new(Ipv4Addr::new(192, 168, 1, 2), 5353));

    let mut session = Session::new(SessionConfig {
        sender_id: "sender-jstream".into(),
        url: "http://192.168.1.10:40000/t/live.m3u8".into(),
        title: "JStream".into(),
    });
    session.set_media_ready();
    session.start(0);
    let mut reader = FrameReader::new();
    reader.push(data);
    let mut now = 0;
    while let Ok(Some(msg)) = reader.next_message() {
        let again = CastMessage::decode(&msg.encode()).expect("an encoded message decodes");
        assert_eq!(again, msg);
        // Every signature "verifies", so the certificates and the chain are read through.
        let _ = auth::authenticate(
            &msg,
            data,
            &[0; auth::NONCE_LEN],
            0,
            &auth::CAST_ROOTS,
            &|_, _, _, _| true,
        );
        now += 1_000;
        session.on_message(&msg, now);
        session.tick(now);
    }
    session.stop();
});
