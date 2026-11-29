//! The sender side of one cast: connect to the device, launch the Default Media
//! Receiver, load the live stream into it, keep the channel alive, and stop.
//!
//! [`Session`] is sans-I/O. The engine's cast thread writes the messages it returns to
//! the TLS channel and hands it each message read back, and calls [`Session::tick`]
//! about once a second. Tests drive it the same way with no device.
//!
//! The order on the channel:
//!
//! 1. `CONNECT` to `receiver-0` (namespace `tp.connection`), then `LAUNCH` of the Default
//!    Media Receiver (`receiver`).
//! 2. A `RECEIVER_STATUS` that lists the app gives its `transportId` and `sessionId`. The
//!    session sends `CONNECT` to the transport ID, then, once
//!    [`Session::set_media_ready`] says the stream has segments, `LOAD` (`media`) with the
//!    stream's URL as a live HLS stream of fMP4 segments.
//! 3. A `MEDIA_STATUS` that is `PLAYING` or `BUFFERING` means the device is showing it.
//! 4. Both sides `PING` every 5 s (`tp.heartbeat`); a `PING` is answered with `PONG`. A
//!    channel silent for [`SILENT_AFTER_MS`] has failed.
//! 5. [`Session::stop`] sends `STOP` for the receiver session, then `CLOSE`.
//!
//! The cast ends on its own when the device closes the channel, when the app leaves the
//! device's status (someone else cast to it, or it was stopped from a phone), or when
//! the launch or the load fails. [`State::Ended`] says which.

use serde_json::{Value, json};

use crate::frame::{CastMessage, Payload};

/// The Default Media Receiver's app ID, the receiver every Cast device has and that
/// needs no registration.
pub const DEFAULT_MEDIA_RECEIVER: &str = "CC1AD845";
/// The connection namespace.
pub const NS_CONNECTION: &str = "urn:x-cast:com.google.cast.tp.connection";
/// The heartbeat namespace.
pub const NS_HEARTBEAT: &str = "urn:x-cast:com.google.cast.tp.heartbeat";
/// The receiver (device) namespace.
pub const NS_RECEIVER: &str = "urn:x-cast:com.google.cast.receiver";
/// The media namespace.
pub const NS_MEDIA: &str = "urn:x-cast:com.google.cast.media";
/// The device itself, as a destination.
pub const RECEIVER_0: &str = "receiver-0";
/// How often the sender pings, in ms.
pub const PING_EVERY_MS: u64 = 5_000;
/// A channel with nothing received for this long has failed, in ms (three pings).
pub const SILENT_AFTER_MS: u64 = 15_000;
/// How long the launch and the load may take, in ms, before the cast fails.
pub const START_WITHIN_MS: u64 = 20_000;
/// The content type the stream is loaded with.
pub const HLS_CONTENT_TYPE: &str = "application/x-mpegURL";

/// What to cast.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionConfig {
    /// This sender's ID on the channel, such as `sender-jstream`.
    pub sender_id: String,
    /// The live playlist's URL, as the device will fetch it.
    pub url: String,
    /// The title the device shows while it loads.
    pub title: String,
}

/// Where the cast is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Not started.
    Idle,
    /// Connected to the device; waiting for the receiver app to launch.
    Launching,
    /// The app is up; waiting for it to load the stream.
    Loading,
    /// The device is playing (or buffering) the stream.
    Playing,
    /// The cast is over.
    Ended(EndReason),
}

/// Why a cast ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EndReason {
    /// [`Session::stop`] ended it.
    Stopped,
    /// The device refused to launch the receiver, with its reason.
    LaunchFailed(String),
    /// The receiver couldn't load or play the stream, with its reason.
    LoadFailed(String),
    /// The launch or load didn't finish within [`START_WITHIN_MS`].
    StartTimedOut,
    /// Nothing came from the device for [`SILENT_AFTER_MS`].
    Silent,
    /// The device closed the channel.
    Closed,
    /// The receiver app left the device: someone else cast to it, or stopped it.
    Replaced,
}

/// One cast's sender state.
#[derive(Debug)]
pub struct Session {
    config: SessionConfig,
    state: State,
    next_request: u64,
    transport: Option<String>,
    receiver_session: Option<String>,
    load_request: Option<u64>,
    media_ready: bool,
    started_ms: u64,
    last_heard_ms: u64,
    last_ping_ms: u64,
}

impl Session {
    /// A session that hasn't started.
    pub fn new(config: SessionConfig) -> Self {
        Self {
            config,
            state: State::Idle,
            next_request: 1,
            transport: None,
            receiver_session: None,
            load_request: None,
            media_ready: false,
            started_ms: 0,
            last_heard_ms: 0,
            last_ping_ms: 0,
        }
    }

    /// Where the cast is.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The receiver app's transport ID, once it has launched.
    pub fn transport_id(&self) -> Option<&str> {
        self.transport.as_deref()
    }

    /// Opens the cast: `CONNECT` and `LAUNCH`. `now_ms` is any monotonic clock.
    pub fn start(&mut self, now_ms: u64) -> Vec<CastMessage> {
        if self.state != State::Idle {
            return Vec::new();
        }
        self.state = State::Launching;
        self.started_ms = now_ms;
        self.last_heard_ms = now_ms;
        self.last_ping_ms = now_ms;
        let launch = json!({
            "type": "LAUNCH",
            "appId": DEFAULT_MEDIA_RECEIVER,
            "requestId": self.request_id(),
        });
        vec![
            self.connect_to(RECEIVER_0),
            self.send(RECEIVER_0, NS_RECEIVER, &launch),
        ]
    }

    /// Ends the cast from this side: `STOP` for the receiver app if it launched, then
    /// `CLOSE`. Nothing after an end.
    pub fn stop(&mut self) -> Vec<CastMessage> {
        if matches!(self.state, State::Idle | State::Ended(_)) {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(session) = self.receiver_session.clone() {
            let stop =
                json!({ "type": "STOP", "sessionId": session, "requestId": self.request_id() });
            out.push(self.send(RECEIVER_0, NS_RECEIVER, &stop));
        }
        if let Some(t) = self.transport.clone() {
            out.push(self.close_to(&t));
        }
        out.push(self.close_to(RECEIVER_0));
        self.state = State::Ended(EndReason::Stopped);
        out
    }

    /// Time passing: pings, and the start and silence limits.
    pub fn tick(&mut self, now_ms: u64) -> Vec<CastMessage> {
        if matches!(self.state, State::Idle | State::Ended(_)) {
            return Vec::new();
        }
        if now_ms.saturating_sub(self.last_heard_ms) >= SILENT_AFTER_MS {
            self.state = State::Ended(EndReason::Silent);
            return Vec::new();
        }
        if matches!(self.state, State::Launching | State::Loading)
            && now_ms.saturating_sub(self.started_ms) >= START_WITHIN_MS
        {
            return self.end_with(EndReason::StartTimedOut);
        }
        if now_ms.saturating_sub(self.last_ping_ms) >= PING_EVERY_MS {
            self.last_ping_ms = now_ms;
            return vec![self.send(RECEIVER_0, NS_HEARTBEAT, &json!({ "type": "PING" }))];
        }
        Vec::new()
    }

    /// A message read from the channel. Messages that aren't for this sender (or
    /// broadcast) or that it doesn't understand are ignored.
    pub fn on_message(&mut self, msg: &CastMessage, now_ms: u64) -> Vec<CastMessage> {
        if matches!(self.state, State::Idle | State::Ended(_)) {
            return Vec::new();
        }
        if msg.destination != self.config.sender_id && msg.destination != "*" {
            return Vec::new();
        }
        self.last_heard_ms = now_ms;
        let Payload::Utf8(body) = &msg.payload else {
            return Vec::new();
        };
        let Ok(v) = serde_json::from_str::<Value>(body) else {
            return Vec::new();
        };
        let kind = v["type"].as_str().unwrap_or("");
        match (msg.namespace.as_str(), kind) {
            (NS_HEARTBEAT, "PING") => {
                vec![self.send(
                    &msg.source.clone(),
                    NS_HEARTBEAT,
                    &json!({ "type": "PONG" }),
                )]
            }
            (NS_CONNECTION, "CLOSE") => {
                if msg.source == RECEIVER_0 || Some(&msg.source) == self.transport.as_ref() {
                    self.state = State::Ended(EndReason::Closed);
                }
                Vec::new()
            }
            (NS_RECEIVER, "RECEIVER_STATUS") => self.on_receiver_status(&v),
            (NS_RECEIVER, "LAUNCH_ERROR") => {
                let reason = v["reason"].as_str().unwrap_or("unknown").to_owned();
                self.end_with(EndReason::LaunchFailed(reason))
            }
            (NS_MEDIA, "MEDIA_STATUS") => self.on_media_status(&v),
            (
                NS_MEDIA,
                "LOAD_FAILED" | "LOAD_CANCELLED" | "INVALID_REQUEST" | "INVALID_PLAYER_STATE",
            ) if v["requestId"].as_u64() == self.load_request => {
                let reason = v["reason"].as_str().unwrap_or(kind).to_owned();
                self.end_with(EndReason::LoadFailed(reason))
            }
            _ => Vec::new(),
        }
    }

    fn on_receiver_status(&mut self, v: &Value) -> Vec<CastMessage> {
        let apps = v["status"]["applications"].as_array();
        let ours = apps.and_then(|apps| {
            apps.iter()
                .find(|a| a["appId"].as_str() == Some(DEFAULT_MEDIA_RECEIVER))
        });
        let Some(app) = ours else {
            // The app was up and isn't now, or a launch was answered with another app.
            if self.transport.is_some() {
                self.transport = None;
                self.receiver_session = None;
                self.state = State::Ended(EndReason::Replaced);
            }
            return Vec::new();
        };
        let transport = app["transportId"].as_str().map(str::to_owned);
        let session = app["sessionId"].as_str().map(str::to_owned);
        if self.transport.is_some() && session != self.receiver_session {
            // Someone else relaunched the receiver: it is their session now.
            self.transport = None;
            self.receiver_session = None;
            self.state = State::Ended(EndReason::Replaced);
            return Vec::new();
        }
        if self.state != State::Launching {
            return Vec::new();
        }
        let Some(transport) = transport else {
            return Vec::new();
        };
        self.transport = Some(transport.clone());
        self.receiver_session = session;
        self.state = State::Loading;
        let mut out = vec![self.connect_to(&transport)];
        out.extend(self.load_if_ready());
        out
    }

    /// The stream has something to play: the `LOAD` goes out once the app is up. Until
    /// this is called the session launches the app but holds the `LOAD`, so the device
    /// doesn't fetch an empty playlist and give up.
    pub fn set_media_ready(&mut self) -> Vec<CastMessage> {
        self.media_ready = true;
        self.load_if_ready()
    }

    fn load_if_ready(&mut self) -> Vec<CastMessage> {
        let Some(transport) = self.transport.clone() else {
            return Vec::new();
        };
        if !self.media_ready || self.load_request.is_some() || self.state != State::Loading {
            return Vec::new();
        }
        let request = self.request_id();
        self.load_request = Some(request);
        let load = json!({
            "type": "LOAD",
            "requestId": request,
            "autoplay": true,
            "media": {
                "contentId": self.config.url,
                "contentUrl": self.config.url,
                "contentType": HLS_CONTENT_TYPE,
                "streamType": "LIVE",
                "hlsSegmentFormat": "fmp4",
                "hlsVideoSegmentFormat": "fmp4",
                "metadata": { "metadataType": 0, "title": self.config.title },
            },
        });
        vec![self.send(&transport, NS_MEDIA, &load)]
    }

    fn on_media_status(&mut self, v: &Value) -> Vec<CastMessage> {
        let Some(status) = v["status"].as_array().and_then(|s| s.first()) else {
            return Vec::new();
        };
        match status["playerState"].as_str() {
            Some("PLAYING" | "BUFFERING") if self.state == State::Loading => {
                self.state = State::Playing;
            }
            Some("IDLE") if matches!(self.state, State::Loading | State::Playing) => {
                let reason = status["idleReason"].as_str().unwrap_or("");
                // A live stream never finishes, so any idle reason ends it: ERROR is a
                // playback failure, the others someone stopping or replacing it.
                return if reason == "ERROR" {
                    self.end_with(EndReason::LoadFailed("ERROR".to_owned()))
                } else if !reason.is_empty() {
                    self.end_with(EndReason::Replaced)
                } else {
                    Vec::new()
                };
            }
            _ => {}
        }
        Vec::new()
    }

    /// Ends the cast and tells the device: the launch or load failed, so the app (if
    /// any) is stopped and the channel closed.
    fn end_with(&mut self, reason: EndReason) -> Vec<CastMessage> {
        let out = self.stop();
        self.state = State::Ended(reason);
        out
    }

    fn request_id(&mut self) -> u64 {
        let id = self.next_request;
        self.next_request += 1;
        id
    }

    fn connect_to(&self, destination: &str) -> CastMessage {
        self.send(destination, NS_CONNECTION, &json!({ "type": "CONNECT" }))
    }

    fn close_to(&self, destination: &str) -> CastMessage {
        self.send(destination, NS_CONNECTION, &json!({ "type": "CLOSE" }))
    }

    fn send(&self, destination: &str, namespace: &str, body: &Value) -> CastMessage {
        CastMessage::utf8(
            self.config.sender_id.clone(),
            destination,
            namespace,
            body.to_string(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ME: &str = "sender-jstream";

    fn session() -> Session {
        Session::new(SessionConfig {
            sender_id: ME.into(),
            url: "http://192.168.1.10:41234/abcd/live.m3u8".into(),
            title: "JStream".into(),
        })
    }

    fn from(source: &str, ns: &str, body: Value) -> CastMessage {
        CastMessage::utf8(source, ME, ns, body.to_string())
    }

    fn body(m: &CastMessage) -> Value {
        let Payload::Utf8(s) = &m.payload else {
            panic!("binary")
        };
        serde_json::from_str(s).unwrap()
    }

    fn status(app: &str, session: &str) -> CastMessage {
        from(
            RECEIVER_0,
            NS_RECEIVER,
            json!({ "type": "RECEIVER_STATUS", "requestId": 1, "status": {
                "applications": [{ "appId": app, "transportId": "web-5", "sessionId": session }]
            }}),
        )
    }

    fn playing() -> Session {
        let mut s = session();
        s.set_media_ready();
        s.start(0);
        s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-1"), 100);
        s.on_message(
            &from(
                "web-5",
                NS_MEDIA,
                json!({ "type": "MEDIA_STATUS", "status": [{ "playerState": "BUFFERING" }] }),
            ),
            200,
        );
        s
    }

    #[test]
    fn a_cast_connects_launches_and_loads() {
        let mut s = session();
        assert!(s.set_media_ready().is_empty());
        let out = s.start(0);
        assert_eq!(out.len(), 2);
        assert_eq!(
            (out[0].destination.as_str(), out[0].namespace.as_str()),
            (RECEIVER_0, NS_CONNECTION)
        );
        assert_eq!(body(&out[0])["type"], "CONNECT");
        assert_eq!(body(&out[1])["type"], "LAUNCH");
        assert_eq!(body(&out[1])["appId"], DEFAULT_MEDIA_RECEIVER);
        assert_eq!(s.state(), &State::Launching);

        let out = s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-1"), 100);
        assert_eq!(s.state(), &State::Loading);
        assert_eq!(s.transport_id(), Some("web-5"));
        assert_eq!(
            (out[0].destination.as_str(), body(&out[0])["type"].as_str()),
            ("web-5", Some("CONNECT"))
        );
        let load = body(&out[1]);
        assert_eq!(out[1].namespace, NS_MEDIA);
        assert_eq!(load["type"], "LOAD");
        assert_eq!(
            load["media"]["contentId"],
            "http://192.168.1.10:41234/abcd/live.m3u8"
        );
        assert_eq!(load["media"]["streamType"], "LIVE");
        assert_eq!(load["media"]["contentType"], HLS_CONTENT_TYPE);
        assert_eq!(load["media"]["hlsSegmentFormat"], "fmp4");

        s.on_message(
            &from(
                "web-5",
                NS_MEDIA,
                json!({ "type": "MEDIA_STATUS", "status": [{ "playerState": "PLAYING" }] }),
            ),
            200,
        );
        assert_eq!(s.state(), &State::Playing);
    }

    #[test]
    fn the_load_waits_for_the_media() {
        let mut s = session();
        s.start(0);
        let out = s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-1"), 100);
        assert_eq!(out.len(), 1);
        assert_eq!(body(&out[0])["type"], "CONNECT");
        assert_eq!(s.state(), &State::Loading);
        let out = s.set_media_ready();
        assert_eq!(body(&out[0])["type"], "LOAD");
        assert_eq!(out[0].destination, "web-5");
        assert!(s.set_media_ready().is_empty());
    }

    #[test]
    fn pings_are_answered_and_sent() {
        let mut s = playing();
        let out = s.on_message(
            &from(RECEIVER_0, NS_HEARTBEAT, json!({ "type": "PING" })),
            300,
        );
        assert_eq!(body(&out[0])["type"], "PONG");
        assert!(s.tick(1_000).is_empty());
        let out = s.tick(PING_EVERY_MS);
        assert_eq!(body(&out[0])["type"], "PING");
        assert!(s.tick(PING_EVERY_MS + 1).is_empty());
    }

    #[test]
    fn a_silent_channel_ends_the_cast() {
        let mut s = playing();
        s.tick(200 + SILENT_AFTER_MS);
        assert_eq!(s.state(), &State::Ended(EndReason::Silent));
    }

    #[test]
    fn a_start_that_never_loads_times_out_and_stops_the_app() {
        let mut s = session();
        s.set_media_ready();
        s.start(0);
        s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-1"), 100);
        // Keep the channel alive so the start limit, not silence, ends it.
        for t in (5_000..START_WITHIN_MS).step_by(5_000) {
            s.on_message(
                &from(RECEIVER_0, NS_HEARTBEAT, json!({ "type": "PONG" })),
                t,
            );
        }
        let out = s.tick(START_WITHIN_MS);
        assert_eq!(s.state(), &State::Ended(EndReason::StartTimedOut));
        assert_eq!(body(&out[0])["type"], "STOP");
        assert_eq!(body(&out[0])["sessionId"], "s-1");
    }

    #[test]
    fn launch_and_load_failures_end_the_cast() {
        let mut s = session();
        s.start(0);
        s.on_message(
            &from(
                RECEIVER_0,
                NS_RECEIVER,
                json!({ "type": "LAUNCH_ERROR", "reason": "NOT_ALLOWED" }),
            ),
            10,
        );
        assert_eq!(
            s.state(),
            &State::Ended(EndReason::LaunchFailed("NOT_ALLOWED".into()))
        );

        let mut s = session();
        s.set_media_ready();
        s.start(0);
        s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-1"), 10);
        // A failure for another request is not ours.
        s.on_message(
            &from(
                "web-5",
                NS_MEDIA,
                json!({ "type": "LOAD_FAILED", "requestId": 99 }),
            ),
            20,
        );
        assert_eq!(s.state(), &State::Loading);
        s.on_message(
            &from(
                "web-5",
                NS_MEDIA,
                json!({ "type": "LOAD_FAILED", "requestId": 2 }),
            ),
            30,
        );
        assert_eq!(
            s.state(),
            &State::Ended(EndReason::LoadFailed("LOAD_FAILED".into()))
        );

        let mut s = playing();
        s.on_message(
            &from("web-5", NS_MEDIA, json!({ "type": "MEDIA_STATUS", "status": [{ "playerState": "IDLE", "idleReason": "ERROR" }] })),
            300,
        );
        assert_eq!(
            s.state(),
            &State::Ended(EndReason::LoadFailed("ERROR".into()))
        );
    }

    #[test]
    fn another_sender_taking_the_device_ends_the_cast() {
        let mut s = playing();
        s.on_message(&status("ABCDEF12", "s-2"), 300);
        assert_eq!(s.state(), &State::Ended(EndReason::Replaced));

        let mut s = playing();
        s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-2"), 300);
        assert_eq!(s.state(), &State::Ended(EndReason::Replaced));

        let mut s = playing();
        s.on_message(&status(DEFAULT_MEDIA_RECEIVER, "s-1"), 300);
        assert_eq!(s.state(), &State::Playing);
    }

    #[test]
    fn the_device_closing_ends_the_cast() {
        let mut s = playing();
        s.on_message(
            &from("someone-else", NS_CONNECTION, json!({ "type": "CLOSE" })),
            300,
        );
        assert_eq!(s.state(), &State::Playing);
        s.on_message(
            &from("web-5", NS_CONNECTION, json!({ "type": "CLOSE" })),
            300,
        );
        assert_eq!(s.state(), &State::Ended(EndReason::Closed));
    }

    #[test]
    fn stop_stops_the_app_and_closes() {
        let mut s = playing();
        let out = s.stop();
        let kinds: Vec<_> = out
            .iter()
            .map(|m| {
                (
                    m.destination.clone(),
                    body(m)["type"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        assert_eq!(
            kinds,
            [
                (RECEIVER_0.to_owned(), "STOP".to_owned()),
                ("web-5".to_owned(), "CLOSE".to_owned()),
                (RECEIVER_0.to_owned(), "CLOSE".to_owned()),
            ]
        );
        assert_eq!(s.state(), &State::Ended(EndReason::Stopped));
        assert!(s.stop().is_empty());
        assert!(s.tick(1_000_000).is_empty());
    }

    #[test]
    fn messages_for_other_senders_and_junk_are_ignored() {
        let mut s = session();
        s.start(0);
        let mut other = status(DEFAULT_MEDIA_RECEIVER, "s-1");
        other.destination = "sender-other".into();
        assert!(s.on_message(&other, 10).is_empty());
        assert_eq!(s.state(), &State::Launching);
        let junk = CastMessage::utf8(RECEIVER_0, ME, NS_RECEIVER, "{not json");
        assert!(s.on_message(&junk, 10).is_empty());
        let mut broadcast = status(DEFAULT_MEDIA_RECEIVER, "s-1");
        broadcast.destination = "*".into();
        s.on_message(&broadcast, 10);
        assert_eq!(s.state(), &State::Loading);
    }
}
