//! What N `browser` pages granted one busy JTunnel sender's live data cost the sources
//! thread per page frame (ADR-0171 decision 10). Run on the machine the numbers are for,
//! and state that machine with them:
//!
//! ```text
//! cargo bench -p jstream-sources --bench page_data
//! ```
//!
//! The sender holds 64 keys of about 700 bytes each and changes 16 of them every page
//! frame, as a DAW bridge streaming its mixer does. Each iteration is one page frame:
//! the 16 messages put into the store (outside the timing), then every page looked at
//! once, as the engine's `page_view` does, with the updates it sends taken from the
//! in-memory backend. A message's JSON text is made once and shared by every page, so the
//! cost per added page is the compare and the copy, not another encode.

use std::collections::BTreeMap;
use std::hint::black_box;
use std::sync::Arc;
use std::time::{Duration, Instant};

use criterion::{BenchmarkId, Criterion, criterion_main};
use jstream_browser::BrowserBackend;
use jstream_browser::fake::FakeBrowser;
use jstream_media::{MediaTime, Timebase};
use jstream_protocol::{BusId, Settings};
use jstream_sources::{BusLevels, Context, LiveData, PageView, Registry, Source};
use serde_json::{Value, json};

const KEYS: usize = 64;
const CHANGED: usize = 16;
const SENDER: &str = "Bitwig";

static NO_BUSES: BTreeMap<BusId, BusLevels> = BTreeMap::new();

/// One key's message as the sender sends it: eight tracks of mixer state.
fn message(key: usize, n: usize) -> Vec<u8> {
    let tracks: Vec<Value> = (0..8)
        .map(|t| {
            json!({
                "name": format!("Track {t}"),
                "volume": (n + t) as f64 / 7.0,
                "pan": -0.25,
                "mute": t % 2 == 0,
                "meter": [0.5, 0.25 + key as f64],
            })
        })
        .collect();
    json!({ "key": key, "n": n, "tracks": tracks })
        .to_string()
        .into_bytes()
}

/// A browser source's settings: its defaults, with the page API granted `SENDER`'s data.
fn settings() -> Settings {
    let registry = Registry::builtin();
    let kind = registry.descriptor("browser").expect("the browser kind");
    let mut settings: Settings = kind
        .params
        .iter()
        .map(|p| (p.id.clone(), p.default.clone()))
        .collect();
    settings.insert("url", json!("https://example.com/"));
    settings.insert("page_api", json!(true));
    settings.insert("page_api_data", json!(true));
    settings.insert("page_api_data_input", json!(SENDER));
    settings
}

struct Rig {
    live: LiveData,
    browser: Arc<FakeBrowser>,
    pages: Vec<Box<dyn Source>>,
    frame: usize,
}

impl Rig {
    fn new(pages: usize) -> Self {
        let live = LiveData::new();
        for key in 0..KEYS {
            live.put(SENDER, &format!("k{key}"), &message(key, 0), 0)
                .expect("taken");
        }
        let browser = FakeBrowser::new();
        let ctx = Context {
            browser: Some(Arc::clone(&browser) as Arc<dyn BrowserBackend>),
            data: Some(live.clone()),
            ..Context::default()
        };
        let settings = settings();
        let pages = (0..pages)
            .map(|_| {
                Registry::builtin()
                    .create("browser", &settings, &ctx)
                    .expect("a page")
            })
            .collect();
        let mut rig = Self {
            live,
            browser,
            pages,
            frame: 0,
        };
        // The first look sends every key: not what a busy frame costs.
        rig.look();
        rig
    }

    /// The sender's next frame of changes.
    fn send(&mut self) {
        self.frame += 1;
        for c in 0..CHANGED {
            let key = (self.frame * CHANGED + c) % KEYS;
            self.live
                .put(SENDER, &format!("k{key}"), &message(key, self.frame), 0)
                .expect("taken");
        }
    }

    /// Every page looked at once, at least a page frame after the last, so each sends
    /// what changed at once.
    fn look(&mut self) -> usize {
        let values = BTreeMap::new();
        let ms = i64::try_from(self.frame * 100).unwrap_or(i64::MAX);
        let view = PageView {
            now: MediaTime::new(ms, Timebase::MILLIS),
            program: true,
            preview: false,
            program_scene: None,
            preview_scene: None,
            values: &values,
            buses: &NO_BUSES,
        };
        for page in &mut self.pages {
            black_box(page.page_view(&view));
        }
        self.browser
            .pages()
            .iter()
            .flat_map(|page| page.take_data())
            .map(|data| data.data.len())
            .sum()
    }
}

fn page_frame(c: &mut Criterion) {
    let mut group = c.benchmark_group("page_data");
    for pages in [1usize, 4, 16] {
        group.bench_function(BenchmarkId::new("busy_sender_pages", pages), |b| {
            let mut rig = Rig::new(pages);
            b.iter_custom(|iters| {
                let mut spent = Duration::ZERO;
                for _ in 0..iters {
                    rig.send();
                    let start = Instant::now();
                    let sent = rig.look();
                    spent += start.elapsed();
                    assert_eq!(sent, pages * CHANGED, "each page sent each change");
                }
                spent
            });
        });
    }
    group.finish();
}

fn benches() {
    let mut c = Criterion::default().configure_from_args();
    page_frame(&mut c);
}

criterion_main!(benches);
