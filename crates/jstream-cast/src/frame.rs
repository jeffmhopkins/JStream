//! The Cast v2 wire format: a `CastMessage` protobuf, sent with a 4-byte big-endian
//! length in front of it.
//!
//! The protobuf has seven fields, all of them small, so it is written and read here by
//! hand rather than through a protobuf code generator:
//!
//! | # | Field | Type |
//! |---|---|---|
//! | 1 | `protocol_version` | enum, always `CASTV2_1_0` (0) |
//! | 2 | `source_id` | string |
//! | 3 | `destination_id` | string |
//! | 4 | `namespace` | string |
//! | 5 | `payload_type` | enum: `STRING` (0) or `BINARY` (1) |
//! | 6 | `payload_utf8` | string, with `STRING` |
//! | 7 | `payload_binary` | bytes, with `BINARY` |
//!
//! A message is at most [`MAX_MESSAGE`] bytes, the limit Cast devices themselves keep,
//! so a hostile peer can't make the reader hold more than that.

use std::fmt;

/// The largest message body either side sends, in bytes (64 KiB).
pub const MAX_MESSAGE: usize = 64 * 1024;

/// What a message carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Payload {
    /// A UTF-8 string, which every namespace JStream uses holds as a JSON object.
    Utf8(String),
    /// Raw bytes, which only device authentication uses.
    Binary(Vec<u8>),
}

/// One Cast v2 message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CastMessage {
    /// Who sent it: a sender ID such as `sender-0`, or a receiver's transport ID.
    pub source: String,
    /// Who it is for: `receiver-0` (the device itself) or an app's transport ID.
    pub destination: String,
    /// The namespace, such as `urn:x-cast:com.google.cast.tp.heartbeat`.
    pub namespace: String,
    /// The body.
    pub payload: Payload,
}

/// Why bytes from the device aren't a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FrameError {
    /// The length prefix is over [`MAX_MESSAGE`].
    TooLarge(usize),
    /// The protobuf ends inside a field, or a varint runs past ten bytes.
    Truncated,
    /// A field uses a wire type protobuf doesn't define (groups included).
    BadWireType(u8),
    /// A string field isn't UTF-8.
    NotUtf8,
    /// `protocol_version` isn't `CASTV2_1_0`, or `payload_type` is neither kind.
    Unsupported(&'static str),
    /// A required field is missing.
    Missing(&'static str),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(n) => write!(f, "cast message of {n} bytes is over {MAX_MESSAGE}"),
            Self::Truncated => f.write_str("cast message ends inside a field"),
            Self::BadWireType(t) => write!(f, "cast message has a field of wire type {t}"),
            Self::NotUtf8 => f.write_str("cast message has a string that isn't UTF-8"),
            Self::Unsupported(what) => write!(f, "cast message has an unsupported {what}"),
            Self::Missing(what) => write!(f, "cast message has no {what}"),
        }
    }
}

impl std::error::Error for FrameError {}

pub(crate) fn put_varint(out: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        out.push((v as u8) | 0x80);
        v >>= 7;
    }
    out.push(v as u8);
}

pub(crate) fn put_bytes(out: &mut Vec<u8>, field: u32, bytes: &[u8]) {
    put_varint(out, u64::from(field << 3 | 2));
    put_varint(out, bytes.len() as u64);
    out.extend_from_slice(bytes);
}

pub(crate) fn put_enum(out: &mut Vec<u8>, field: u32, v: u64) {
    put_varint(out, u64::from(field << 3));
    put_varint(out, v);
}

impl CastMessage {
    /// A message with a UTF-8 (JSON) body.
    pub fn utf8(
        source: impl Into<String>,
        destination: impl Into<String>,
        namespace: impl Into<String>,
        body: impl Into<String>,
    ) -> Self {
        Self {
            source: source.into(),
            destination: destination.into(),
            namespace: namespace.into(),
            payload: Payload::Utf8(body.into()),
        }
    }

    /// The protobuf body, without the length prefix.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(64 + self.namespace.len() + self.body_len());
        put_enum(&mut out, 1, 0);
        put_bytes(&mut out, 2, self.source.as_bytes());
        put_bytes(&mut out, 3, self.destination.as_bytes());
        put_bytes(&mut out, 4, self.namespace.as_bytes());
        match &self.payload {
            Payload::Utf8(s) => {
                put_enum(&mut out, 5, 0);
                put_bytes(&mut out, 6, s.as_bytes());
            }
            Payload::Binary(b) => {
                put_enum(&mut out, 5, 1);
                put_bytes(&mut out, 7, b);
            }
        }
        out
    }

    /// The message as it goes on the wire: length prefix, then [`encode`](Self::encode).
    pub fn to_frame(&self) -> Vec<u8> {
        let body = self.encode();
        let mut out = Vec::with_capacity(4 + body.len());
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(&body);
        out
    }

    fn body_len(&self) -> usize {
        match &self.payload {
            Payload::Utf8(s) => s.len(),
            Payload::Binary(b) => b.len(),
        }
    }

    /// Reads one protobuf body (without its length prefix). Unknown fields are skipped,
    /// as protobuf requires.
    pub fn decode(mut buf: &[u8]) -> Result<Self, FrameError> {
        let mut version = None;
        let mut source = None;
        let mut destination = None;
        let mut namespace = None;
        let mut kind = None;
        let mut utf8 = None;
        let mut binary = None;
        while !buf.is_empty() {
            let key = varint(&mut buf)?;
            let field = key >> 3;
            match (key & 7) as u8 {
                0 => {
                    let v = varint(&mut buf)?;
                    match field {
                        1 => version = Some(v),
                        5 => kind = Some(v),
                        _ => {}
                    }
                }
                2 => {
                    let len =
                        usize::try_from(varint(&mut buf)?).map_err(|_| FrameError::Truncated)?;
                    if len > buf.len() {
                        return Err(FrameError::Truncated);
                    }
                    let (bytes, rest) = buf.split_at(len);
                    buf = rest;
                    let text =
                        || String::from_utf8(bytes.to_vec()).map_err(|_| FrameError::NotUtf8);
                    match field {
                        2 => source = Some(text()?),
                        3 => destination = Some(text()?),
                        4 => namespace = Some(text()?),
                        6 => utf8 = Some(text()?),
                        7 => binary = Some(bytes.to_vec()),
                        _ => {}
                    }
                }
                1 => buf = buf.get(8..).ok_or(FrameError::Truncated)?,
                5 => buf = buf.get(4..).ok_or(FrameError::Truncated)?,
                t => return Err(FrameError::BadWireType(t)),
            }
        }
        match version {
            Some(0) => {}
            Some(_) => return Err(FrameError::Unsupported("protocol version")),
            None => return Err(FrameError::Missing("protocol version")),
        }
        let payload = match kind {
            Some(0) => Payload::Utf8(utf8.unwrap_or_default()),
            Some(1) => Payload::Binary(binary.unwrap_or_default()),
            Some(_) => return Err(FrameError::Unsupported("payload type")),
            None => return Err(FrameError::Missing("payload type")),
        };
        Ok(Self {
            source: source.ok_or(FrameError::Missing("source id"))?,
            destination: destination.ok_or(FrameError::Missing("destination id"))?,
            namespace: namespace.ok_or(FrameError::Missing("namespace"))?,
            payload,
        })
    }
}

pub(crate) fn varint(buf: &mut &[u8]) -> Result<u64, FrameError> {
    let mut v = 0u64;
    for i in 0..10 {
        let (&b, rest) = buf.split_first().ok_or(FrameError::Truncated)?;
        *buf = rest;
        v |= u64::from(b & 0x7f) << (7 * i);
        if b & 0x80 == 0 {
            return Ok(v);
        }
    }
    Err(FrameError::Truncated)
}

/// Whole messages from a byte stream that a read may split anywhere.
#[derive(Debug, Default)]
pub struct FrameReader {
    buf: Vec<u8>,
}

impl FrameReader {
    /// An empty reader.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds bytes read from the channel.
    pub fn push(&mut self, bytes: &[u8]) {
        self.buf.extend_from_slice(bytes);
    }

    /// The next whole message, `None` until one has fully arrived. After an error the
    /// stream is out of step and the connection should close.
    pub fn next_message(&mut self) -> Result<Option<CastMessage>, FrameError> {
        let Some(prefix) = self.buf.first_chunk::<4>() else {
            return Ok(None);
        };
        let len = u32::from_be_bytes(*prefix) as usize;
        if len > MAX_MESSAGE {
            return Err(FrameError::TooLarge(len));
        }
        if self.buf.len() < 4 + len {
            return Ok(None);
        }
        let msg = CastMessage::decode(&self.buf[4..4 + len]);
        self.buf.drain(..4 + len);
        msg.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ping() -> CastMessage {
        CastMessage::utf8(
            "sender-0",
            "receiver-0",
            "urn:x-cast:com.google.cast.tp.heartbeat",
            r#"{"type":"PING"}"#,
        )
    }

    #[test]
    fn a_message_round_trips() {
        let m = ping();
        assert_eq!(CastMessage::decode(&m.encode()), Ok(m));
        let b = CastMessage {
            payload: Payload::Binary(vec![1, 2, 3]),
            ..ping()
        };
        assert_eq!(CastMessage::decode(&b.encode()), Ok(b));
    }

    #[test]
    fn the_encoding_is_the_protobuf_bytes() {
        let m = CastMessage::utf8("s", "d", "n", "p");
        assert_eq!(
            m.encode(),
            [
                0x08, 0x00, 0x12, 1, b's', 0x1a, 1, b'd', 0x22, 1, b'n', 0x28, 0x00, 0x32, 1, b'p'
            ]
        );
    }

    #[test]
    fn unknown_fields_are_skipped() {
        let mut bytes = ping().encode();
        // field 9 varint, field 10 fixed64, field 11 bytes, field 12 fixed32
        bytes.extend_from_slice(&[0x48, 0x96, 0x01]);
        bytes.extend_from_slice(&[0x51, 0, 0, 0, 0, 0, 0, 0, 0]);
        bytes.extend_from_slice(&[0x5a, 2, 0xff, 0xff]);
        bytes.extend_from_slice(&[0x65, 0, 0, 0, 0]);
        assert_eq!(CastMessage::decode(&bytes), Ok(ping()));
    }

    #[test]
    fn bad_bodies_are_refused() {
        let good = ping().encode();
        assert_eq!(
            CastMessage::decode(&good[..good.len() - 1]),
            Err(FrameError::Truncated)
        );
        assert_eq!(
            CastMessage::decode(&[0x0b]),
            Err(FrameError::BadWireType(3))
        );
        assert_eq!(
            CastMessage::decode(&[0x08, 0x01]),
            Err(FrameError::Unsupported("protocol version"))
        );
        assert_eq!(
            CastMessage::decode(&[0x08, 0x00, 0x28, 0x00]),
            Err(FrameError::Missing("source id"))
        );
        assert_eq!(
            CastMessage::decode(&[
                0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff
            ]),
            Err(FrameError::Truncated)
        );
        assert_eq!(
            CastMessage::decode(&[0x08, 0x00, 0x12, 1, 0xff]),
            Err(FrameError::NotUtf8)
        );
    }

    #[test]
    fn the_reader_reassembles_split_frames() {
        let mut stream = ping().to_frame();
        stream.extend(ping().to_frame());
        let mut r = FrameReader::new();
        let mut got = Vec::new();
        for b in &stream {
            r.push(std::slice::from_ref(b));
            while let Some(m) = r.next_message().unwrap() {
                got.push(m);
            }
        }
        assert_eq!(got, [ping(), ping()]);
    }

    #[test]
    fn the_reader_refuses_an_oversized_frame_before_it_arrives() {
        let mut r = FrameReader::new();
        r.push(&((MAX_MESSAGE as u32) + 1).to_be_bytes());
        assert_eq!(r.next_message(), Err(FrameError::TooLarge(MAX_MESSAGE + 1)));
    }
}
