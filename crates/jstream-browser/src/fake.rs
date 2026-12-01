//! An in-memory [`BrowserBackend`] for tests (feature `fake`): it records the pages it
//! opens, and a test plays audio into them and reads back their CSS and whether they
//! closed. Its pages paint only what a test hands them as a CPU frame
//! ([`FakePageState::paint`]), once the fake is told to paint on the CPU
//! ([`FakeBrowser::paint_on_cpu`]), as the CEF backend does on Linux. A test plays a page's requests through its
//! [`RequestPolicy`] with [`FakePageState::request`].

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use jstream_media::VideoFrame;
use jstream_platform::{GpuContext, GpuFrame};

use crate::{
    BrowserBackend, BrowserError, BrowserPage, PageAudio, PageData, PageSpec, RefusedLog,
    RefusedRequest, RequestPolicy, Verdict,
};

/// A browser that opens pages in memory.
#[derive(Debug, Default)]
pub struct FakeBrowser {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    pages: Vec<Arc<FakePageState>>,
    refuse: Option<BrowserError>,
    device: bool,
    cpu: bool,
}

/// What a test sees of one page the fake opened.
#[derive(Debug)]
pub struct FakePageState {
    spec: PageSpec,
    css: Mutex<Vec<String>>,
    reloads: AtomicUsize,
    hidden: AtomicBool,
    audio: Arc<PageAudio>,
    policy: RequestPolicy,
    refused: RefusedLog,
    closed: AtomicBool,
    cpu: bool,
    painted: Mutex<Option<Arc<VideoFrame>>>,
    data: Mutex<Vec<PageData>>,
    load_failure: Mutex<Option<String>>,
}

impl FakePageState {
    /// The spec the page was opened with.
    pub fn spec(&self) -> &PageSpec {
        &self.spec
    }

    /// Makes the page's last load have failed for `why`, or succeeded with `None`, as
    /// the CEF backend reports it ([`BrowserPage::load_failure`]).
    pub fn set_load_failure(&self, why: Option<&str>) {
        *self
            .load_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = why.map(str::to_owned);
    }

    /// Makes `frame` the page's latest CPU frame.
    pub fn paint(&self, frame: Arc<VideoFrame>) {
        *self.painted.lock().unwrap_or_else(PoisonError::into_inner) = Some(frame);
    }

    /// The CSS it was given after it opened, in order.
    pub fn css_updates(&self) -> Vec<String> {
        self.css
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The page API updates it was sent, in order, and forgets them: as the CEF
    /// backend sends them, so only to a page opened with a page API, and none empty.
    pub fn take_data(&self) -> Vec<PageData> {
        std::mem::take(&mut *self.data.lock().unwrap_or_else(PoisonError::into_inner))
    }

    /// How many times it was reloaded.
    pub fn reloads(&self) -> usize {
        self.reloads.load(Ordering::Acquire)
    }

    /// Whether the engine last told it nothing draws it.
    pub fn hidden(&self) -> bool {
        self.hidden.load(Ordering::Acquire)
    }

    /// Its audio, to push packets into as CEF would.
    pub fn audio(&self) -> &Arc<PageAudio> {
        &self.audio
    }

    /// Makes a request as the page would, and says whether its policy let it through.
    /// A refused one is described as an `image` request
    /// ([`refused_requests`](crate::BrowserPage::refused_requests)).
    pub fn request(&self, url: &str) -> bool {
        match self.policy.check(url) {
            Verdict::Allow => true,
            Verdict::Deny(reason) => {
                self.refused.push(RefusedRequest::new("image", url, reason));
                false
            }
        }
    }

    /// Whether the page was dropped.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }
}

impl FakeBrowser {
    /// A browser with no pages, which opens every page.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Every page opened so far, closed ones included, oldest first.
    pub fn pages(&self) -> Vec<Arc<FakePageState>> {
        self.lock().pages.clone()
    }

    /// Makes every later [`open`](BrowserBackend::open) fail with `error`, or succeed
    /// again with `None`.
    pub fn refuse(&self, error: Option<BrowserError>) {
        self.lock().refuse = error;
    }

    /// Makes pages opened after this paint on the CPU (`on`), as the CEF backend's do on
    /// Linux, or on the GPU, the default.
    pub fn paint_on_cpu(&self, on: bool) {
        self.lock().cpu = on;
    }

    /// Whether the host last gave it a device ([`BrowserBackend::use_device`]).
    pub fn has_device(&self) -> bool {
        self.lock().device
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl BrowserBackend for FakeBrowser {
    fn open(&self, spec: &PageSpec) -> Result<Box<dyn BrowserPage>, BrowserError> {
        let mut state = self.lock();
        if let Some(error) = &state.refuse {
            return Err(error.clone());
        }
        let page = Arc::new(FakePageState {
            spec: spec.clone(),
            css: Mutex::new(Vec::new()),
            reloads: AtomicUsize::new(0),
            hidden: AtomicBool::new(false),
            audio: PageAudio::new(),
            policy: RequestPolicy::for_page(spec),
            refused: RefusedLog::default(),
            closed: AtomicBool::new(false),
            cpu: state.cpu,
            painted: Mutex::new(None),
            data: Mutex::new(Vec::new()),
            load_failure: Mutex::new(None),
        });
        state.pages.push(Arc::clone(&page));
        Ok(Box::new(FakePage(page)))
    }

    fn use_device(&self, gpu: Option<&GpuContext>) {
        self.lock().device = gpu.is_some();
    }
}

/// A page the fake opened.
struct FakePage(Arc<FakePageState>);

impl BrowserPage for FakePage {
    fn frame(&self) -> Option<GpuFrame> {
        None
    }

    fn paints_on_cpu(&self) -> bool {
        self.0.cpu
    }

    fn cpu_frame(&self) -> Option<Arc<VideoFrame>> {
        self.0
            .painted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn set_css(&mut self, css: &str) {
        self.0
            .css
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(css.to_owned());
    }

    /// As a real page: transparent until the test paints the reloaded document.
    fn reload(&mut self) {
        self.0.reloads.fetch_add(1, Ordering::AcqRel);
        *self
            .0
            .painted
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
    }

    fn set_hidden(&mut self, hidden: bool) {
        self.0.hidden.store(hidden, Ordering::Release);
    }

    fn audio(&self) -> &Arc<PageAudio> {
        &self.0.audio
    }

    fn denied_requests(&self) -> u64 {
        self.0.policy.denied()
    }

    fn refused_requests(&self) -> Vec<RefusedRequest> {
        self.0.refused.list()
    }

    fn load_failure(&self) -> Option<String> {
        self.0
            .load_failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn send_data(&mut self, data: PageData) {
        if self.0.spec.page_api.is_none() || data.is_empty() {
            return;
        }
        self.0
            .data
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend(data.split());
    }
}

impl Drop for FakePage {
    fn drop(&mut self) {
        self.0.closed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use jstream_media::FrameSize;

    use super::*;
    use crate::PageLocation;

    /// A refused request is counted and described by its scheme and reason, never its
    /// path.
    #[test]
    fn a_refused_request_is_counted_and_described() {
        let browser = FakeBrowser::new();
        let page = browser
            .open(&PageSpec {
                location: PageLocation::File(PathBuf::from("/overlay/page/index.html")),
                size: FrameSize::new(64, 36).expect("size"),
                fps: 30,
                css: String::new(),
                script: String::new(),
                local_network: false,
                page_api: None,
            })
            .expect("opened");
        let state = &browser.pages()[0];
        assert!(!state.request("file:///overlay/outside.svg"));
        assert_eq!(page.denied_requests(), 1);
        let refused = page.refused_requests();
        assert_eq!(refused.len(), 1);
        assert_eq!(refused[0].kind, "image");
        assert_eq!(refused[0].scheme, "file");
        assert!(!format!("{refused:?}").contains("overlay"));
    }
}
