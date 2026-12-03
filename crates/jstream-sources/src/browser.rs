//! The `browser` source: a web page or a
//! local HTML file rendered off screen by the injected [`BrowserBackend`], with its
//! audio recorded like a device's.
//!
//! The page is the `file` asset (`.html` or `.htm`), else `html` (the page itself, at
//! most 128 KiB, its CSS and scripts inline), else `url` (`http://` or `https://`);
//! with none it is blank. It opens at `width` by `height`, capped at `fps` (0 to 60; 0
//! follows the program's base rate, and the engine opens such a page again when that
//! rate changes). `css` (at most 64 KiB; the default makes the background transparent)
//! is live: `update` replaces the page's custom CSS without reloading it.
//! `restart_on_show` reloads the page each time the program shows it again, transparent
//! while it reloads. While no mix draws the source its page is hidden, so it stops
//! painting while its scripts and audio go on, throttled as a background tab's, and its
//! frames keep the last paint.
//!
//! `local_network` (advanced, off by default) lets a page make requests to this
//! computer and the local network; off, the browser crate's request policy refuses
//! them. On, it covers the page's own origin only, and only an `https` page (a page
//! given as `html` is one): Chromium refuses a plain `http` page's local requests. The
//! page API group (`page_api` and the grants under it, none live, all off by default)
//! is in [`page_api`](crate::page_api).
//!
//! Where the backend paints on the GPU (Windows) the picture is only in `gpu_frame`,
//! and `frame` is a transparent frame of the page's size. Where it paints on the CPU
//! (CEF on Linux), `frame` is the latest paint and `next_change` asks again one frame
//! of `fps` later. With no backend `create` fails with `SourceError::NoBackend`; a
//! backend's failure is `SourceError::Browser`. Dropping the source closes the page.

use crate::color::frame_size;
use crate::describe::{asset, kind, param, size};
use crate::page_api::{Feed, Grant, MAX_VALUES_GRANT_BYTES, PageView};
use crate::source::{changed_non_live, setting};
use crate::{Context, Painter, Source, SourceAudio, SourceError, SourceKind};
use jstream_browser::{
    BrowserPage, DEFAULT_CSS, MAX_CSS_BYTES, MAX_FPS, MAX_HTML_BYTES, PageAudio, PageData,
    PageLocation, PageSpec,
};
use jstream_media::{AudioFormat, MediaTime, Timebase, VideoFrame};
use jstream_platform::{AudioInputHandler, AudioStream, GpuFrame};
use jstream_protocol::{KindDescriptor, ParamDescriptor, ParamType, Settings, VisibleIf};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// The kind's ID.
const BROWSER: &str = "browser";

/// Whether sources of `kind` open their page in the injected [`BrowserBackend`]
/// (`browser` and its presets), so a host that sets the backend late must build them
/// again.
///
/// [`BrowserBackend`]: crate::BrowserBackend
pub fn opens_browser(kind: &str) -> bool {
    kind == BROWSER || kind == crate::youtube_chat::KIND
}

/// The longest `url` setting, in characters.
const MAX_URL_CHARS: u32 = 8192;

/// The settings group the page API's grant is shown in.
const PAGE_API_GROUP: &str = "Page API";

/// The `browser` kind.
pub(crate) struct BrowserKind(KindDescriptor);

impl BrowserKind {
    pub(crate) fn new() -> Self {
        let text = |max_len, multiline| ParamType::String { multiline, max_len };
        Self(KindDescriptor {
            params: vec![
                ParamDescriptor {
                    description: Some(
                        "The page's address, http:// or https://. Ignored when a local file \
                         or HTML is set."
                            .into(),
                    ),
                    ..param("url", "URL", text(MAX_URL_CHARS, false), json!(""))
                },
                ParamDescriptor {
                    description: Some(
                        "A local HTML file to show instead of a URL. The page can load files \
                         beside it."
                            .into(),
                    ),
                    ..param("file", "Local file", asset(&["html", "htm"]), Value::Null)
                },
                ParamDescriptor {
                    description: Some(
                        "The page itself, as HTML with its CSS and scripts inline: a graphic \
                         built here instead of loaded from a URL. Ignored when a local file \
                         is set. It can load fonts, images and scripts from the web over \
                         https, but no local files, and reaches this computer and the local \
                         network only when allowed below."
                            .into(),
                    ),
                    ..param(
                        "html",
                        "HTML",
                        text(u32::try_from(MAX_HTML_BYTES).unwrap_or(u32::MAX), true),
                        json!(""),
                    )
                },
                param("width", "Width", size(), json!(1920)),
                param("height", "Height", size(), json!(1080)),
                ParamDescriptor {
                    description: Some(
                        "The most frames a second the page paints. It paints less when \
                         nothing changes. 0 follows the program's frame rate, so a page's \
                         animation is as smooth as the program."
                            .into(),
                    ),
                    ..param(
                        "fps",
                        "Frame rate",
                        ParamType::Int {
                            min: Some(0),
                            max: Some(i64::from(MAX_FPS)),
                            step: Some(1),
                            unit: Some("fps".into()),
                        },
                        json!(0),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "CSS added to the page after it loads. The default makes the page's \
                         background transparent."
                            .into(),
                    ),
                    live: true,
                    ..param(
                        "css",
                        "Custom CSS",
                        text(u32::try_from(MAX_CSS_BYTES).unwrap_or(u32::MAX), true),
                        json!(DEFAULT_CSS),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "Load the page again each time the program shows it again, so its \
                         animations play from the start: for an HTML graphic or a stinger \
                         that should play its entrance every time."
                            .into(),
                    ),
                    live: true,
                    ..param(
                        "restart_on_show",
                        "Restart when shown",
                        ParamType::Bool,
                        json!(false),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "Let a page from the internet make requests to this computer and \
                         the local network (localhost, 192.168.x.x and the like), for \
                         widgets that talk to an app running here. Off, those requests are \
                         refused. It covers the page's own origin only, and only a page loaded \
                         over https. A local file or a page on the local network may always."
                            .into(),
                    ),
                    advanced: true,
                    ..param(
                        "local_network",
                        "Allow local network",
                        ParamType::Bool,
                        json!(false),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "Give the page window.jstream: the engine's clock, so it moves in step \
                         with native motion and other pages, and whether this source is \
                         shown on program and preview. Each kind of data below is its own \
                         checkbox."
                            .into(),
                    ),
                    warning: Some("A page from the web can send what it reads anywhere.".into()),
                    group: Some(PAGE_API_GROUP.into()),
                    ..param("page_api", "Page API", ParamType::Bool, json!(false))
                },
                ParamDescriptor {
                    description: Some(
                        "Also give the page the program and preview scenes' names.".into(),
                    ),
                    warning: Some("Preview scene names can say what hasn't been shown yet.".into()),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api")),
                    ..param("page_api_scenes", "Scenes", ParamType::Bool, json!(false))
                },
                ParamDescriptor {
                    description: Some(
                        "Also give the page the shared values named below, set with \
                         values.set."
                            .into(),
                    ),
                    warning: Some(
                        "The page can read these values, and a page from the web can send \
                         them anywhere."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api")),
                    ..param(
                        "page_api_shared_values",
                        "Shared values",
                        ParamType::Bool,
                        json!(false),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "The shared values the page may read: names or prefixes ending in \
                         .*, separated by commas (status.text, counter.*)."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api_shared_values")),
                    ..param(
                        "page_api_values",
                        "Value names",
                        text(
                            u32::try_from(MAX_VALUES_GRANT_BYTES).unwrap_or(u32::MAX),
                            false,
                        ),
                        json!(""),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "Also give the page one bus's levels and spectrum bands, after its \
                         fader, with jstream.levels(). Never its samples."
                            .into(),
                    ),
                    warning: Some(
                        "A page given a bus can follow the shape of its sound, and a page \
                         from the web can send that anywhere. Give it only the bus it shows."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api")),
                    ..param(
                        "page_api_audio",
                        "Audio levels",
                        ParamType::Bool,
                        json!(false),
                    )
                },
                ParamDescriptor {
                    description: Some("The bus whose levels the page may read.".into()),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api_audio")),
                    ..param("page_api_bus", "Bus", ParamType::Bus, Value::Null)
                },
                ParamDescriptor {
                    description: Some(
                        "Also give the page the engine's tempo: the tempo.* shared values, \
                         and the tempo in jstream.midi()'s reading."
                            .into(),
                    ),
                    warning: Some(
                        "A page given the tempo can follow the song's beat and transport, \
                         and a page from the web can send that anywhere."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api")),
                    ..param("page_api_tempo", "Tempo", ParamType::Bool, json!(false))
                },
                ParamDescriptor {
                    description: Some(
                        "Also give the page one MIDI input's held notes, controllers and \
                         latest notes, with jstream.midi(); its tempo too while \
                         Tempo is on."
                            .into(),
                    ),
                    // The tempo grant's warning, as the decision on it words it.
                    warning: Some(
                        "A page given MIDI sees every note and control on its port.".into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api")),
                    ..param("page_api_midi", "MIDI", ParamType::Bool, json!(false))
                },
                ParamDescriptor {
                    description: Some(
                        "The MIDI input the page may read: a MIDI port's or JTunnel sender's \
                         name. Empty gives it every input at once."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api_midi")),
                    ..param(
                        "page_api_midi_input",
                        "MIDI input",
                        text(crate::midi::MAX_INPUT_NAME as u32, false),
                        json!(""),
                    )
                },
                ParamDescriptor {
                    description: Some(
                        "Also give the page one JTunnel sender's live DAW data, every key's \
                         newest message, with jstream.data() and a data event for each key \
                         that changes."
                            .into(),
                    ),
                    warning: Some(
                        "A page given DAW data sees the sender's transport, mixer, clips and \
                         notes, and a page from the web can send that anywhere."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api")),
                    ..param("page_api_data", "DAW data", ParamType::Bool, json!(false))
                },
                ParamDescriptor {
                    description: Some(
                        "The JTunnel sender whose data the page may read, by name. Empty \
                         gives it whichever sender has each key."
                            .into(),
                    ),
                    group: Some(PAGE_API_GROUP.into()),
                    visible_if: Some(page_api_on("page_api_data")),
                    ..param(
                        "page_api_data_input",
                        "DAW data sender",
                        text(crate::page_api::MAX_DATA_INPUT as u32, false),
                        json!(""),
                    )
                },
            ],
            ..kind(BROWSER, "Browser", true, true)
        })
    }
}

/// Shown only while the checkbox `param` is on.
fn page_api_on(param: &str) -> VisibleIf {
    VisibleIf {
        param: param.into(),
        equals: json!(true),
    }
}

impl SourceKind for BrowserKind {
    fn descriptor(&self) -> &KindDescriptor {
        &self.0
    }

    fn create(&self, settings: &Settings, ctx: &Context) -> Result<Box<dyn Source>, SourceError> {
        open(
            &self.0,
            settings,
            ctx,
            location(settings, ctx)?,
            String::new(),
        )
    }
}

/// The frames a second a page paints: its `fps` setting, or the program's frame rate for
/// 0, at most [`MAX_FPS`].
pub(crate) fn page_fps(settings: &Settings, ctx: &Context) -> Result<u32, SourceError> {
    let fps = setting(settings, "fps")?
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| *v <= MAX_FPS)
        .ok_or_else(|| SourceError::Setting {
            param: "fps".into(),
            reason: format!("must be a whole number from 0 to {MAX_FPS}"),
        })?;
    Ok(if fps == 0 {
        ctx.program_fps().clamp(1, MAX_FPS)
    } else {
        fps
    })
}

/// Opens a page at `location` with the `width`, `height`, `fps` and `css` settings: a
/// `browser` source, or a kind built on one (`youtube_chat`), which may add its own
/// built-in `script` (empty for none, [`PageSpec::script`]). `descriptor` is the
/// kind's, for telling live changes from restarts.
pub(crate) fn open(
    descriptor: &KindDescriptor,
    settings: &Settings,
    ctx: &Context,
    location: PageLocation,
    script: String,
) -> Result<Box<dyn Source>, SourceError> {
    let size = frame_size(settings, &ctx.limits)?;
    let fps = page_fps(settings, ctx)?;
    let css = css(settings)?.to_owned();
    let backend = ctx
        .browser
        .as_ref()
        .ok_or(SourceError::NoBackend { backend: "browser" })?;
    // The transparent stand-in `frame` returns (see `BrowserSource::frame`), made
    // before the page opens so a size the limits refuse opens nothing.
    let blank = Arc::new(crate::color::rgba_frame(
        size,
        vec![
            0;
            usize::try_from(u64::from(size.width()) * u64::from(size.height()) * 4).map_err(
                |_| jstream_media::MediaError::Overflow {
                    what: "a browser frame",
                }
            )?
        ],
        MediaTime::zero(Timebase::MILLIS),
    )?);
    // A kind built on `browser` without the setting (`youtube_chat`) never opts in.
    let local_network = settings
        .get("local_network")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let grant = Grant::of(settings)?;
    let page = backend.open(&PageSpec {
        location,
        size,
        fps,
        css,
        script,
        local_network,
        page_api: grant.as_ref().map(Grant::api),
    })?;
    let audio: Arc<dyn SourceAudio> = Arc::new(PageAudioOf(Arc::clone(page.audio())));
    Ok(Box::new(BrowserSource {
        descriptor: descriptor.clone(),
        settings: settings.clone(),
        page: Arc::new(Page {
            on_cpu: page.paints_on_cpu(),
            page: Mutex::new(page),
            blank,
            every_ms: i64::from(1000_u32.div_ceil(fps)),
        }),
        audio,
        feed: grant.map(|grant| {
            let scope = grant
                .bus
                .as_ref()
                .zip(ctx.audio.as_ref())
                .map(|(bus, scopes)| scopes.bus(bus));
            let midi = grant
                .midi
                .as_deref()
                .zip(ctx.midi.as_ref())
                .map(|(input, inputs)| inputs.drawn(input));
            let feed = Feed::new(grant, fps, scope);
            let feed = match midi {
                Some(state) => feed.with_midi(state),
                None => feed,
            };
            match &ctx.data {
                Some(data) => feed.with_data(data.clone()),
                None => feed,
            }
        }),
        hidden: false,
    }))
}

/// Where the page loads from: the `file` asset when it is set, else the `html` when it
/// isn't blank, else the `url`.
fn location(settings: &Settings, ctx: &Context) -> Result<PageLocation, SourceError> {
    if let Some((root, path)) = crate::source::asset(settings, "file")? {
        return Ok(PageLocation::File(ctx.assets.resolve(root, &path)?));
    }
    // A kind built on `browser` without the setting (`youtube_chat`) has no HTML.
    if let Some(html) = settings.get("html") {
        let html = html.as_str().ok_or_else(|| SourceError::Setting {
            param: "html".into(),
            reason: "must be a string".into(),
        })?;
        let page = PageLocation::html(html).map_err(|e| SourceError::Setting {
            param: "html".into(),
            reason: e.to_string(),
        })?;
        if page != PageLocation::Blank {
            return Ok(page);
        }
    }
    let url = setting(settings, "url")?
        .as_str()
        .ok_or_else(|| SourceError::Setting {
            param: "url".into(),
            reason: "must be a string".into(),
        })?;
    PageLocation::web(url).map_err(|e| SourceError::Setting {
        param: "url".into(),
        reason: e.to_string(),
    })
}

/// The `css` setting, at most [`MAX_CSS_BYTES`] bytes.
fn css(settings: &Settings) -> Result<&str, SourceError> {
    setting(settings, "css")?
        .as_str()
        .filter(|css| css.len() <= MAX_CSS_BYTES)
        .ok_or_else(|| SourceError::Setting {
            param: "css".into(),
            reason: format!("must be text of at most {MAX_CSS_BYTES} bytes"),
        })
}

/// A running `browser` source: an open page.
struct BrowserSource {
    descriptor: KindDescriptor,
    settings: Settings,
    page: Arc<Page>,
    audio: Arc<dyn SourceAudio>,
    /// What a page granted the page API was sent; `None` without a grant.
    feed: Option<Feed>,
    /// Whether the page was told nothing draws it.
    hidden: bool,
}

/// An open page, shared by the source and, for a page that paints on the CPU, its
/// [`Painter`], through which the host takes each new paint without a plan.
struct Page {
    page: Mutex<Box<dyn BrowserPage>>,
    /// Whether it paints on the CPU (CEF on Linux).
    on_cpu: bool,
    /// A transparent frame of the page's size.
    blank: Arc<VideoFrame>,
    /// How often a page that paints on the CPU is looked at again, in milliseconds: one
    /// frame at its frame rate.
    every_ms: i64,
}

impl Page {
    fn lock(&self) -> MutexGuard<'_, Box<dyn BrowserPage>> {
        self.page.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Painter for Page {
    /// Nothing to draw: the page paints itself.
    fn paint(&self, _: MediaTime) {}

    /// The page's latest paint where its backend paints on the CPU, else a transparent
    /// frame of the page's size: see [`Source::frame`].
    fn frame(&self) -> Arc<VideoFrame> {
        self.lock()
            .cpu_frame()
            .unwrap_or_else(|| Arc::clone(&self.blank))
    }

    /// A page that paints on the CPU is looked at again every frame of its frame rate;
    /// one on the GPU has a frame of its own, and its stand-in never changes.
    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        if !self.on_cpu {
            return None;
        }
        let ms = i64::try_from(crate::source::millis(at)).unwrap_or(i64::MAX);
        Some(MediaTime::new(
            ms.saturating_add(self.every_ms),
            Timebase::MILLIS,
        ))
    }
}

impl Source for BrowserSource {
    /// The page's latest paint where its backend paints on the CPU (CEF on
    /// Linux), else a transparent frame of the page's size: the page itself is then
    /// only on the GPU ([`gpu_frame`](Source::gpu_frame)), and is never copied to the
    /// CPU. Before its first paint it is the transparent frame either way.
    fn frame(&mut self, _: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        Ok(Painter::frame(&*self.page))
    }

    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        Painter::next_change(&*self.page, at)
    }

    /// Why the page didn't load, as its backend reports its last load
    /// ([`BrowserPage::load_failure`]): an unknown host, no network, a 404.
    fn failure(&self) -> Option<String> {
        self.page.lock().load_failure()
    }

    /// A page that paints on the CPU's: the host takes each new paint on its own
    /// thread, without a plan. One that paints on the GPU has none.
    fn painter(&self) -> Option<Arc<dyn Painter>> {
        let painter: Arc<dyn Painter> = self.page.clone();
        self.page.on_cpu.then_some(painter)
    }

    /// Reloads the page when `restart_on_show` is set (a kind built on `browser` without
    /// it never does).
    fn show(&mut self, _: MediaTime) {
        if self
            .settings
            .get("restart_on_show")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            self.page.lock().reload();
        }
    }

    /// Loads the page again (`source.restart`).
    fn restart(&mut self, _: MediaTime) {
        self.page.lock().reload();
    }

    /// Hides the page while nothing draws it, so it stops painting, and shows it
    /// again when something does.
    fn set_drawn(&mut self, drawn: bool) {
        if self.hidden == drawn {
            self.hidden = !drawn;
            self.page.lock().set_hidden(!drawn);
        }
    }

    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        if let Some(param) = changed_non_live(&self.descriptor, &self.settings, settings) {
            return Err(SourceError::NotLive {
                param: param.to_owned(),
            });
        }
        let css = css(settings)?;
        if Some(css) != self.settings.get("css").and_then(Value::as_str) {
            self.page.lock().set_css(css);
        }
        self.settings = settings.clone();
        Ok(())
    }

    fn gpu_frame(&mut self) -> Option<GpuFrame> {
        self.page.lock().frame()
    }

    fn audio(&self) -> Option<Arc<dyn SourceAudio>> {
        Some(Arc::clone(&self.audio))
    }

    fn page_api(&self) -> bool {
        self.feed.is_some()
    }

    fn page_view(&mut self, view: &PageView<'_>) -> Option<MediaTime> {
        let feed = self.feed.as_mut()?;
        let data = feed.view(view);
        feed.post(data);
        if let Some(data) = feed.flush(view.now) {
            self.page.lock().send_data(data);
        }
        feed.due()
    }

    /// Sends a clock anchor when one is due, its lead taking in how old the page's
    /// latest frame is now (frames are stamped on the media clock as they arrive), with
    /// whatever else is waiting, once a page frame has passed since the last update.
    fn page_clock(&mut self, now: MediaTime) {
        let Some(feed) = &mut self.feed else {
            return;
        };
        let page = self.page.lock();
        let pts = page
            .frame()
            .map(|frame| frame.info().pts)
            .or_else(|| page.cpu_frame().map(|frame| frame.info().pts));
        drop(page);
        let age = pts.map(|pts| now.as_secs_f64() - pts.as_secs_f64());
        if let Some(clock) = feed.clock(now, age) {
            feed.post(PageData {
                clock: Some(clock),
                ..PageData::default()
            });
        }
        if let Some(data) = feed.flush(now) {
            self.page.lock().send_data(data);
        }
    }
}

/// A page's audio as a [`SourceAudio`].
struct PageAudioOf(Arc<PageAudio>);

impl SourceAudio for PageAudioOf {
    fn format(&self) -> AudioFormat {
        PageAudio::format()
    }

    fn open(&self, handler: Box<dyn AudioInputHandler>) -> Box<dyn AudioStream> {
        Box::new(self.0.open(handler))
    }
}

#[cfg(test)]
mod tests {
    use super::page_fps;
    use crate::source::Context;
    use jstream_protocol::Settings;
    use serde_json::json;

    /// An `fps` of 0 is the program's rate (the default while none is set); any other
    /// is the page's own, and past `MAX_FPS` is refused.
    #[test]
    fn an_fps_of_0_is_the_programs_frame_rate() {
        let at = |fps: serde_json::Value| -> Settings {
            std::iter::once(("fps".to_owned(), fps)).collect()
        };
        let unset = Context::default();
        let sixty = Context {
            frame_rate: 60,
            ..Context::default()
        };
        assert_eq!(page_fps(&at(json!(0)), &unset).ok(), Some(30));
        assert_eq!(page_fps(&at(json!(0)), &sixty).ok(), Some(60));
        assert_eq!(page_fps(&at(json!(24)), &sixty).ok(), Some(24));
        assert!(page_fps(&at(json!(61)), &sixty).is_err());
        assert!(page_fps(&at(json!(-1)), &sixty).is_err());
    }
}
