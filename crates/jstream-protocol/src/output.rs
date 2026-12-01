//! Output configuration: what an output is and where it sends, as the collection stores
//! it (docs/ARCHITECTURE.md#data-model), and the stream key, which it never stores.
//!
//! An output's kind and target are collection state, changed by edits (`output.create`,
//! `output.set_target`, `output.delete`). Its stream key is a secret (R-SEC-001,
//! docs/RULES.md#R-SEC-001): it lives only in the OS credential store, so it is set by
//! an action (`output.set_key`) and never appears in the collection, in any result,
//! event or error, or in a `Debug` print. A read reports only whether a key is set.

use crate::filter::FilterChains;
use crate::id::{BusId, EncoderProfileId, OutputId, VideoMixId};
use schemars::JsonSchema;
use serde::de::{self, Unexpected, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;

/// What an output is and where it sends. Serialized with an internal `type` tag.
///
/// RTMP(S) to a generic URL or a YouTube broadcast, recording into a folder or to a
/// file, the virtual camera and a Google Cast device are configurable so far.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum OutputKind {
    /// A stream sent over RTMP or RTMPS.
    Rtmp {
        /// The ingest server it publishes to.
        target: RtmpTarget,
    },
    /// A recording on the engine's machine: into a folder, a new file each start (since
    /// 0.200, ADR-0262), or to one file.
    Record {
        /// Where the finished recordings go: with `folder`, the folder each start
        /// writes a new file into, else the one file the recording writes. An absolute
        /// path on the engine's machine.
        ///
        /// A folder output's start names its file `JStream_<date>_<time>.<ext>`
        /// (`JStream_2026-11-28_10-17-30.mp4`), stamped with the engine machine's local
        /// time when it starts, with `_2`, `_3`, … before the extension when that name
        /// or its `.part` name is taken, so a recording never overwrites an earlier one.
        /// The start makes the folder, and any missing parent, when it isn't there, and
        /// fails with `action_failed` when it can't, or can't write the file there. An
        /// empty `path` names the engine's own recordings folder: `JStream` in the
        /// person's Videos folder (`Movies` on macOS), and a start fails with
        /// `action_failed` on an engine that has none. Folder paths follow the file
        /// rules below, but may end in a separator or name a drive's root, and their
        /// last segment is not a file name, so only a DOS device name is refused there.
        ///
        /// Without `folder`: while recording, the file is written as
        /// `<path>.part` and renamed to `path` when the output stops. A recording never
        /// overwrites: `output.start` fails with `action_failed` when `path` or its
        /// `.part` name exists; `output.set_path` (since 0.74) points it at a new file.
        /// The engine rejects, with `invalid_argument`, an empty or relative path
        /// (absolute is `/…`, `\…`, `C:\…` or `C:/…`), one that starts with two
        /// separators (a Windows UNC or device path, `\\host\share\…`, `\\.\…` or
        /// `\\?\…`), one with `:` other than a drive letter's, `?`, `*`,
        /// control characters or a `..` segment, one that ends in a separator or names
        /// no file, and one whose file name is a DOS device name, in any case and with
        /// or without an extension (`NUL`, `nul.mp4`, `CON`, `PRN`, `AUX`, `COM1`,
        /// `LPT1`, …), which Windows opens in place of a file. `output.start` also fails
        /// when the path is not absolute on the engine's own machine.
        path: String,
        /// The file format.
        container: RecordContainer,
        /// Whether `path` is a folder that each start records a new file into (since
        /// 0.200, ADR-0262). Absent means `false`, a single file, as from a client or
        /// server older than 0.200, which reads a folder output's `path` as a file's.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        folder: bool,
    },
    /// The virtual camera: the program video, offered to other apps on the engine's
    /// machine as a webcam. Video only: it has no audio, no target and no stream key.
    /// It runs at the canvas size the collection has when it starts, at 30 fps.
    /// `output.start` fails with `action_failed` when the engine has no virtual camera,
    /// when the camera is not registered on the machine, or when it can't offer that
    /// size (the Windows camera offers only 1920×1080, the default canvas).
    VirtualCam,
    /// The program played on a Google Cast device on the local network, such as a
    /// Chromecast or a TV with Cast built in (since 0.210, ADR-0282). The engine finds the
    /// device on mDNS at each start, launches Cast's Default Media Receiver on it and
    /// serves it the program as live HLS over plain HTTP, which the device fetches itself
    /// (ADR-0281); the picture shows a few seconds late. No stream key. `output.start`
    /// fails with `action_failed` when no device with `device_id` answers within 3 s, when
    /// the device can't be reached or refuses the receiver, or when the output's encoder
    /// profile isn't H.264. `cast.devices` lists the devices to pick from.
    Cast {
        /// The device's ID, as its mDNS answer gives it (`cast.devices`' `id`). It stays
        /// the same when the device's address or name changes. At most 128 bytes, not
        /// empty.
        device_id: String,
        /// The name the device had when it was picked, to show until it is found again:
        /// third-party text from the LAN. At most 128 bytes; may be empty.
        #[serde(default)]
        remote_device_name: String,
    },
    /// A kind this version of the protocol doesn't know. Never sent; produced only when
    /// parsing a kind from a newer server, so a client from 0.9 on can still read
    /// `output.list` and `state.get` when a later kind is configured. The engine
    /// refuses it in an edit with `invalid_argument`.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

impl OutputKind {
    /// The server a stream key set for this output would be sent to, or `None` for a
    /// kind that sends none (a recording, the virtual camera).
    ///
    /// For a generic RTMP(S) target this is `scheme://host:port`, with the scheme and
    /// host lowercased and the scheme's default port (1935 for `rtmp`, 443 for `rtmps`)
    /// filled in, so only a change of server changes it: the application path after the
    /// host doesn't count. A YouTube target is `youtube`. The engine removes an output's
    /// stream key when an applied batch, undo or redo changes this value or deletes the
    /// output, so a key never goes to a server it wasn't set for.
    #[must_use]
    pub fn key_server(&self) -> Option<String> {
        match self {
            Self::Rtmp {
                target: RtmpTarget::Generic { url },
            } => Some(rtmp_server(url)),
            Self::Rtmp {
                target: RtmpTarget::YouTube { .. },
            } => Some("youtube".to_owned()),
            _ => None,
        }
    }

    /// Whether publishing to this output sends its stream key across the network
    /// unencrypted: a generic RTMP target whose server URL is plain `rtmp://` to a host
    /// other than the engine's machine. `localhost` and loopback addresses
    /// (`127.0.0.0/8`, `::1`, and IPv4 loopback mapped into IPv6) don't count, so a local
    /// relay raises no warning. A YouTube target publishes over `rtmps://`, and a
    /// recording or the virtual camera sends no key (#353). `output.status` reports it as
    /// `cleartext`.
    #[must_use]
    pub fn sends_key_in_cleartext(&self) -> bool {
        match self {
            Self::Rtmp {
                target: RtmpTarget::Generic { url },
            } => rtmp_url_sends_key_in_cleartext(url),
            _ => false,
        }
    }
}

impl OutputKind {
    /// Whether this output sends the program across the network unencrypted, which a
    /// client warns about with [`OutputKind::sends_key_in_cleartext`]'s warning: a cast
    /// output, whose device fetches the stream over plain HTTP (ADR-0281). `output.status`
    /// reports either as `cleartext`.
    #[must_use]
    pub fn sends_media_in_cleartext(&self) -> bool {
        matches!(self, Self::Cast { .. })
    }
}

/// The most characters an output's failure `reason` holds, in `output.state_changed` and
/// `output.status` (since 0.217). A longer reason is cut short, ending in `…`.
pub const MAX_OUTPUT_FAILURE_CHARS: usize = 1024;

/// The most bytes a cast output's `device_id` or `remote_device_name` may hold.
pub const MAX_CAST_TEXT: usize = 128;

/// A Google Cast device that answered the engine's mDNS query (`cast.devices`, since
/// 0.210, ADR-0282). Listing it trusts it with nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CastDeviceInfo {
    /// The device's ID, which a cast output's `device_id` names: from its mDNS answer.
    pub id: String,
    /// The name the person gave the device: third-party text from the LAN.
    pub remote_name: String,
    /// The device's model, such as `Chromecast`: third-party text from the LAN, empty
    /// when it doesn't say.
    #[serde(default)]
    pub remote_model: String,
    /// Where it answered from, as `192.168.1.40:8009`.
    pub address: String,
}

/// [`OutputKind::sends_key_in_cleartext`] for a generic RTMP(S) server URL. The engine's
/// publish path logs its warning by this rule, so the log and `output.status` agree.
#[must_use]
pub fn rtmp_url_sends_key_in_cleartext(url: &str) -> bool {
    let server = rtmp_server(url);
    let Some(authority) = server.strip_prefix("rtmp://") else {
        return false;
    };
    // `rtmp_server` always appends `:port` to a URL it could split.
    let host = authority
        .rsplit_once(':')
        .map_or(authority, |(host, _)| host);
    let host = host
        .strip_prefix('[')
        .and_then(|host| host.strip_suffix(']'))
        .unwrap_or(host);
    let loopback = host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback());
    !loopback
}

/// `scheme://host:port` of an RTMP(S) URL, lowercased with the default port filled in.
/// A URL that doesn't split that way (the engine never stores one) is returned whole,
/// so it only ever equals itself.
fn rtmp_server(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_owned();
    };
    let scheme = scheme.to_ascii_lowercase();
    let default_port = match scheme.as_str() {
        "rtmp" => 1935,
        "rtmps" => 443,
        _ => return url.to_owned(),
    };
    let authority = rest
        .split_once('/')
        .map_or(rest, |(authority, _)| authority)
        .to_ascii_lowercase();
    let (host, port) = match authority.rfind(':') {
        // A colon inside `[v6]` is not a port separator.
        Some(at) if !authority[at..].contains(']') => {
            (&authority[..at], Some(&authority[at + 1..]))
        }
        _ => (authority.as_str(), None),
    };
    let port = match port.map(str::parse::<u16>) {
        None => default_port,
        Some(Ok(port)) => port,
        Some(Err(_)) => return url.to_owned(),
    };
    format!("{scheme}://{host}:{port}")
}

/// The file format a recording is written in. Serialized as a snake_case string.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum RecordContainer {
    /// MP4 with H.264 video and AAC audio, written fragmented (a fragment per video
    /// keyframe, each synced to disk), so a crash loses at most the last fragment and
    /// the `.part` file it leaves plays up to there.
    Mp4,
    /// A container this version of the protocol doesn't know, from a newer server.
    /// The engine refuses it in an edit with `invalid_argument`.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// Where an RTMP output publishes. Serialized with an internal `type` tag.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum RtmpTarget {
    /// Any RTMP(S) ingest server, named by its server URL.
    Generic {
        /// The server URL, `rtmp://host[:port]/app` or `rtmps://…`: what streaming
        /// services call the "server" or "ingest URL". The stream key is not part of
        /// it: set that with `output.set_key`. The engine rejects, with
        /// `invalid_argument`, another scheme, a missing host or application, a bad
        /// port, whitespace or control characters, and anything that can carry a
        /// credential: `user:password@`, a `?query` or a `#fragment`.
        url: String,
    },
    /// A YouTube broadcast (ADR-0058): on `output.start` the engine reads the
    /// broadcast's bound stream from the Live API and publishes to that stream's
    /// `rtmps://` ingest address with its key. The key comes from YouTube, so
    /// `output.set_key` isn't needed. The start fails with `action_failed` when the
    /// engine isn't signed in to YouTube, the broadcast has no bound stream
    /// (`youtube.bind_broadcast`), or YouTube refuses. The engine rejects, with
    /// `invalid_argument`, an ID that is empty, longer than 128 bytes or has characters
    /// other than ASCII letters, digits, `-` and `_`.
    #[serde(rename = "youtube")]
    YouTube {
        /// The broadcast's ID, as `youtube.list_broadcasts` reports it.
        broadcast_id: String,
    },
    /// A target this version of the protocol doesn't know, from a newer server. Never
    /// sent; the engine refuses it in an edit with `invalid_argument`.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// One output, as `output.list` and `state.get` report it: its collection state.
/// Whether it runs, and whether its stream key is set, are in `output.status`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct OutputInfo {
    /// The output's ID.
    pub output_id: OutputId,
    /// What it is and where it sends.
    pub kind: OutputKind,
    /// The encoder profile it uses (`output.set_encoder`). Absent means the engine's
    /// default, as from a server older than 0.13.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub encoder_profile: Option<EncoderProfileId>,
    /// Its own chains, which `filter.*` edits with the owner
    /// `{"type":"output","output_id":…}` and which run after the master stage
    /// (ADR-0080 §2). Both hold filters (the video chain since 0.60); a virtual camera,
    /// which has no audio, has a video chain only. Omitted while both are empty.
    #[serde(default, skip_serializing_if = "FilterChains::is_empty")]
    pub filters: FilterChains,
    /// The video mix it shows (`output.set_video_mix`). Absent means none: the program
    /// at the engine's canvas size and base rate, as from a server older than 0.28.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_mix: Option<VideoMixId>,
    /// The buses whose audio it carries (`output.set_audio_buses`, since 0.59), one per
    /// audio track, in track order: for now always one, as every output writes one
    /// audio track. The master stage's audio chain runs on each of them before the
    /// output's own chain (ADR-0080 §1). Absent means `["master"]`, as from a server
    /// older than 0.59; a virtual camera, which has no audio, always reports that.
    #[serde(default = "master_only", skip_serializing_if = "is_master_only")]
    pub audio_buses: Vec<BusId>,
}

/// The audio buses of an output that names none: the master bus only.
fn master_only() -> Vec<BusId> {
    vec![BusId::master()]
}

/// Whether `buses` is the master bus only, which the wire leaves out.
fn is_master_only(buses: &[BusId]) -> bool {
    buses.len() == 1 && buses[0].is_master()
}

/// A secret string, such as a stream key sent by a client to the engine, or the
/// pairing code a server answers `pairing.start` with.
///
/// On the wire it is a plain JSON string. In Rust it never prints: its `Debug` is
/// `"***"`, it has no `Display`, and the only way to read it is [`expose`](Self::expose).
/// A value that is not a string fails to parse with a message that doesn't repeat it.
/// The engine never sends one back, and a pairing code travels only in that one answer
/// (R-SEC-001).
#[derive(Clone, PartialEq, Eq, JsonSchema)]
#[schemars(transparent)]
pub struct SecretString(String);

impl SecretString {
    /// Wraps `secret`.
    pub fn new(secret: impl Into<String>) -> Self {
        Self(secret.into())
    }

    /// The secret itself. Never log it or put it in an error.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"***\"")
    }
}

impl Serialize for SecretString {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for SecretString {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // `deserialize_any`, not `deserialize_string`: with the latter, a JSON
        // deserializer reports a wrong-typed value itself and quotes it.
        deserializer.deserialize_any(SecretVisitor)
    }
}

/// Accepts a string. Anything else is rejected without naming the value, so a secret
/// sent with the wrong type doesn't come back in a `malformed` reason.
struct SecretVisitor;

impl SecretVisitor {
    fn refuse<E: de::Error>(&self, what: &'static str) -> E {
        E::invalid_type(Unexpected::Other(what), self)
    }
}

impl<'de> Visitor<'de> for SecretVisitor {
    type Value = SecretString;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<SecretString, E> {
        Ok(SecretString(v.to_owned()))
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<SecretString, E> {
        Ok(SecretString(v))
    }

    fn visit_bool<E: de::Error>(self, _: bool) -> Result<SecretString, E> {
        Err(self.refuse("a boolean"))
    }

    fn visit_i64<E: de::Error>(self, _: i64) -> Result<SecretString, E> {
        Err(self.refuse("a number"))
    }

    fn visit_i128<E: de::Error>(self, _: i128) -> Result<SecretString, E> {
        Err(self.refuse("a number"))
    }

    fn visit_u64<E: de::Error>(self, _: u64) -> Result<SecretString, E> {
        Err(self.refuse("a number"))
    }

    fn visit_u128<E: de::Error>(self, _: u128) -> Result<SecretString, E> {
        Err(self.refuse("a number"))
    }

    fn visit_f64<E: de::Error>(self, _: f64) -> Result<SecretString, E> {
        Err(self.refuse("a number"))
    }

    fn visit_char<E: de::Error>(self, v: char) -> Result<SecretString, E> {
        Ok(SecretString(v.to_string()))
    }

    fn visit_bytes<E: de::Error>(self, _: &[u8]) -> Result<SecretString, E> {
        Err(self.refuse("bytes"))
    }

    fn visit_none<E: de::Error>(self) -> Result<SecretString, E> {
        Err(self.refuse("null"))
    }

    fn visit_unit<E: de::Error>(self) -> Result<SecretString, E> {
        Err(self.refuse("null"))
    }

    fn visit_seq<A: de::SeqAccess<'de>>(self, _: A) -> Result<SecretString, A::Error> {
        Err(self.refuse("an array"))
    }

    fn visit_map<A: de::MapAccess<'de>>(self, _: A) -> Result<SecretString, A::Error> {
        Err(self.refuse("an object"))
    }
}

#[cfg(test)]
mod tests {
    use super::{
        OutputKind, RecordContainer, RtmpTarget, SecretString, rtmp_url_sends_key_in_cleartext,
    };
    use crate::{ClientMessage, ProtocolError};
    use serde_json::json;

    fn server(url: &str) -> Option<String> {
        OutputKind::Rtmp {
            target: RtmpTarget::Generic { url: url.into() },
        }
        .key_server()
    }

    /// A stream key is bound to scheme, host and port (#343): the path doesn't count,
    /// case and an explicit default port don't either.
    #[test]
    fn key_server_is_scheme_host_and_port() {
        let youtube = server("rtmp://a.rtmp.youtube.com/live2");
        assert_eq!(youtube.as_deref(), Some("rtmp://a.rtmp.youtube.com:1935"));
        assert_eq!(server("RTMP://A.rtmp.YouTube.com:1935/other/app"), youtube);
        assert_ne!(server("rtmp://attacker.example/live2"), youtube);
        assert_ne!(server("rtmps://a.rtmp.youtube.com/live2"), youtube);
        assert_ne!(server("rtmp://a.rtmp.youtube.com:1936/live2"), youtube);
        assert_eq!(
            server("rtmps://[::1]/live").as_deref(),
            Some("rtmps://[::1]:443")
        );
        assert_eq!(
            server("rtmp://[::1]:1936/live").as_deref(),
            Some("rtmp://[::1]:1936")
        );
        let yt = OutputKind::Rtmp {
            target: RtmpTarget::YouTube {
                broadcast_id: "a".into(),
            },
        };
        assert_eq!(yt.key_server().as_deref(), Some("youtube"));
        assert_eq!(OutputKind::VirtualCam.key_server(), None);
    }

    /// Plain `rtmp://` to a remote host sends the key in the clear; `rtmps://`, loopback,
    /// YouTube and the other kinds don't (#353).
    #[test]
    fn only_plain_rtmp_to_a_remote_host_sends_the_key_in_cleartext() {
        let clear = rtmp_url_sends_key_in_cleartext;
        assert!(clear("rtmp://a.rtmp.youtube.com/live2"));
        assert!(clear("RTMP://192.168.1.20:1935/live"));
        assert!(clear("rtmp://[2001:db8::1]/live"));
        assert!(clear("rtmp://[2001:db8::1]:1936/live"));
        assert!(clear("rtmp://localhost.example.com/live"));
        assert!(!clear("rtmps://a.rtmps.youtube.com/live2"));
        assert!(!clear("RTMPS://a.rtmps.youtube.com/live2"));
        assert!(!clear("rtmp://localhost/live"));
        assert!(!clear("rtmp://LOCALHOST:1936/live"));
        assert!(!clear("rtmp://127.0.0.1/live"));
        assert!(!clear("rtmp://127.8.9.10/live"));
        assert!(!clear("rtmp://[::1]/live"));
        assert!(!clear("rtmp://[::1]:1936/live"));
        assert!(!clear("rtmp://[::ffff:127.0.0.1]/live"));
        let generic = |url: &str| OutputKind::Rtmp {
            target: RtmpTarget::Generic { url: url.into() },
        };
        assert!(generic("rtmp://a.rtmp.youtube.com/live2").sends_key_in_cleartext());
        assert!(!generic("rtmps://a.rtmps.youtube.com/live2").sends_key_in_cleartext());
        let youtube = OutputKind::Rtmp {
            target: RtmpTarget::YouTube {
                broadcast_id: "a".into(),
            },
        };
        assert!(!youtube.sends_key_in_cleartext());
        assert!(!OutputKind::VirtualCam.sends_key_in_cleartext());
    }

    #[test]
    fn kind_wire_form_is_tagged_twice() {
        let kind = OutputKind::Rtmp {
            target: RtmpTarget::Generic {
                url: "rtmp://a.rtmp.youtube.com/live2".into(),
            },
        };
        assert_eq!(
            serde_json::to_value(&kind).ok(),
            Some(json!({
                "type": "rtmp",
                "target": {"type": "generic", "url": "rtmp://a.rtmp.youtube.com/live2"}
            }))
        );
    }

    #[test]
    fn youtube_target_wire_form() {
        let kind = OutputKind::Rtmp {
            target: RtmpTarget::YouTube {
                broadcast_id: "dQw4w9WgXcQ".into(),
            },
        };
        let wire = json!({
            "type": "rtmp",
            "target": {"type": "youtube", "broadcast_id": "dQw4w9WgXcQ"}
        });
        assert_eq!(serde_json::to_value(&kind).ok(), Some(wire.clone()));
        assert_eq!(serde_json::from_value::<OutputKind>(wire).ok(), Some(kind));
    }

    #[test]
    fn record_wire_form() {
        let kind = OutputKind::Record {
            path: "/home/me/Videos/show.mp4".into(),
            container: RecordContainer::Mp4,
            folder: false,
        };
        let wire = json!({
            "type": "record",
            "path": "/home/me/Videos/show.mp4",
            "container": "mp4"
        });
        assert_eq!(serde_json::to_value(&kind).ok(), Some(wire.clone()));
        assert_eq!(serde_json::from_value::<OutputKind>(wire).ok(), Some(kind));
    }

    #[test]
    fn virtual_cam_wire_form() {
        let wire = json!({"type": "virtual_cam"});
        assert_eq!(
            serde_json::to_value(OutputKind::VirtualCam).ok(),
            Some(wire.clone())
        );
        assert_eq!(
            serde_json::from_value::<OutputKind>(wire).ok(),
            Some(OutputKind::VirtualCam)
        );
    }

    /// A kind, target or container from a newer server parses as `Unknown`, so an
    /// older client can still read the message that carries it.
    #[test]
    fn later_kinds_parse_as_unknown() {
        let parse = |value| serde_json::from_value::<OutputKind>(value).ok();
        assert_eq!(
            parse(json!({"type": "ndi", "name": "x"})),
            Some(OutputKind::Unknown)
        );
        assert_eq!(
            parse(json!({"type": "rtmp", "target": {"type": "srt_relay", "binding": "b"}})),
            Some(OutputKind::Rtmp {
                target: RtmpTarget::Unknown
            })
        );
        assert_eq!(
            parse(json!({"type": "record", "path": "/a.mkv", "container": "mkv"})),
            Some(OutputKind::Record {
                path: "/a.mkv".into(),
                container: RecordContainer::Unknown,
                folder: false,
            })
        );
    }

    #[test]
    fn a_secret_is_a_plain_string_on_the_wire() {
        let secret: SecretString = serde_json::from_str("\"abcd-1234\"").expect("parses");
        assert_eq!(secret.expose(), "abcd-1234");
        assert_eq!(
            serde_json::to_string(&secret).ok().as_deref(),
            Some("\"abcd-1234\"")
        );
    }

    #[test]
    fn a_secret_never_prints() {
        let secret = SecretString::new("abcd-1234");
        let debug = format!("{secret:?} {:?}", Some(&secret));
        assert!(!debug.contains("abcd"), "{debug}");
        assert_eq!(format!("{secret:?}"), "\"***\"");
    }

    #[test]
    fn a_secret_of_the_wrong_type_is_not_echoed() {
        for (text, value) in [
            ("98765432123", "98765432123"),
            ("-98765432123", "98765432123"),
            ("98765.4321", "98765.4321"),
            ("true", "true"),
            ("[\"hunter2-key\"]", "hunter2"),
            ("{\"k\":\"hunter2-key\"}", "hunter2"),
        ] {
            let err = serde_json::from_str::<SecretString>(text)
                .expect_err("not a string")
                .to_string();
            assert!(!err.contains(value), "{text}: {err}");
            assert!(err.contains("expected a string"), "{text}: {err}");
        }
    }

    /// The same inside a whole request: serde buffers an internally tagged action
    /// before it reads the key, so the visitor has to refuse there too.
    #[test]
    fn a_set_key_request_with_a_wrong_typed_key_does_not_echo_it() {
        for key in ["98765432123", "true", "[\"hunter2-key\"]"] {
            let text = format!(
                r#"{{"type":"request","id":"r1","call":{{"kind":"action","action":{{"type":"output.set_key","output_id":"o","key":{key}}}}}}}"#
            );
            match ClientMessage::parse(&text) {
                Err(ProtocolError::Malformed { reason }) => {
                    assert!(!reason.contains("98765432123"), "{reason}");
                    assert!(!reason.contains("hunter2"), "{reason}");
                    assert!(!reason.contains("true"), "{reason}");
                }
                other => panic!("{key}: expected malformed, got {other:?}"),
            }
        }
    }
}
