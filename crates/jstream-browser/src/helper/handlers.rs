//! CEF's callbacks: the app (command-line switches), and per page a client with its
//! render, audio, life-span, load and request handlers, each forwarding to the page's
//! [`PageShared`], and a permission handler that refuses everything but local network
//! access its request policy allows the requesting origin ([`crate::permission`]). The
//! request handler also answers a page given as HTML with its HTML ([`HtmlPage`],
//! #1035). Plus a task that runs a closure on CEF's UI thread.
//!
//! # Behaviour
//!
//! The audio handler asks for 48 kHz stereo in 10 ms
//! packets and sends each interleaved (mono doubled, channels past two dropped). A stream
//! error fails the page's audio in the engine, which reopens its input, except while the
//! page is closing, when "Socket closed unexpectedly" is CEF's normal end of the stream.

use std::os::raw::c_int;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use cef::*;

use super::PageShared;

/// The handle every one of a page's callback objects carries.
#[derive(Clone)]
pub(crate) struct Page(pub(crate) Arc<PageShared>);

wrap_app! {
    pub(crate) struct JstreamApp {
        granted: super::page_api::Grants,
    }

    impl App {
        fn on_before_command_line_processing(
            &self,
            _process_type: Option<&CefString>,
            command_line: Option<&mut CommandLine>,
        ) {
            let Some(command_line) = command_line else {
                return;
            };
            // Alerts and overlays play sound with nobody there to click.
            command_line.append_switch_with_value(
                Some(&"autoplay-policy".into()),
                Some(&"no-user-gesture-required".into()),
            );
            // No first-run, crash-restore or error dialogs in a browser nobody sees.
            command_line.append_switch(Some(&"no-first-run".into()));
            command_line.append_switch(Some(&"noerrdialogs".into()));
            // No browser window of Chrome's own: the Chrome runtime opens one at start
            // (a visible "New Tab" window) unless told not to, and the helper only ever
            // makes windowless browsers (#1186).
            command_line.append_switch(Some(&"no-startup-window".into()));
            // No Background Fetch: its downloads are the browser's, made after the page
            // that asked for them, and its permission is granted without asking (#2108).
            command_line.append_switch_with_value(
                Some(&"disable-blink-features".into()),
                Some(&"BackgroundFetch".into()),
            );
            // Profiles live in memory and nothing is kept, so on a Linux desktop Chromium
            // has no reason to open the user's keyring, which could prompt to unlock it.
            #[cfg(target_os = "linux")]
            command_line
                .append_switch_with_value(Some(&"password-store".into()), Some(&"basic".into()));
            // The same on macOS: Chromium would otherwise keep its key in the login
            // Keychain, which asks the user again after each update of an ad-hoc signed
            // app.
            #[cfg(target_os = "macos")]
            command_line.append_switch(Some(&"use-mock-keychain".into()));
            // Pages are painted off screen, so on Linux they need no display at all: with
            // neither X11 nor Wayland (a server, a container, CI) Chromium's headless
            // platform stands in.
            #[cfg(target_os = "linux")]
            if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
                command_line.append_switch_with_value(
                    Some(&"ozone-platform".into()),
                    Some(&"headless".into()),
                );
            }
        }

        // Used only in renderer processes: the page API (`page_api.rs`).
        fn render_process_handler(&self) -> Option<RenderProcessHandler> {
            Some(super::page_api::renderer(&self.granted))
        }
    }
}

/// The browser process's app.
pub(crate) fn app() -> App {
    JstreamApp::new(super::page_api::Grants::default())
}

wrap_task! {
    pub(crate) struct FnTask {
        f: Arc<dyn Fn() + Send + Sync>,
    }

    impl Task {
        fn execute(&self) {
            (self.f)();
        }
    }
}

/// A task that runs `f` on the thread it is posted to.
pub(crate) fn task(f: impl Fn() + Send + Sync + 'static) -> Task {
    FnTask::new(Arc::new(f))
}

wrap_client! {
    pub(crate) struct PageClient {
        render: RenderHandler,
        audio: AudioHandler,
        life_span: LifeSpanHandler,
        load: LoadHandler,
        request: RequestHandler,
        permission: PermissionHandler,
    }

    impl Client {
        fn render_handler(&self) -> Option<RenderHandler> {
            Some(self.render.clone())
        }

        fn audio_handler(&self) -> Option<AudioHandler> {
            Some(self.audio.clone())
        }

        fn life_span_handler(&self) -> Option<LifeSpanHandler> {
            Some(self.life_span.clone())
        }

        fn load_handler(&self) -> Option<LoadHandler> {
            Some(self.load.clone())
        }

        fn request_handler(&self) -> Option<RequestHandler> {
            Some(self.request.clone())
        }

        fn permission_handler(&self) -> Option<PermissionHandler> {
            Some(self.permission.clone())
        }

        // Nothing a page's renderer sends is taken: no message from a page reaches the
        // engine.
        fn on_process_message_received(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _source_process: ProcessId,
            _message: Option<&mut ProcessMessage>,
        ) -> c_int {
            1
        }
    }
}

/// The client for one page's browser.
pub(crate) fn client(page: &Arc<PageShared>) -> Client {
    let page = Page(Arc::clone(page));
    PageClient::new(
        PageRender::new(page.clone()),
        PageAudioHandler::new(page.clone()),
        PageLifeSpan::new(page.clone()),
        PageLoad::new(page.clone()),
        PageRequests::new(page.clone()),
        PagePermissions::new(page),
    )
}

wrap_render_handler! {
    pub(crate) struct PageRender {
        page: Page,
    }

    impl RenderHandler {
        fn view_rect(&self, _browser: Option<&mut Browser>, rect: Option<&mut Rect>) {
            if let Some(rect) = rect {
                let (width, height) = self.page.0.size;
                rect.x = 0;
                rect.y = 0;
                rect.width = c_int::try_from(width).unwrap_or(c_int::MAX);
                rect.height = c_int::try_from(height).unwrap_or(c_int::MAX);
            }
        }

        fn screen_info(
            &self,
            _browser: Option<&mut Browser>,
            screen_info: Option<&mut ScreenInfo>,
        ) -> c_int {
            // One CSS pixel is one texture pixel, whatever the desktop's scaling.
            let Some(screen_info) = screen_info else {
                return 0;
            };
            screen_info.device_scale_factor = 1.0;
            1
        }

        fn on_accelerated_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            info: Option<&AcceleratedPaintInfo>,
        ) {
            // Shared textures are Windows' paints; Linux and macOS paint in
            // software.
            #[cfg(windows)]
            {
                // Popups (`<select>` lists) paint separately; an overlay has no use for them.
                if type_ != PaintElementType::VIEW {
                    return;
                }
                let Some(info) = info else {
                    return;
                };
                self.page.0.paint(info.shared_texture_handle);
            }
            #[cfg(not(windows))]
            let _ = (type_, info);
        }

        fn on_paint(
            &self,
            _browser: Option<&mut Browser>,
            type_: PaintElementType,
            _dirty_rects: Option<&[Rect]>,
            buffer: *const u8,
            width: c_int,
            height: c_int,
        ) {
            // Software paints are Linux's and macOS's; Windows paints
            // shared textures.
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            {
                if type_ != PaintElementType::VIEW || buffer.is_null() {
                    return;
                }
                let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height))
                else {
                    return;
                };
                let Some(bytes) = crate::cpu_frames::frame_bytes(width, height) else {
                    return;
                };
                // SAFETY: CEF passes the view's whole paint, `width` × `height` BGRA8
                // pixels with no row padding, valid and unchanged for the duration of
                // this callback, which the slice doesn't outlive.
                let bgra = unsafe { std::slice::from_raw_parts(buffer, bytes) };
                self.page.0.paint(bgra, width, height);
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            let _ = (type_, buffer, width, height);
        }
    }
}

wrap_audio_handler! {
    pub(crate) struct PageAudioHandler {
        page: Page,
    }

    impl AudioHandler {
        fn audio_parameters(
            &self,
            _browser: Option<&mut Browser>,
            params: Option<&mut AudioParameters>,
        ) -> c_int {
            let Some(params) = params else {
                return 0;
            };
            params.channel_layout = ChannelLayout::LAYOUT_STEREO;
            params.sample_rate = c_int::try_from(crate::PageAudio::rate()).unwrap_or(48_000);
            // 10 ms packets, which spike S4 saw CEF honour.
            params.frames_per_buffer = params.sample_rate / 100;
            // Capture this browser's audio instead of playing it.
            1
        }

        fn on_audio_stream_started(
            &self,
            _browser: Option<&mut Browser>,
            _params: Option<&AudioParameters>,
            channels: c_int,
        ) {
            let channels = usize::try_from(channels).unwrap_or(0);
            self.page.0.channels.store(channels, std::sync::atomic::Ordering::Release);
        }

        fn on_audio_stream_packet(
            &self,
            _browser: Option<&mut Browser>,
            data: *mut *const f32,
            frames: c_int,
            _pts: i64,
        ) {
            // `pts` looks like milliseconds since boot, not CEF's documented Unix time
            // (ARCH › Browser source); the engine stamps packets as they arrive instead.
            let page = &self.page.0;
            let channels = page.channels.load(std::sync::atomic::Ordering::Acquire).min(2);
            let Ok(frames) = usize::try_from(frames) else {
                return;
            };
            if data.is_null() || channels == 0 {
                return;
            }
            let mut planes: [&[f32]; 2] = [&[], &[]];
            for (ch, plane) in planes.iter_mut().enumerate().take(channels) {
                // SAFETY: CEF passes one plane pointer per channel of the stream
                // (`OnAudioStreamStarted`'s count, of which this reads at most two) in
                // `data`, valid for the duration of this callback.
                let samples = unsafe { *data.add(ch) };
                if samples.is_null() {
                    return;
                }
                // SAFETY: each plane holds `frames` `f32` samples, valid and unchanged
                // for the duration of this callback, which the slice doesn't outlive.
                *plane = unsafe { std::slice::from_raw_parts(samples, frames) };
            }
            page.audio(&planes[..channels], frames);
        }

        fn on_audio_stream_error(
            &self,
            _browser: Option<&mut Browser>,
            message: Option<&CefString>,
        ) {
            // CEF reports "Socket closed unexpectedly" whenever a page closes (spike S4):
            // that is the stream's end, not a fault.
            let page = &self.page.0;
            if page.is_closing() {
                return;
            }
            page.audio_failed(message.map(|m| m.to_string()).unwrap_or_default());
        }
    }
}

wrap_life_span_handler! {
    pub(crate) struct PageLifeSpan {
        page: Page,
    }

    impl LifeSpanHandler {
        fn on_before_popup(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _popup_id: c_int,
            _target_url: Option<&CefString>,
            _target_frame_name: Option<&CefString>,
            _target_disposition: WindowOpenDisposition,
            _user_gesture: c_int,
            _popup_features: Option<&PopupFeatures>,
            _window_info: Option<&mut WindowInfo>,
            _client: Option<&mut Option<Client>>,
            _settings: Option<&mut BrowserSettings>,
            _extra_info: Option<&mut Option<DictionaryValue>>,
            _no_javascript_access: Option<&mut c_int>,
        ) -> c_int {
            // No pop-up windows: nobody would see them, and nothing would close them.
            1
        }

        fn on_after_created(&self, browser: Option<&mut Browser>) {
            if let Some(browser) = browser {
                self.page.0.created(browser.clone());
            }
        }

        fn on_before_close(&self, _browser: Option<&mut Browser>) {
            self.page.0.closed();
        }
    }
}

wrap_load_handler! {
    pub(crate) struct PageLoad {
        page: Page,
    }

    impl LoadHandler {
        fn on_load_start(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _transition_type: TransitionType,
        ) {
            if let Some(frame) = frame
                && frame.is_main() == 1
            {
                self.page.0.load_started();
                self.page.0.document_started(frame);
            }
        }

        fn on_load_error(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            error_code: Errorcode,
            _error_text: Option<&CefString>,
            _failed_url: Option<&CefString>,
        ) {
            // An aborted load was replaced by another, whose end or deadline ends the
            // hold; the old document may still be the one painting until then.
            if let Some(frame) = frame
                && frame.is_main() == 1
                && error_code != Errorcode::ABORTED
            {
                self.page.0.load_finished();
                // The code only, never the text or URL, which may name a local path.
                self.page.0.load_ended(error_code.get_raw(), 0);
            }
        }

        fn on_load_end(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            http_status_code: c_int,
        ) {
            if let Some(frame) = frame
                && frame.is_main() == 1
            {
                self.page.0.loaded(frame);
                self.page.0
                    .load_ended(0, u32::try_from(http_status_code).unwrap_or(0));
            }
        }
    }
}

wrap_request_handler! {
    pub(crate) struct PageRequests {
        page: Page,
    }

    impl RequestHandler {
        fn on_before_browse(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _user_gesture: c_int,
            _is_redirect: c_int,
        ) -> c_int {
            // A navigation of a frame inside the page, `about:` ones included, which never
            // reach `on_before_resource_load`: a frame from the web inside a file or blank
            // page may not become an opaque document (#2082). Returning 1 cancels it.
            let (Some(frame), Some(request)) = (frame, request) else {
                return 0;
            };
            if frame.is_main() == 1 {
                return 0;
            }
            let url = CefString::from(&request.url()).to_string();
            let current = CefString::from(&frame.url()).to_string();
            let page = &self.page.0;
            match page.policy.check_frame_navigation(&url, None, &current) {
                crate::Verdict::Allow => 0,
                crate::Verdict::Deny(reason) => {
                    page.denied(resource_kind(request.resource_type()), &url, reason);
                    1
                }
            }
        }

        fn resource_request_handler(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            _request: Option<&mut Request>,
            is_navigation: c_int,
            _is_download: c_int,
            request_initiator: Option<&CefString>,
            _disable_default_handling: Option<&mut c_int>,
        ) -> Option<ResourceRequestHandler> {
            // Every request of the page, navigations included, goes past its policy, as
            // the origin that makes it (#721): only this callback names it, so each
            // request gets a handler that holds it. An opaque one is judged by the frames
            // it was made in (#2082).
            let initiator = request_initiator
                .map(|origin| origin.to_string())
                .filter(|origin| !origin.is_empty());
            let frames = frame.map_or_else(Vec::new, |frame| frame_urls(frame, is_navigation != 0));
            let initiator = crate::RequestPolicy::initiator_in(initiator.as_deref(), &frames)
                .map(str::to_owned);
            Some(PageResources::new(
                self.page.clone(),
                initiator,
                Arc::new(AtomicBool::new(false)),
            ))
        }
    }
}

/// The URLs of the frames a request was made in, nearest first, up to the main frame
/// ([`RequestPolicy::initiator_in`](crate::RequestPolicy::initiator_in)): `frame` and the
/// frames above it, or for a navigation, which `frame` is the target of, only those above.
fn frame_urls(frame: &Frame, navigation: bool) -> Vec<String> {
    let mut urls = Vec::new();
    let mut next = if navigation {
        frame.parent()
    } else {
        Some(frame.clone())
    };
    // A frame tree is never this deep; the bound keeps a cycle from hanging the thread.
    while let Some(frame) = next.filter(|_| urls.len() < 64) {
        urls.push(CefString::from(&frame.url()).to_string());
        next = frame.parent();
    }
    urls
}

wrap_resource_request_handler! {
    pub(crate) struct PageResources {
        page: Page,
        // The origin of the document making the request (CEF's `request_initiator`), or
        // `None` for one the browser itself started.
        initiator: Option<String>,
        // Whether this request is the main-frame load the helper started (the page's
        // first load, a reload it asked for, or a redirect of one), #1069. Shared by the
        // handler's clones, as CEF holds it by reference.
        own_load: Arc<AtomicBool>,
    }

    impl ResourceRequestHandler {
        fn on_before_resource_load(
            &self,
            _browser: Option<&mut Browser>,
            frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _callback: Option<&mut Callback>,
        ) -> ReturnValue {
            let Some(request) = request else {
                return ReturnValue::CANCEL;
            };
            let url = CefString::from(&request.url()).to_string();
            let page = &self.page.0;
            let main_frame = request.resource_type() == ResourceType::MAIN_FRAME;
            let verdict = if main_frame {
                let get = CefString::from(&request.method())
                    .to_string()
                    .eq_ignore_ascii_case("GET");
                let own_load = page.policy.take_own_load(&url, get);
                self.own_load.store(own_load, Ordering::Release);
                page.policy
                    .check_main_frame_from(&url, self.initiator.as_deref(), own_load)
            } else if request.resource_type() == ResourceType::SUB_FRAME {
                // The document the frame holds now, which this navigation would replace.
                let current = frame.map(|frame| CefString::from(&frame.url()).to_string());
                page.policy.check_subframe_from(
                    &url,
                    self.initiator.as_deref(),
                    current.as_deref().unwrap_or_default(),
                )
            } else {
                page.policy.check_from(&url, self.initiator.as_deref())
            };
            match verdict {
                crate::Verdict::Allow => {
                    // Before the new document exists, so its requests are judged by where
                    // the main frame now is.
                    if main_frame {
                        page.policy.main_frame_to(&url);
                    }
                    ReturnValue::CONTINUE
                }
                crate::Verdict::Deny(reason) => {
                    // The URL may be a local path, which the engine's logs must never
                    // name: it gets the count, the request's kind and the URL's scheme.
                    page.denied(resource_kind(request.resource_type()), &url, reason);
                    ReturnValue::CANCEL
                }
            }
        }

        // The page given as HTML is answered here, from the helper's own copy, so its
        // URL never reaches the network (#1035). `on_before_resource_load` has already
        // let only that page's main frame ask for it.
        fn resource_handler(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
        ) -> Option<ResourceHandler> {
            let request = request?;
            let html = self.page.0.html.as_ref()?;
            let url = CefString::from(&request.url()).to_string();
            let get = CefString::from(&request.method())
                .to_string()
                .eq_ignore_ascii_case("GET");
            let page = request.resource_type() == ResourceType::MAIN_FRAME
                && get
                && self.page.0.policy.html_page(&url) == crate::Verdict::Allow;
            page.then(|| HtmlPage::new(Arc::clone(html), Arc::new(AtomicUsize::new(0))))
        }

        fn on_resource_redirect(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            request: Option<&mut Request>,
            _response: Option<&mut Response>,
            new_url: Option<&mut CefString>,
        ) {
            // A redirect's target passes the same policy (#347): a public URL that
            // answers 302 to `http://127.0.0.1/` must not reach it. CEF can't cancel
            // here, so a refused target is replaced by a URL no request may follow
            // (Chromium refuses a redirect to a non-web scheme, and the policy refuses
            // `about:` pages other than blank and srcdoc if it sees the URL again).
            // `try_set` writes into the string CEF passed in; assigning a new `CefString`
            // would only replace this wrapper, and CEF would follow the old target.
            let Some(new_url) = new_url else {
                return;
            };
            let page = &self.page.0;
            let target = new_url.to_string();
            let resource = request.map(|r| r.resource_type());
            let main_frame = resource == Some(ResourceType::MAIN_FRAME);
            let own_load = main_frame && self.own_load.load(Ordering::Acquire);
            let verdict = if main_frame {
                page.policy
                    .check_main_frame_from(&target, self.initiator.as_deref(), own_load)
            } else {
                page.policy.check_from(&target, self.initiator.as_deref())
            };
            match verdict {
                crate::Verdict::Allow => {
                    if main_frame {
                        page.policy.main_frame_to(&target);
                    }
                    // CEF follows the redirect with a new request, through a new handler:
                    // the helper's own load carries over to it by its URL (#1069).
                    if own_load {
                        page.policy.expect_own_load(&target);
                    }
                }
                crate::Verdict::Deny(reason) => {
                    // Counted only once the target is really replaced: `try_set` fails
                    // only when CEF passed no string to write into, and then nothing here
                    // can stop the redirect.
                    if new_url.try_set(REFUSED_REDIRECT) {
                        let kind = resource.map_or(crate::request::OTHER_REQUEST, resource_kind);
                        let redirect = crate::request::REDIRECT;
                        page.denied(&format!("{kind}{redirect}"), &target, reason);
                    }
                }
            }
        }
    }
}

/// What a refused request was, in words, for its description to the engine
/// ([`RefusedRequest`](crate::RefusedRequest)): the name in
/// [`REQUEST_KINDS`](crate::request::REQUEST_KINDS) at the type's place in `TYPES`.
fn resource_kind(kind: ResourceType) -> &'static str {
    const TYPES: [ResourceType; crate::request::REQUEST_KINDS.len()] = [
        ResourceType::MAIN_FRAME,
        ResourceType::SUB_FRAME,
        ResourceType::STYLESHEET,
        ResourceType::SCRIPT,
        ResourceType::IMAGE,
        ResourceType::FONT_RESOURCE,
        ResourceType::SUB_RESOURCE,
        ResourceType::OBJECT,
        ResourceType::MEDIA,
        ResourceType::WORKER,
        ResourceType::SHARED_WORKER,
        ResourceType::PREFETCH,
        ResourceType::FAVICON,
        ResourceType::XHR,
        ResourceType::PING,
        ResourceType::SERVICE_WORKER,
        ResourceType::CSP_REPORT,
        ResourceType::PLUGIN_RESOURCE,
        ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME,
        ResourceType::NAVIGATION_PRELOAD_SUB_FRAME,
    ];
    TYPES
        .iter()
        .zip(crate::request::REQUEST_KINDS)
        .find(|(known, _)| **known == kind)
        .map_or(crate::request::OTHER_REQUEST, |(_, name)| name)
}

// The page given as HTML, as the response to its URL: `200`, `text/html` in UTF-8.
wrap_resource_handler! {
    pub(crate) struct HtmlPage {
        html: Arc<[u8]>,
        // How much of it has been read. Shared by the handler's clones, as CEF holds it
        // by reference.
        read: Arc<AtomicUsize>,
    }

    impl ResourceHandler {
        fn open(
            &self,
            _request: Option<&mut Request>,
            handle_request: Option<&mut c_int>,
            _callback: Option<&mut Callback>,
        ) -> c_int {
            if let Some(handle_request) = handle_request {
                *handle_request = 1;
            }
            1
        }

        fn response_headers(
            &self,
            response: Option<&mut Response>,
            response_length: Option<&mut i64>,
            _redirect_url: Option<&mut CefString>,
        ) {
            if let Some(response) = response {
                response.set_status(200);
                response.set_status_text(Some(&"OK".into()));
                response.set_mime_type(Some(&"text/html".into()));
                response.set_charset(Some(&"utf-8".into()));
                // Nothing is kept: a reload answers the URL again.
                response.set_header_by_name(
                    Some(&"Cache-Control".into()),
                    Some(&"no-store".into()),
                    1,
                );
            }
            if let Some(length) = response_length {
                *length = i64::try_from(self.html.len()).unwrap_or(-1);
            }
        }

        fn read(
            &self,
            data_out: *mut u8,
            bytes_to_read: c_int,
            bytes_read: Option<&mut c_int>,
            _callback: Option<&mut ResourceReadCallback>,
        ) -> c_int {
            let Some(bytes_read) = bytes_read else {
                return 0;
            };
            *bytes_read = 0;
            let at = self.read.load(Ordering::Acquire);
            let left = self.html.get(at..).unwrap_or_default();
            let n = left.len().min(usize::try_from(bytes_to_read).unwrap_or(0));
            if n == 0 || data_out.is_null() {
                // The whole page was read: the response is complete.
                return 0;
            }
            // SAFETY: CEF passes a buffer of `bytes_to_read` bytes, valid for this call,
            // and `n` is no more than that.
            unsafe { std::ptr::copy_nonoverlapping(left.as_ptr(), data_out, n) };
            self.read.store(at + n, Ordering::Release);
            *bytes_read = c_int::try_from(n).unwrap_or(0);
            1
        }
    }
}

/// What a refused redirect is pointed at instead: a URL that loads nothing.
const REFUSED_REDIRECT: &str = "about:jstream-refused";

// `permission.rs` names CEF's local-network prompt bits without depending on CEF.
const _: () = assert!(
    crate::permission::LOCAL_NETWORK_BITS
        == sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_LOCAL_NETWORK_ACCESS_DEPRECATED
            as u32
            | sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_LOCAL_NETWORK as u32
            | sys::cef_permission_request_types_t::CEF_PERMISSION_TYPE_LOOPBACK_NETWORK as u32
);

wrap_permission_handler! {
    pub(crate) struct PagePermissions {
        page: Page,
    }

    impl PermissionHandler {
        fn on_request_media_access_permission(
            &self,
            _browser: Option<&mut Browser>,
            _frame: Option<&mut Frame>,
            _requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut MediaAccessCallback>,
        ) -> c_int {
            match crate::permission::answer_media(requested_permissions) {
                crate::permission::MediaAnswer::Deny => {
                    if let Some(callback) = callback {
                        callback.cancel();
                    }
                }
            }
            // Handled here, never by CEF's default. A request left unanswered (no
            // callback) is never granted either.
            1
        }

        fn on_show_permission_prompt(
            &self,
            _browser: Option<&mut Browser>,
            _prompt_id: u64,
            requesting_origin: Option<&CefString>,
            requested_permissions: u32,
            callback: Option<&mut PermissionPromptCallback>,
        ) -> c_int {
            // Decided for the origin that asks, not the page's starting one (#721). Only a
            // page asks, so a prompt without an origin is judged as an opaque one, never
            // as one the browser started.
            let origin = requesting_origin
                .map(|origin| origin.to_string())
                .filter(|origin| !origin.is_empty())
                .unwrap_or_else(|| "null".to_owned());
            let local_allowed = self.page.0.policy.local_allowed_from(Some(&origin));
            let result = match crate::permission::answer_prompt(requested_permissions, local_allowed) {
                crate::permission::Answer::Accept => PermissionRequestResult::ACCEPT,
                crate::permission::Answer::Deny => PermissionRequestResult::DENY,
            };
            if let Some(callback) = callback {
                callback.cont(result);
            }
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `resource_kind` pairs `TYPES` with `REQUEST_KINDS` by position, so the arrays'
    /// shared length catches a missing entry but not two swapped ones. Every pair is
    /// written out here, so a swap on either side fails (#1883).
    #[test]
    fn each_resource_type_is_named_its_own_kind() {
        let pairs = [
            (ResourceType::MAIN_FRAME, "main frame"),
            (ResourceType::SUB_FRAME, "frame"),
            (ResourceType::STYLESHEET, "stylesheet"),
            (ResourceType::SCRIPT, "script"),
            (ResourceType::IMAGE, "image"),
            (ResourceType::FONT_RESOURCE, "font"),
            (ResourceType::SUB_RESOURCE, "subresource"),
            (ResourceType::OBJECT, "object"),
            (ResourceType::MEDIA, "media"),
            (ResourceType::WORKER, "worker"),
            (ResourceType::SHARED_WORKER, "shared worker"),
            (ResourceType::PREFETCH, "prefetch"),
            (ResourceType::FAVICON, "favicon"),
            (ResourceType::XHR, "fetch"),
            (ResourceType::PING, "ping"),
            (ResourceType::SERVICE_WORKER, "service worker"),
            (ResourceType::CSP_REPORT, "CSP report"),
            (ResourceType::PLUGIN_RESOURCE, "plugin resource"),
            (
                ResourceType::NAVIGATION_PRELOAD_MAIN_FRAME,
                "main frame preload",
            ),
            (ResourceType::NAVIGATION_PRELOAD_SUB_FRAME, "frame preload"),
        ];
        assert_eq!(pairs.len(), crate::request::REQUEST_KINDS.len());
        for (kind, name) in pairs {
            assert_eq!(resource_kind(kind), name);
        }
    }
}
