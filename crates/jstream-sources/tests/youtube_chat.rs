//! The `youtube_chat` preset against `jstream-browser`'s in-memory backend: the video
//! setting becomes the popout chat page, and the rest behaves as a `browser` source.

use std::sync::Arc;

use jstream_browser::fake::FakeBrowser;
use jstream_browser::{BrowserBackend, PageLocation};
use jstream_protocol::Settings;
use jstream_sources::{Context, Registry, SourceError, YOUTUBE_CHAT_CSS, needs_restart};
use serde_json::{Value, json};

fn settings(patch: &[(&str, Value)]) -> Settings {
    let registry = Registry::builtin();
    let kind = registry.descriptor("youtube_chat").expect("the chat kind");
    let mut settings: Settings = kind
        .params
        .iter()
        .map(|p| (p.id.clone(), p.default.clone()))
        .collect();
    for (id, value) in patch {
        settings.insert(*id, value.clone());
    }
    settings
}

fn ctx(browser: &Arc<FakeBrowser>) -> Context {
    Context {
        browser: Some(Arc::clone(browser) as Arc<dyn BrowserBackend>),
        ..Context::default()
    }
}

#[test]
fn the_kind_is_a_browser_preset_with_live_css() {
    let registry = Registry::builtin();
    let kind = registry.descriptor("youtube_chat").expect("registered");
    assert_eq!(kind.name, "YouTube chat");
    let ids: Vec<(&str, bool)> = kind
        .params
        .iter()
        .map(|p| (p.id.as_str(), p.live))
        .collect();
    assert_eq!(
        ids,
        [
            ("video", false),
            ("view", false),
            ("width", false),
            ("height", false),
            ("fps", false),
            ("css", true)
        ]
    );
    let restyled = settings(&[("css", json!("body { color: red; }"))]);
    assert!(!needs_restart(kind, &settings(&[]), &restyled));
}

#[test]
fn a_video_link_opens_its_popout_chat_page() {
    let browser = FakeBrowser::new();
    let ctx = ctx(&browser);
    let source = Registry::builtin()
        .create(
            "youtube_chat",
            &settings(&[(
                "video",
                json!("https://www.youtube.com/live/dQw4w9WgXcQ?si=x"),
            )]),
            &ctx,
        )
        .expect("a page");
    let pages = browser.pages();
    let spec = pages[0].spec();
    assert_eq!(
        spec.location,
        PageLocation::Web("https://www.youtube.com/live_chat?is_popout=1&v=dQw4w9WgXcQ".into())
    );
    assert_eq!((spec.size.width(), spec.size.height()), (400, 600));
    assert_eq!(spec.css, YOUTUBE_CHAT_CSS);
    // The chat log view, following no channel.
    assert!(
        spec.script
            .ends_with(r#"({"channel":null,"view":"chat"});"#),
        "{}",
        spec.script
    );
    drop(source);
    assert!(pages[0].is_closed());
}

#[test]
fn no_video_is_a_blank_page_and_a_bad_one_opens_nothing() {
    let browser = FakeBrowser::new();
    let ctx = ctx(&browser);
    let _blank = Registry::builtin()
        .create("youtube_chat", &settings(&[]), &ctx)
        .expect("a blank page");
    assert_eq!(browser.pages()[0].spec().location, PageLocation::Blank);
    assert_eq!(
        browser.pages()[0].spec().script,
        "",
        "a blank page runs no script"
    );

    for bad in [
        "https://example.com/watch?v=abc",
        "id&autoplay=1",
        "@name/live",
        "https://www.youtube.com/feed/trending",
    ] {
        let err = Registry::builtin()
            .create("youtube_chat", &settings(&[("video", json!(bad))]), &ctx)
            .err()
            .expect("refused");
        assert!(
            matches!(&err, SourceError::Setting { param, .. } if param == "video"),
            "{bad}: {err}"
        );
    }
    assert_eq!(browser.pages().len(), 1, "nothing opens for a bad video");
}

#[test]
fn a_channel_opens_the_start_page_with_a_script_that_follows_it() {
    let browser = FakeBrowser::new();
    let ctx = ctx(&browser);
    for (video, followed) in [
        ("@SomeChannel", "@SomeChannel"),
        ("https://www.youtube.com/@SomeChannel/live", "@SomeChannel"),
        (
            "https://www.youtube.com/channel/UCBJycsmduvYEL83R_U4JriQ",
            "channel/UCBJycsmduvYEL83R_U4JriQ",
        ),
    ] {
        let _source = Registry::builtin()
            .create(
                "youtube_chat",
                &settings(&[("video", json!(video)), ("view", json!("latest"))]),
                &ctx,
            )
            .expect("a page");
        let pages = browser.pages();
        let spec = pages.last().expect("a page").spec();
        assert_eq!(
            spec.location,
            PageLocation::Web("https://www.youtube.com/robots.txt".into()),
            "{video}"
        );
        assert!(
            spec.script
                .ends_with(&format!(r#"({{"channel":"{followed}","view":"latest"}});"#)),
            "{video}: {}",
            &spec.script[spec.script.len() - 80..]
        );
    }
}

#[test]
fn each_view_reaches_the_script_and_a_bad_one_opens_nothing() {
    let browser = FakeBrowser::new();
    let ctx = ctx(&browser);
    for view in ["chat", "latest", "emoji"] {
        let _source = Registry::builtin()
            .create(
                "youtube_chat",
                &settings(&[("video", json!("dQw4w9WgXcQ")), ("view", json!(view))]),
                &ctx,
            )
            .expect("a page");
        let pages = browser.pages();
        let script = &pages.last().expect("a page").spec().script;
        assert!(
            script.ends_with(&format!(r#""view":"{view}"}});"#)),
            "{view}"
        );
    }
    // A source saved before the view existed shows the chat log.
    let mut old = settings(&[("video", json!("dQw4w9WgXcQ"))]);
    old.0.remove("view");
    let _old = Registry::builtin()
        .create("youtube_chat", &old, &ctx)
        .expect("a page");
    assert!(
        browser.pages()[3]
            .spec()
            .script
            .ends_with(r#""view":"chat"});"#)
    );
    let opened = browser.pages().len();
    let err = Registry::builtin()
        .create(
            "youtube_chat",
            &settings(&[("video", json!("dQw4w9WgXcQ")), ("view", json!("wall"))]),
            &ctx,
        )
        .err()
        .expect("refused");
    assert!(matches!(&err, SourceError::Setting { param, .. } if param == "view"));
    assert_eq!(
        browser.pages().len(),
        opened,
        "nothing opens for a bad view"
    );
}
