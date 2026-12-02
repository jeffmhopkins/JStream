//! The audio the `waveform` and `spectrum` sources draw (the audio → render
//! data path): [`AudioScope`], a lock-free ring of the latest samples of one mix,
//! [`AudioScopes`], the lookup that finds a source's scope (the program mix's, a bus's,
//! or another source's), and what both kinds share.
//!
//! The mixer thread pushes each block it mixes, each block of every bus a source draws,
//! and each block of every source a source draws. A source reads the latest window when
//! its [`Painter`] draws a frame, on the thread that paints (in the engine, the
//! `jstream-sources` thread, holding no engine lock), so the analysis (the FFT included)
//! never runs on the mixer thread, and the push neither locks nor allocates
//! ([R-RT-003](../../../../docs/RULES.md#R-RT-003)). `Source::frame` only hands out the
//! frame painted last.
//!
//! Both kinds name their audio by `audio` (`null` for the program mix, the master after
//! its filters as outputs hear it, or a bus reference, that bus after its fader) and
//! `audio_source` (a source reference that overrides `audio`: that source after its own
//! filters, fader, mute and follow, silent while it isn't playing into the mixer). They
//! are two settings because one holding either would change `audio`'s type, which would
//! be a kind version bump. The graph checks that what they name exists and refuses to
//! delete it.
//!
//! `create` paints the first frame; after that the painter draws one each 1/30 s tick
//! of `at`, into a pool of up to four frames reused once no one holds them, so a frame
//! handed out never changes and painting stops allocating once the pool has filled.
//! Four frames of the source's size must fit `max_decoded_bytes`. `smoothing` (0 to
//! 0.99) is how slowly a level falls: a rise shows at once, and each tick keeps that
//! share of the gap. When the ring hasn't moved for 250 ms the sources draw silence,
//! and once every level has fallen to it they keep their frame and look again every 250
//! ms instead of every tick.

mod meter;
mod spectrum;
mod waveform;

pub use meter::{AudioMeter, METER_BANDS, Metered, RawMeasure};

pub(crate) use spectrum::SpectrumKind;
pub(crate) use waveform::WaveformKind;

use crate::color::{parse_color, rgba_frame};
use crate::source::{at_millis, changed_non_live, millis, setting};
use crate::{Context, Limits, Painter, Source, SourceError};
use jstream_media::{FrameSize, MediaTime, Timebase, VideoFrame};
use jstream_protocol::{BusId, KindDescriptor, Reference, Settings, SourceId, not_a_reference};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering, fence};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Samples the ring holds: 341 ms at 48 kHz, so a reader that copies the latest window
/// (at most [`WINDOW`]) has many blocks' headroom before the mixer overwrites it.
const CAPACITY: usize = 1 << 14;
/// The window both kinds draw: 2048 samples, 43 ms at 48 kHz.
pub(crate) const WINDOW: usize = 2048;
/// How often a scope source draws a new frame.
const FPS: u64 = 30;
/// How long the ring may stand still before a source draws silence: when no output runs,
/// the program mix stops and the ring keeps its last samples. Also how often a source
/// that has settled on silence checks whether the ring moves again.
const STILL_MS: u64 = 250;

/// The latest audio of one mix, as mono (the mean of left and right), for the waveform
/// and spectrum sources. One thread pushes ([`push`](Self::push)); any number read
/// ([`latest`](Self::latest)), up to [`MAX_WINDOW`](Self::MAX_WINDOW) samples at a time.
/// Neither locks nor allocates.
pub struct AudioScope {
    /// Samples as `f32` bits; sample `n` (counted from the first push) is at
    /// `n % CAPACITY`.
    ring: Box<[AtomicU32]>,
    /// Samples pushed and complete.
    written: AtomicU64,
    /// Samples a push has claimed: set before the push overwrites slots, so a reader can
    /// tell whether the slots it copied changed under it.
    claimed: AtomicU64,
    /// The sample rate of the last push, in hertz; 0 before the first.
    rate: AtomicU32,
}

impl AudioScope {
    /// The longest window [`latest`](Self::latest) copies: 2048 samples, 43 ms at
    /// 48 kHz.
    pub const MAX_WINDOW: usize = WINDOW;

    /// An empty scope: it reads as silence until the first push.
    pub fn new() -> Self {
        Self {
            ring: (0..CAPACITY).map(|_| AtomicU32::new(0)).collect(),
            written: AtomicU64::new(0),
            claimed: AtomicU64::new(0),
            rate: AtomicU32::new(0),
        }
    }

    /// Appends a block of interleaved stereo samples at `rate` hertz. Call it from one
    /// thread at a time: two concurrent pushes garble each other's samples (never
    /// memory). A trailing half frame is ignored.
    pub fn push(&self, rate: u32, interleaved: &[f32]) {
        let frames = interleaved.chunks_exact(2);
        let start = self.written.load(Ordering::Relaxed);
        let end = start + frames.len() as u64;
        // A seqlock's write side: claim, then write, then publish.
        self.claimed.store(end, Ordering::Relaxed);
        fence(Ordering::Release);
        for (n, frame) in (start..end).zip(frames) {
            let mono = (frame[0] + frame[1]) * 0.5;
            self.ring[slot(n)].store(mono.to_bits(), Ordering::Relaxed);
        }
        self.rate.store(rate, Ordering::Relaxed);
        self.written.store(end, Ordering::Release);
    }

    /// Copies the latest `out.len()` samples into `out`, oldest first, and returns how
    /// many samples have been pushed in all (to tell a moving ring from a still one) and
    /// the sample rate (0 before the first push). Samples from before the first push
    /// read as 0. When a push overwrote part of the window while it was copied, the copy
    /// is retried; if pushes keep overtaking it, the window reads as silence.
    ///
    /// # Panics
    /// When `out` is longer than [`MAX_WINDOW`](Self::MAX_WINDOW): a longer window
    /// would leave too little headroom.
    pub fn latest(&self, out: &mut [f32]) -> (u64, u32) {
        assert!(
            out.len() <= WINDOW,
            "an audio scope window is at most {WINDOW}"
        );
        for _ in 0..4 {
            let end = self.written.load(Ordering::Acquire);
            let rate = self.rate.load(Ordering::Relaxed);
            let start = end.saturating_sub(out.len() as u64);
            let missing = out.len() - (end - start) as usize;
            let (silent, copied) = out.split_at_mut(missing);
            silent.fill(0.0);
            for (n, sample) in (start..end).zip(copied) {
                *sample = f32::from_bits(self.ring[slot(n)].load(Ordering::Relaxed));
            }
            // A seqlock's read side: the copy holds unless a later push claimed one of
            // the slots it read.
            fence(Ordering::Acquire);
            if self.claimed.load(Ordering::Relaxed) <= start + CAPACITY as u64 {
                return (end, rate);
            }
        }
        out.fill(0.0);
        (self.written.load(Ordering::Acquire), 0)
    }
}

impl Default for AudioScope {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for AudioScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AudioScope")
            .field("written", &self.written.load(Ordering::Relaxed))
            .field("rate", &self.rate.load(Ordering::Relaxed))
            .finish_non_exhaustive()
    }
}

/// Where the `waveform` and `spectrum` sources find the audio they draw (their `audio`
/// setting, and their `audio_source` setting): the program mix's scope,
/// which always exists, one scope per bus that a source draws and one per source that a
/// source draws. The engine keeps one, feeds the program scope,
/// [`buses`](Self::buses)' and [`sources`](Self::sources)' from the mixer thread, and
/// calls [`retain`](Self::retain) and [`retain_sources`](Self::retain_sources) with what
/// the collection's sources draw, before it builds the sources an edit changed, so a
/// source drawing a new bus or source finds its scope already made.
///
/// Its locks are taken only to find, make or drop a scope, on the threads that create
/// sources or apply edits, never by the mixer thread: that thread gets each scope's
/// handle through the engine's lock-free hand-off and only pushes into it.
#[derive(Debug, Default)]
pub struct AudioScopes {
    program: Arc<AudioScope>,
    buses: Keyed<BusId>,
    sources: Keyed<SourceId>,
}

impl AudioScopes {
    /// A lookup with an empty program scope and no bus or source scopes.
    pub fn new() -> Self {
        Self::default()
    }

    /// A lookup whose program scope is `program`.
    pub fn with_program(program: Arc<AudioScope>) -> Self {
        Self {
            program,
            ..Self::default()
        }
    }

    /// The program mix's scope: the master after its chain, as the outputs hear it.
    pub fn program(&self) -> &Arc<AudioScope> {
        &self.program
    }

    /// Bus `bus`'s scope. Before the first [`retain`](Self::retain) it is made when first
    /// asked for. After one, only the buses the last `retain` kept have scopes: for any
    /// other this returns a scope of its own, which nothing feeds and
    /// [`buses`](Self::buses) doesn't list. A source built from settings that an edit
    /// has since changed can then not bring back a scope the edit's `retain` dropped,
    /// and it is built again from the new settings anyway.
    pub fn bus(&self, bus: &BusId) -> Arc<AudioScope> {
        self.buses.get(bus)
    }

    /// Source `source`'s scope, kept and made as [`bus`](Self::bus) says, by
    /// [`retain_sources`](Self::retain_sources).
    pub fn source(&self, source: &SourceId) -> Arc<AudioScope> {
        self.sources.get(source)
    }

    /// The scope a source drawing `bus` reads: the program mix's for `None`.
    pub fn scope(&self, bus: Option<&BusId>) -> Arc<AudioScope> {
        match bus {
            None => Arc::clone(&self.program),
            Some(bus) => self.bus(bus),
        }
    }

    /// Keeps a scope for each bus in `drawn`, making the missing ones, and drops the
    /// others: a source still holding a dropped one draws silence once it stands still.
    pub fn retain(&self, drawn: &BTreeSet<BusId>) {
        self.buses.retain(drawn);
    }

    /// Keeps a scope for each source in `drawn`, making the missing ones, and drops the
    /// others, as [`retain`](Self::retain) does for buses.
    pub fn retain_sources(&self, drawn: &BTreeSet<SourceId>) {
        self.sources.retain(drawn);
    }

    /// Every bus scope, ordered by bus ID.
    pub fn buses(&self) -> Vec<(BusId, Arc<AudioScope>)> {
        self.buses.list()
    }

    /// Every source scope, ordered by source ID.
    pub fn sources(&self) -> Vec<(SourceId, Arc<AudioScope>)> {
        self.sources.list()
    }

    /// The scope a source drawing `drawn` reads.
    fn drawn(&self, drawn: &Drawn) -> Arc<AudioScope> {
        match drawn {
            Drawn::Program => Arc::clone(&self.program),
            Drawn::Bus(bus) => self.bus(bus),
            Drawn::Source(source) => self.source(source),
        }
    }
}

/// One scope per key (a bus or a source), behind a lock that only the control plane
/// takes.
#[derive(Debug)]
struct Keyed<K>(Mutex<KeyedScopes<K>>);

#[derive(Debug)]
struct KeyedScopes<K> {
    scopes: BTreeMap<K, Arc<AudioScope>>,
    /// The keys the last `retain` kept, `None` before the first. Once set, only these
    /// have scopes: `get` makes none for another key, so a source built from settings
    /// an edit has since changed can't bring back a scope that `retain` dropped.
    drawn: Option<BTreeSet<K>>,
}

impl<K> Default for Keyed<K> {
    fn default() -> Self {
        Self(Mutex::new(KeyedScopes {
            scopes: BTreeMap::new(),
            drawn: None,
        }))
    }
}

impl<K: Ord + Clone> Keyed<K> {
    fn get(&self, key: &K) -> Arc<AudioScope> {
        let mut keyed = lock(&self.0);
        if keyed
            .drawn
            .as_ref()
            .is_some_and(|drawn| !drawn.contains(key))
        {
            // Not drawn any more: a scope of its own, which nothing feeds.
            return Arc::new(AudioScope::new());
        }
        Arc::clone(keyed.scopes.entry(key.clone()).or_default())
    }

    fn retain(&self, drawn: &BTreeSet<K>) {
        let mut keyed = lock(&self.0);
        keyed.scopes.retain(|key, _| drawn.contains(key));
        for key in drawn {
            keyed.scopes.entry(key.clone()).or_default();
        }
        keyed.drawn = Some(drawn.clone());
    }

    fn list(&self) -> Vec<(K, Arc<AudioScope>)> {
        lock(&self.0)
            .scopes
            .iter()
            .map(|(key, scope)| (key.clone(), Arc::clone(scope)))
            .collect()
    }
}

/// What a scope source draws.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Drawn {
    /// The program mix (`audio` and `audio_source` both `null`).
    Program,
    /// A bus (`audio`), after its fader.
    Bus(BusId),
    /// A source (`audio_source`), after its fader, mute and activity gain.
    Source(SourceId),
}

/// What a scope source's settings draw: the source `audio_source` names, else the bus
/// `audio` names, else the program mix.
fn drawn(settings: &Settings) -> Result<Drawn, SourceError> {
    if let Some(source) = audio_source(settings)? {
        return Ok(Drawn::Source(source));
    }
    let value = setting(settings, "audio")?;
    if value.is_null() {
        return Ok(Drawn::Program);
    }
    match Reference::from_value(value) {
        Some(Reference::Bus { bus_id }) => Ok(Drawn::Bus(bus_id)),
        _ => Err(bad("audio", &not_a_reference("bus"))),
    }
}

/// The source a scope source's `audio_source` setting names; `None` for `null`.
fn audio_source(settings: &Settings) -> Result<Option<SourceId>, SourceError> {
    let value = setting(settings, "audio_source")?;
    if value.is_null() {
        return Ok(None);
    }
    match Reference::from_value(value) {
        Some(Reference::Source { source_id }) => Ok(Some(source_id)),
        _ => Err(bad("audio_source", &not_a_reference("source"))),
    }
}

/// The source that a source of kind `kind` with `settings` draws through its
/// `audio_source` setting: the source whose audio the engine taps into
/// [`AudioScopes::source`]. `None` for any other kind, or when the setting is `null` or
/// not a source reference.
pub fn drawn_source(kind: &str, settings: &Settings) -> Option<SourceId> {
    if !matches!(kind, "waveform" | "spectrum") {
        return None;
    }
    audio_source(settings).ok().flatten()
}

/// The scope a source with `audio` and `audio_source` settings (a scope source's, or a
/// shader source's that hears audio) hears in `scopes`: the source's, else
/// the bus's, else the program mix's. `None` when a setting is missing or not a
/// reference of its type.
pub fn heard_scope(scopes: &AudioScopes, settings: &Settings) -> Option<Arc<AudioScope>> {
    drawn(settings).ok().map(|drawn| scopes.drawn(&drawn))
}

/// The source that `settings`' `audio_source` names, whatever the kind: what
/// [`drawn_source`] reads for a scope kind, for a kind outside this crate that has the
/// setting (a shader source).
pub fn heard_source(settings: &Settings) -> Option<SourceId> {
    audio_source(settings).ok().flatten()
}

/// The ring slot of sample `n`.
fn slot(n: u64) -> usize {
    // CAPACITY is a power of two well inside `usize`.
    (n % CAPACITY as u64) as usize
}

/// Where a scope source reads its audio: the latest window, or silence when there is no
/// scope or its ring has stood still for [`STILL_MS`].
#[derive(Debug)]
struct Feed {
    scope: Option<Arc<AudioScope>>,
    /// The ring's count when it last moved, and when that was (ms since the source
    /// started).
    seen: u64,
    moved_at: u64,
}

impl Feed {
    fn new(scope: Option<Arc<AudioScope>>) -> Self {
        Self {
            scope,
            seen: 0,
            moved_at: 0,
        }
    }

    /// Fills `out` with the latest window at `ms`; returns the sample rate, or `None`
    /// (with `out` silent) when there is nothing to draw.
    fn read(&mut self, ms: u64, out: &mut [f32]) -> Option<u32> {
        let Some(scope) = &self.scope else {
            out.fill(0.0);
            return None;
        };
        let (written, rate) = scope.latest(out);
        if written != self.seen {
            self.seen = written;
            self.moved_at = ms;
        }
        if rate == 0 || ms.saturating_sub(self.moved_at) >= STILL_MS {
            out.fill(0.0);
            return None;
        }
        Some(rate)
    }
}

/// The frame tick `at` falls in, at [`FPS`].
fn tick(at: MediaTime) -> u64 {
    millis(at) * FPS / 1000
}

/// When frame tick `tick` starts.
fn tick_start(tick: u64) -> MediaTime {
    at_millis((tick * 1000).div_ceil(FPS))
}

/// The next frame tick's start after `at`: when a scope source next draws.
fn next_tick(at: MediaTime) -> MediaTime {
    tick_start(tick(at) + 1)
}

/// What a scope kind measures and draws; [`ScopeSource`] does the rest.
trait Scope: Send + 'static {
    /// The live settings.
    type Style: Copy + Send + 'static;

    /// Reads the live settings.
    fn style(settings: &Settings) -> Result<Self::Style, SourceError>;

    /// Applies new live settings.
    fn restyle(&mut self, style: Self::Style);

    /// The foreground and background colours.
    fn colors(&self) -> ([u8; 4], [u8; 4]);

    /// Measures `window` (`rate` hertz; `None`: silence) and eases the levels drawn last
    /// toward it over `ticks` frame ticks.
    fn measure(&mut self, window: &[f32], rate: Option<u32>, ticks: u64);

    /// Each pixel column's lit rows, `top..bottom`, in a frame `height` rows high.
    fn spans(&self, height: u32, spans: &mut [(u32, u32)]);

    /// Whether every level has fallen to silence, so a silent window changes nothing.
    fn settled(&self) -> bool;
}

/// A running scope source. Its [`Painter`] draws each frame; `frame` only hands out the
/// one painted last, so a caller holding a lock while it asks never waits on drawing.
struct ScopeSource<S: Scope> {
    descriptor: KindDescriptor,
    settings: Settings,
    painter: Arc<ScopePainter<S>>,
}

/// Builds a scope source of `scope` and paints its first frame.
fn create<S: Scope>(
    descriptor: &KindDescriptor,
    settings: &Settings,
    ctx: &Context,
    scope: S,
) -> Result<Box<dyn Source>, SourceError> {
    let size = frame_size(settings, &ctx.limits)?;
    let drawn = drawn(settings)?;
    let feed = ctx.audio.as_ref().map(|scopes| scopes.drawn(&drawn));
    let mut drawing = Drawing {
        scope,
        feed: Feed::new(feed),
        frames: Frames::new(size)?,
        window: vec![0.0; WINDOW],
        spans: vec![(0, 0); size.width() as usize],
        drawn: None,
    };
    let settled = drawing.paint(MediaTime::zero(Timebase::MILLIS));
    let ready = Ready {
        frame: drawing.frames.current(),
        settled,
        restyle: None,
    };
    Ok(Box::new(ScopeSource {
        descriptor: descriptor.clone(),
        settings: settings.clone(),
        painter: Arc::new(ScopePainter {
            fed: ctx.audio.is_some(),
            drawing: Mutex::new(drawing),
            ready: Mutex::new(ready),
        }),
    }))
}

impl<S: Scope> Source for ScopeSource<S> {
    fn frame(&mut self, _: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        Ok(self.painter.frame())
    }

    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        self.painter.next_change(at)
    }

    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        if let Some(param) = changed_non_live(&self.descriptor, &self.settings, settings) {
            return Err(SourceError::NotLive {
                param: param.to_owned(),
            });
        }
        let style = S::style(settings)?;
        let mut ready = lock(&self.painter.ready);
        // The painter applies it with its next paint: at the next tick, or within
        // `STILL_MS` while it is settled, as a host paints it only when it is due.
        ready.restyle = Some(style);
        ready.settled = false;
        drop(ready);
        self.settings = settings.clone();
        Ok(())
    }

    fn painter(&self) -> Option<Arc<dyn Painter>> {
        let painter: Arc<dyn Painter> = self.painter.clone();
        Some(painter)
    }
}

/// A scope source's drawing, shared between the source and whoever paints it.
struct ScopePainter<S: Scope> {
    /// Whether there is a scope to read: without one, the first frame never changes.
    fed: bool,
    /// Held while a frame is drawn. Only [`Painter::paint`] takes it.
    drawing: Mutex<Drawing<S>>,
    /// The frame painted last, and new settings for the next paint. Held only to copy
    /// or swap them, so [`Source`]'s calls never wait on drawing.
    ready: Mutex<Ready<S::Style>>,
}

struct Ready<T> {
    frame: Arc<VideoFrame>,
    /// Whether the last paint found silence and nothing left to fall.
    settled: bool,
    restyle: Option<T>,
}

impl<S: Scope> Painter for ScopePainter<S> {
    fn paint(&self, at: MediaTime) {
        let restyle = lock(&self.ready).restyle.take();
        let mut drawing = lock(&self.drawing);
        if let Some(style) = restyle {
            drawing.scope.restyle(style);
            drawing.drawn = None;
        }
        let settled = drawing.paint(at);
        let frame = drawing.frames.current();
        drop(drawing);
        let mut ready = lock(&self.ready);
        ready.frame = frame;
        // A restyle that arrived meanwhile still needs its frame.
        ready.settled = settled && ready.restyle.is_none();
    }

    fn frame(&self) -> Arc<VideoFrame> {
        Arc::clone(&lock(&self.ready).frame)
    }

    fn next_change(&self, at: MediaTime) -> Option<MediaTime> {
        if !self.fed {
            return None;
        }
        if lock(&self.ready).settled {
            // Silent: only check, now and then, whether the ring moves again.
            return Some(at_millis(millis(at) + STILL_MS));
        }
        Some(next_tick(at))
    }
}

/// Locks `mutex`; a panic while it was held leaves nothing half-done that matters for
/// drawing, so a poisoned lock is used as it is.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Everything a scope source draws with, all made on create, so painting allocates only
/// when every pooled frame is still held.
struct Drawing<S> {
    scope: S,
    feed: Feed,
    frames: Frames,
    window: Vec<f32>,
    spans: Vec<(u32, u32)>,
    /// The frame tick drawn last.
    drawn: Option<u64>,
}

impl<S: Scope> Drawing<S> {
    /// Draws the frame for `at`, unless this tick's is drawn already or the audio is
    /// silent and the levels have settled. Returns whether they have.
    fn paint(&mut self, at: MediaTime) -> bool {
        let now = tick(at);
        if self.drawn == Some(now) {
            return false;
        }
        let rate = self.feed.read(millis(at), &mut self.window);
        if rate.is_none() && self.scope.settled() && self.drawn.is_some() {
            return true;
        }
        let ticks = self
            .drawn
            .map_or(1, |drawn| now.saturating_sub(drawn).max(1));
        self.drawn = Some(now);
        self.scope.measure(&self.window, rate, ticks);
        let height = self.frames.size.height();
        self.scope.spans(height, &mut self.spans);
        let (color, background) = self.scope.colors();
        self.frames
            .draw(tick_start(now), &self.spans, color, background);
        false
    }
}

/// The frames a scope source draws into. A frame handed out stays valid, so a new one is
/// drawn into a frame no one else holds any more, and only when all are held is another
/// made.
#[derive(Debug)]
struct Frames {
    size: FrameSize,
    pool: Vec<Arc<VideoFrame>>,
    /// The frame handed out last.
    last: usize,
}

/// Frames kept for reuse. The program mix holds the frame it shows and the render
/// snapshot one more, so three are free most of the time.
const POOL: usize = 4;

impl Frames {
    fn new(size: FrameSize) -> Result<Self, SourceError> {
        Ok(Self {
            size,
            pool: vec![Arc::new(blank(size)?)],
            last: 0,
        })
    }

    /// The frame drawn last.
    fn current(&self) -> Arc<VideoFrame> {
        Arc::clone(&self.pool[self.last])
    }

    /// Draws a frame with each column's `spans` rows in `color` and the rest in
    /// `background`, row by row, into a frame no one holds.
    fn draw(&mut self, pts: MediaTime, spans: &[(u32, u32)], color: [u8; 4], bg: [u8; 4]) {
        let free = (0..self.pool.len())
            .filter(|&i| i != self.last)
            .find(|&i| Arc::get_mut(&mut self.pool[i]).is_some());
        let index = match free {
            Some(i) => i,
            None => {
                let Ok(frame) = blank(self.size) else {
                    // Out of memory for another frame: keep showing the last one.
                    return;
                };
                if self.pool.len() < POOL {
                    self.pool.push(Arc::new(frame));
                    self.pool.len() - 1
                } else {
                    // Every frame is held: replace the oldest. Those holding it keep it.
                    let oldest = (self.last + 1) % self.pool.len();
                    self.pool[oldest] = Arc::new(frame);
                    oldest
                }
            }
        };
        // Just found free, or just made.
        if let Some(frame) = Arc::get_mut(&mut self.pool[index]) {
            frame.set_pts(pts);
            for y in 0..self.size.height() {
                let Some(row) = frame.row_mut(0, y) else {
                    break;
                };
                for (pixel, &(top, bottom)) in row.chunks_exact_mut(4).zip(spans) {
                    let lit = (top..bottom).contains(&y);
                    pixel.copy_from_slice(if lit { &color } else { &bg });
                }
            }
            self.last = index;
        }
    }
}

/// A transparent frame of `size`.
fn blank(size: FrameSize) -> Result<VideoFrame, SourceError> {
    let len =
        usize::try_from(u64::from(size.width()) * u64::from(size.height()) * 4).map_err(|_| {
            jstream_media::MediaError::Overflow {
                what: "a scope frame",
            }
        })?;
    Ok(rgba_frame(
        size,
        vec![0; len],
        MediaTime::zero(Timebase::MILLIS),
    )?)
}
/// The `width` and `height` settings, within `limits`.
fn frame_size(settings: &Settings, limits: &Limits) -> Result<FrameSize, SourceError> {
    let side = |id: &str| {
        setting(settings, id)?
            .as_u64()
            .and_then(|v| u32::try_from(v).ok())
            .filter(|&v| (1..=limits.max_side).contains(&v))
            .ok_or_else(|| {
                bad(
                    id,
                    &format!("must be a whole number from 1 to {}", limits.max_side),
                )
            })
    };
    let (width, height) = (side("width")?, side("height")?);
    // The pool may hold POOL frames.
    let bytes = u64::from(width) * u64::from(height) * 4 * POOL as u64;
    if bytes > limits.max_decoded_bytes {
        return Err(bad(
            if width >= height { "width" } else { "height" },
            &format!(
                "{POOL} frames of {width}x{height} are over {} bytes",
                limits.max_decoded_bytes
            ),
        ));
    }
    Ok(FrameSize::new(width, height)?)
}

fn bad(param: &str, reason: &str) -> SourceError {
    SourceError::Setting {
        param: param.to_owned(),
        reason: reason.to_owned(),
    }
}

/// A colour setting as straight sRGB RGBA bytes.
fn color(settings: &Settings, id: &str) -> Result<[u8; 4], SourceError> {
    setting(settings, id)?
        .as_str()
        .and_then(parse_color)
        .ok_or_else(|| bad(id, "must be a color as `#rrggbb` or `#rrggbbaa`"))
}

/// The `smoothing` setting: how much of the last frame each new one keeps, 0 to 0.99.
fn smoothing(settings: &Settings) -> Result<f32, SourceError> {
    setting(settings, "smoothing")?
        .as_f64()
        .filter(|s| (0.0..=MAX_SMOOTHING).contains(s))
        .map(|s| s as f32)
        .ok_or_else(|| {
            bad(
                "smoothing",
                &format!("must be a number from 0 to {MAX_SMOOTHING}"),
            )
        })
}

/// The most smoothing: at 1 the picture would never change.
const MAX_SMOOTHING: f64 = 0.99;

/// A string setting.
fn string<'s>(settings: &'s Settings, id: &str) -> Result<&'s str, SourceError> {
    setting(settings, id)?
        .as_str()
        .ok_or_else(|| bad(id, "must be a string"))
}

/// Eases `old` toward `new` over `ticks` frame ticks (at least one): a rise shows at
/// once, and a fall keeps `smoothing` of the gap each tick.
fn ease(old: f32, new: f32, smoothing: f32, ticks: u64) -> f32 {
    if new >= old {
        return new;
    }
    let keep = smoothing.powi(i32::try_from(ticks).unwrap_or(i32::MAX));
    let eased = new + (old - new) * keep;
    // Within a thousandth (under a pixel below 1000 rows), it has arrived, so silence
    // settles instead of falling forever.
    if eased - new < 1e-3 { new } else { eased }
}

#[cfg(test)]
mod tests;
