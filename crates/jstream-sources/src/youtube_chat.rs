//! The `youtube_chat` source: a browser source preset showing a live video's chat
//! through YouTube's public popout chat page, which needs no sign-in and no Google
//! OAuth client (ADR-0051 §1, kept by ADR-0058). It shows chat and can't send, feature or
//! moderate. It can follow a channel, moving to each new stream's chat by itself, and
//! show the chat as a log, as only its latest message, or as a wall of its emoji
//! (ADR-0293), through a built-in script (`youtube_chat.js`) the page runs on every load.

use crate::browser::open;
use crate::describe::{kind, param, size};
use crate::source::setting;
use crate::{Context, Source, SourceError, SourceKind};
use jstream_browser::{MAX_CSS_BYTES, MAX_FPS, PageLocation};
use jstream_protocol::{EnumOption, KindDescriptor, ParamDescriptor, ParamType, Settings};
use serde_json::{Value, json};

/// The popout chat page, before the video ID.
pub(crate) const POPOUT_CHAT: &str = "https://www.youtube.com/live_chat?is_popout=1&v=";

/// Where a source following a channel starts: a small page on the origin of the
/// channel's own pages, so its script may read the channel's `/live` page.
pub(crate) const CHANNEL_START: &str = "https://www.youtube.com/robots.txt";

/// The script every chat page runs after its CSS: a function JStream calls with the
/// source's view and channel (`youtube_chat.js`).
const SCRIPT: &str = include_str!("youtube_chat.js");

/// The longest `video` setting, in characters: room for a full URL.
const MAX_VIDEO_CHARS: u32 = 2048;

/// The longest channel handle or name taken, in characters.
const MAX_CHANNEL_CHARS: usize = 100;

/// The kind's ID.
pub(crate) const KIND: &str = "youtube_chat";

/// The views, as `view` setting values and labels.
const VIEWS: [(&str, &str); 3] = [
    ("chat", "Chat log"),
    ("latest", "Latest message"),
    ("emoji", "Emoji wall"),
];

/// The CSS a new chat source starts with: a transparent page with no scroll bars; the
/// chat's header, ticker, message box, timestamps and its own notices hidden, so only the
/// messages show; and the messages drawn to read over a scene: white text with a shadow
/// and light blue names. The latest message (the `latest` view) is larger, on a dark
/// rounded card as wide as its text.
pub const YOUTUBE_CHAT_CSS: &str = "html, body, yt-live-chat-app, yt-live-chat-renderer, \
#item-list, #item-scroller, #items { background: transparent !important; } \
body { margin: 0; overflow: hidden; } \
yt-live-chat-header-renderer, #ticker, #input-panel, yt-live-chat-message-input-renderer, \
#panel-pages, #timestamp, yt-live-chat-viewer-engagement-message-renderer \
{ display: none !important; } \
yt-live-chat-text-message-renderer { font-size: 17px !important; \
text-shadow: 0 1px 3px rgba(0, 0, 0, 0.9); } \
#message.yt-live-chat-text-message-renderer { color: #ffffff !important; } \
#author-name.yt-live-chat-author-chip { color: #8fd0ff !important; font-weight: 600; } \
yt-live-chat-text-message-renderer[jstream-latest] { font-size: 30px !important; \
background: rgba(12, 14, 28, 0.78) !important; border-radius: 18px; \
padding: 14px 26px 14px 18px !important; margin: 0 8px 8px !important; \
width: fit-content !important; max-width: calc(100% - 16px); \
box-shadow: 0 6px 24px rgba(0, 0, 0, 0.5); } \
yt-live-chat-text-message-renderer[jstream-latest] #author-photo, \
yt-live-chat-text-message-renderer[jstream-latest] #author-photo img \
{ width: 44px !important; height: 44px !important; }";

/// The `youtube_chat` kind.
pub(crate) struct YoutubeChatKind(KindDescriptor);

impl YoutubeChatKind {
    pub(crate) fn new() -> Self {
        let text = |max_len, multiline| ParamType::String { multiline, max_len };
        Self(KindDescriptor {
            params: vec![
                ParamDescriptor {
                    description: Some(
                        "The live video or the channel. A video: its ID, or a \
                         youtube.com/watch, youtube.com/live, youtube.com/live_chat or \
                         youtu.be link. A channel: its @handle, or its youtube.com link; \
                         the chat follows the channel's live stream, and moves to the next \
                         one when it starts. Empty shows nothing."
                            .into(),
                    ),
                    ..param(
                        "video",
                        "Live video or channel",
                        text(MAX_VIDEO_CHARS, false),
                        json!(""),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "Chat log shows the messages as they come; Latest message only the \
                         newest; Emoji wall hides the messages and floats their emoji up \
                         the page."
                            .into(),
                    ),
                    ..param(
                        "view",
                        "View",
                        ParamType::Enum {
                            options: VIEWS
                                .iter()
                                .map(|(value, label)| EnumOption {
                                    value: (*value).into(),
                                    label: (*label).into(),
                                })
                                .collect(),
                        },
                        json!("chat"),
                    )
                },
                param("width", "Width", size(), json!(400)),
                param("height", "Height", size(), json!(600)),
                param(
                    "fps",
                    "Frame rate",
                    ParamType::Int {
                        min: Some(1),
                        max: Some(i64::from(MAX_FPS)),
                        step: Some(1),
                        unit: Some("fps".into()),
                    },
                    json!(30),
                ),
                ParamDescriptor {
                    description: Some(
                        "CSS added to the chat page. The default makes it transparent and \
                         hides everything but the messages."
                            .into(),
                    ),
                    live: true,
                    ..param(
                        "css",
                        "Custom CSS",
                        text(u32::try_from(MAX_CSS_BYTES).unwrap_or(u32::MAX), true),
                        json!(YOUTUBE_CHAT_CSS),
                    )
                },
            ],
            ..kind(KIND, "YouTube chat", true, true)
        })
    }
}

impl SourceKind for YoutubeChatKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.0
    }

    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
        let bad = |param: &str, reason: &str| SourceError::Setting {
            param: param.into(),
            reason: reason.into(),
        };
        let video = setting(settings, "video")?
            .as_str()
            .ok_or_else(|| bad("video", "must be a string"))?;
        // A source saved before the setting existed shows the chat log.
        let view = match settings.get("view") {
            None => "chat",
            Some(view) => view
                .as_str()
                .filter(|view| VIEWS.iter().any(|(value, _)| value == view))
                .ok_or_else(|| bad("view", "must be chat, latest or emoji"))?,
        };
        let (location, channel) = match chat_target(video) {
            Some(Target::Nothing) => (PageLocation::Blank, None),
            Some(Target::Video(id)) => (
                PageLocation::web(&format!("{POPOUT_CHAT}{id}"))
                    .map_err(|e| bad("video", &e.to_string()))?,
                None,
            ),
            Some(Target::Channel(path)) => (
                PageLocation::web(CHANNEL_START).map_err(|e| bad("video", &e.to_string()))?,
                Some(path),
            ),
            None => {
                return Err(bad(
                    "video",
                    "must be a video ID, a youtube.com/watch, youtube.com/live, \
                     youtube.com/live_chat or youtu.be link, a channel's @handle or a \
                     youtube.com channel link",
                ));
            }
        };
        let script = if location == PageLocation::Blank {
            String::new()
        } else {
            script(view, channel.as_deref())
        };
        open(&self.0, settings, ctx, location, script)
    }
}

/// The page's built-in script: [`SCRIPT`] called with the source's `view` and the
/// `channel` path it follows, if any.
pub(crate) fn script(view: &str, channel: Option<&str>) -> String {
    let cfg: Value = json!({ "view": view, "channel": channel });
    format!("{}({cfg});", SCRIPT.trim_end().trim_end_matches(';'))
}

/// What a `video` setting names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Target<'a> {
    /// Nothing: an empty setting.
    Nothing,
    /// One video, by its ID.
    Video(&'a str),
    /// A channel, by its path on youtube.com: `@handle`, `channel/UC…`, `c/name` or
    /// `user/name`.
    Channel(String),
}

/// What `video` names: a video ID itself, or one taken from a `youtube.com/watch?v=`,
/// `youtube.com/live/`, `youtube.com/live_chat?v=` or `youtu.be/` link; a channel's
/// `@handle`, or a `youtube.com/@handle`, `/channel/`, `/c/` or `/user/` link (anything
/// after the channel's own part, such as `/live`, is ignored). `None` when it names
/// neither.
pub(crate) fn chat_target(video: &str) -> Option<Target<'_>> {
    let video = video.trim();
    if video.is_empty() {
        return Some(Target::Nothing);
    }
    if let Some(handle) = video.strip_prefix('@') {
        return channel_name(handle).then(|| Target::Channel(format!("@{handle}")));
    }
    let id = if video.contains('/') {
        // The scheme and host match in any case, as URLs do; the path and ID don't.
        let rest = strip_prefix_ci(video, "https://")
            .or_else(|| strip_prefix_ci(video, "http://"))
            .unwrap_or(video);
        let (host, path) = rest.split_once('/')?;
        let host = strip_prefix_ci(host, "www.").unwrap_or(host);
        let host = strip_prefix_ci(host, "m.").unwrap_or(host);
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let path = path.split('#').next().unwrap_or(path);
        let query = query.split('#').next().unwrap_or(query);
        let from_query = || query.split('&').find_map(|pair| pair.strip_prefix("v="));
        let path = path.trim_end_matches('/');
        if host.eq_ignore_ascii_case("youtu.be") {
            path
        } else if host.eq_ignore_ascii_case("youtube.com") {
            match path {
                "watch" | "live_chat" => from_query()?,
                path => {
                    if let Some(id) = path.strip_prefix("live/") {
                        id
                    } else {
                        return channel_path(path).map(Target::Channel);
                    }
                }
            }
        } else {
            return None;
        }
    } else {
        video
    };
    // YouTube's video IDs are 11 characters of [A-Za-z0-9_-]; any length is allowed in
    // case that changes, but nothing else, so the ID can't reshape the URL.
    let valid = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
    valid.then_some(Target::Video(id))
}

/// The channel a youtube.com link's `path` names, as its path: `@handle`, `channel/<id>`,
/// `c/<name>` or `user/<name>`, with anything after it (`/live`, `/streams`) dropped.
fn channel_path(path: &str) -> Option<String> {
    let mut parts = path.split('/');
    let first = parts.next()?;
    if let Some(handle) = first.strip_prefix('@') {
        return channel_name(handle).then(|| format!("@{handle}"));
    }
    let name = parts.next()?;
    let ok = match first {
        // A channel ID: "UC" and 22 characters of [A-Za-z0-9_-] today; any length is
        // allowed, as for a video ID, but nothing else.
        "channel" => {
            name.len() <= 64
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
                && !name.is_empty()
        }
        "c" | "user" => channel_name(name),
        _ => false,
    };
    ok.then(|| format!("{first}/{name}"))
}

/// Whether `name` can be a channel's handle or name: letters (in any script), digits,
/// `_`, `-` and `.`, at most [`MAX_CHANNEL_CHARS`]. Nothing that could reshape a URL.
fn channel_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= MAX_CHANNEL_CHARS
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '_' | '-' | '.'))
}

/// `s` without `prefix`, matched in any ASCII case.
fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let head = s.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix)
        .then(|| &s[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use super::{Target, chat_target, script};

    #[test]
    fn video_ids_come_from_ids_and_links() {
        for (video, id) in [
            ("dQw4w9WgXcQ", Some("dQw4w9WgXcQ")),
            ("  dQw4w9WgXcQ ", Some("dQw4w9WgXcQ")),
            (
                "https://www.youtube.com/watch?v=dQw4w9WgXcQ",
                Some("dQw4w9WgXcQ"),
            ),
            (
                "https://youtube.com/watch?feature=share&v=dQw4w9WgXcQ#t",
                Some("dQw4w9WgXcQ"),
            ),
            ("youtube.com/live/dQw4w9WgXcQ?si=abc", Some("dQw4w9WgXcQ")),
            (
                "https://m.youtube.com/live/dQw4w9WgXcQ/",
                Some("dQw4w9WgXcQ"),
            ),
            ("https://youtu.be/dQw4w9WgXcQ?t=5", Some("dQw4w9WgXcQ")),
            (
                "https://www.youtube.com/live_chat?is_popout=1&v=dQw4w9WgXcQ",
                Some("dQw4w9WgXcQ"),
            ),
            ("https://example.com/watch?v=dQw4w9WgXcQ", None),
            ("https://www.youtube.com/watch?list=x", None),
            ("abc&x=1", None),
            ("abc def", None),
            ("https://youtu.be/", None),
            // The scheme and host in any case; the ID keeps its own.
            (
                "HTTPS://WWW.YouTube.com/watch?v=dQw4w9WgXcQ",
                Some("dQw4w9WgXcQ"),
            ),
            ("Youtu.Be/dQw4w9WgXcQ", Some("dQw4w9WgXcQ")),
            ("https://youtube.com/WATCH?v=dQw4w9WgXcQ", None),
        ] {
            assert_eq!(chat_target(video), id.map(Target::Video), "{video}");
        }
        assert_eq!(chat_target(""), Some(Target::Nothing));
        assert_eq!(chat_target("  "), Some(Target::Nothing));
    }

    #[test]
    fn channels_come_from_handles_and_links() {
        for (video, path) in [
            ("@SomeChannel", Some("@SomeChannel")),
            (" @some.channel-1_x ", Some("@some.channel-1_x")),
            ("@チャンネル", Some("@チャンネル")),
            ("https://www.youtube.com/@channel/live", Some("@channel")),
            ("youtube.com/@channel", Some("@channel")),
            (
                "https://m.youtube.com/@channel/streams?x=1",
                Some("@channel"),
            ),
            (
                "https://www.youtube.com/channel/UCBJycsmduvYEL83R_U4JriQ",
                Some("channel/UCBJycsmduvYEL83R_U4JriQ"),
            ),
            (
                "https://www.youtube.com/channel/UCBJycsmduvYEL83R_U4JriQ/live",
                Some("channel/UCBJycsmduvYEL83R_U4JriQ"),
            ),
            (
                "https://www.youtube.com/c/SomeName/live",
                Some("c/SomeName"),
            ),
            ("https://www.youtube.com/user/someone", Some("user/someone")),
            // Nothing that could reshape the URL the script reads.
            ("@", None),
            ("@a/b", None),
            ("@a?b", None),
            ("@a%2F", None),
            ("@a b", None),
            ("https://www.youtube.com/@", None),
            ("https://www.youtube.com/@a%2e", None),
            ("https://www.youtube.com/channel/", None),
            ("https://www.youtube.com/channel/UC%2F", None),
            ("https://www.youtube.com/c/", None),
            ("https://www.youtube.com/feed/trending", None),
            ("https://www.youtube.com/channel", None),
            ("https://example.com/@channel", None),
        ] {
            assert_eq!(
                chat_target(video),
                path.map(|p| Target::Channel(p.into())),
                "{video}"
            );
        }
        let long = format!("@{}", "a".repeat(101));
        assert_eq!(chat_target(&long), None);
    }

    #[test]
    fn the_script_is_called_with_the_view_and_channel() {
        let followed = script("emoji", Some("@a\"quote"));
        assert!(followed.starts_with("// The `youtube_chat` source's built-in script"));
        assert!(
            followed.ends_with(r#"})({"channel":"@a\"quote","view":"emoji"});"#),
            "{}",
            &followed[followed.len() - 60..]
        );
        assert!(script("chat", None).ends_with(r#"})({"channel":null,"view":"chat"});"#));
        assert!(followed.len() <= jstream_browser::MAX_SCRIPT_BYTES);
    }
}
