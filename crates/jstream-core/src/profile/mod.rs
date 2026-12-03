//! `profile.get` (protocol 0.73): where the engine's time goes, per drawing
//! thread, per unit of drawing work and its owner, per source and per thread.
//!
//! The drawing threads time their frames with a [`DrawMeter`] and publish running totals
//! once a second into a [`DrawerSlot`] ([`meter`]). The `jstream-sources` thread and the
//! planner add theirs into [`SourceMeters`] and the plan totals, under locks of their
//! own that no real-time thread takes. The [`Profiler`] reads all of them, and the
//! process's threads, into a [`Sample`] on each `stats.tick` and each `profile.get`, keeps
//! the samples for [`MAX_PROFILE_SECONDS`], and answers a window as the difference
//! between the newest sample and the one from that long ago.
//!
//! # Overview
//!
//! **Profile** (`profile/`): `profile.get`, answered outside the collection lock, which it
//! takes only at the end to copy the warm scenes' estimates (`warm`). The render thread and
//! the preview hub's thread each time their frames with a `DrawMeter` that
//! `snapshot::compose_metered` fills: each source's upload, each capture, each video chain
//! (an item's with its box), each nested scene's pass and the composite, and the phases
//! they make up, with the readback's wait (`Compositor::readback_wait`) in the finish
//! phase. The GPU times of one timed frame's units, added up, are also the frame's GPU time
//! (`DrawMeter::take_gpu_frame`), which the program's draw hands to `resolution::Governor`
//! (see Runtime); the size it chooses comes back to the meter (`DrawMeter::model_percent`)
//! and is the drawer's `model_resolution` and, counted over the frames below 100, its
//! `model_frames_reduced`. A meter keeps its units in maps from frame to frame, so a steady
//! frame allocates nothing, and publishes running totals once a second through `arc-swap`
//! (`DrawerSlot`); the render thread's collector frees the totals it replaces. The render
//! thread also times one frame in four (`GPU_EVERY`) on the GPU, where the device has
//! timestamp queries: `DrawMeter::begin_gpu` opens it on the compositor
//! (`Compositor::begin_gpu_frame`), `compose_metered` names each unit as its work starts
//! (`Compositor::gpu_unit`, by an id the meter gives the unit on its first timed frame),
//! and the times that come back a frame or two later go into the unit's `gpu_frames` and
//! `gpu_nanos`, so each unit's `gpu_ms` is its average over the timed frames it ran in and
//! `gpu_timing` is on once any unit carries one. Inside a unit, the draw names the part of
//! it that runs (`profile::gpu_part`, `Compositor::gpu_part`): a model's draw
//! (`draw_model`, or the shared scene pass), with a private layer's view depth read from
//! the depth its pass tested, a scene's shadow maps (around `draw_shadows`), its view depth
//! and its surface buffer (the scene pass), and each filter of a chain by its place
//! (`Chains::run_one`, the first `GPU_PART_FILTERS`; a model source's filters, counted with
//! its item's effects, are no part). A part's spans come back under the unit's id with the
//! part in its top bits; the meter adds them to the unit, counting a timed frame once
//! however many parts it had, and to the part's own totals (`UnitTotals::gpu_parts`), which
//! `profile.get` reports as the unit's `gpu_parts`. The composite's `gpu_ms` includes the
//! frame's way out, which the draw names it around: the conversion to NV12 into the
//! encoders' target and the copy of a readback, each a submit of its own after the
//! composite's. Its `ms` doesn't: on the CPU those stay in the finish phase. The preview
//! hub's thread times none. Each drawer also counts the GPU submits its thread made
//! (`DrawMeter::submitted`, from `jstream_render::submits_on_this_thread` at the end of a
//! frame), which `profile.get` reports per frame as `submits`. A drawer's meter also
//! carries the cameras its frame drew each scene's colour pass through, after camera
//! motion, follow, live aim, a group anchor and autofocus moved them
//! (`DrawMeter::drew_camera`, `drawn_camera.rs`), and publishes them into its `DrawerSlot`
//! as one `DrawnCameras` when they change (at most every 50 ms, and every 250 ms while they
//! don't); the collector frees the set it replaces (`profile::Retired`).
//! `scene.drawn_camera` reads both drawers' slots outside the collection lock, which it
//! takes only to check that the scene exists, and answers the most recent camera published
//! within the last second. The `jstream-sources` thread counts each source's paints and
//! builds, and the planner each source's look and each plan, and each new GPU frame a
//! browser page painted that a plan took as a paint of it, in the live sources'
//! `SourceMeters`. The `Profiler` reads all of them, the threads from the host's
//! `ThreadCpu` (`Engine::set_thread_cpu`) and the process CPU into a sample on each
//! `stats.tick` and each `profile.get`, keeps a minute of samples, and answers a window as
//! the difference between the newest and the one from that long ago. Past the drawers
//! (`profile/streams.rs`): each running output, and each H.264 preview session, registers a
//! `StreamMeter` while it runs, whose reader loads its video session's counters
//! (`jstream-encode`'s `received`, `encoded`, `late`, `encode_nanos`) through a
//! `StatsHandle` that keeps no session alive, then what it sent and lost after it (the
//! output's `SentCounters` and drops, the preview stream's queued and refused pictures); a
//! session reopened, or an output's next run, is a new meter that counts from zero. The
//! mixer thread sleeps until its next block is due (`Mixer::next_due`, in its sample rate,
//! rescaled to the clock's time base; at most 4 ms at a time, so a stop or a clock that
//! jumps is seen soon), not in 1 ms polls. It counts each block and how long its mix took
//! (the poll that makes it and everything done with it after) into a `MixerMeter` of
//! relaxed atomics, and the program stage registers it with its master bus's skips; the
//! audio inputs' underruns and drops are the drop ledger's `AudioInputDrops`, summed with
//! the ones removed. The clients' views (`profile/views.rs`): `preview.report` is answered
//! outside the collection lock, which it takes only to read the session's client name, and
//! keeps each (session, view)'s latest counts in `ViewMeters`, behind a lock of its own, at
//! most 16 open views a session; counts that fall below the last start the view's next run,
//! which a window counts from zero. A session's end marks its views ended, and they are
//! forgotten once no window reaches their last report. Each sample copies them, and a
//! window lists the views reported since its base, with their growth. The JTunnel
//! receiver's `network` isn't sampled: the engine adds it to the window's result as the
//! receiver reads it then, counts since it started (see *JTunnel receiver* in Contents).
//! The quality probe (`quality.rs`): every output's `Encoders` holds a `ProbeTap`, which
//! its render-thread tap shares. `quality.probe` checks the call and finds the running
//! output's session under the locks, subscribes to the session's packets (from the keyframe
//! the subscription asks for, with no second request) and arms the tap, then answers
//! `Pending` from a `jstream-quality-probe` thread. While the tap is armed the render
//! thread copies each frame it pushes to that session, with its `pts`, against credit the
//! probe grants (four between two of its reads), under a lock it only tries, so it never
//! waits or frees a copy; a session on the GPU path is read back for it only then. The
//! probe thread decodes the packets with the platform's decoder (NV12, software preferred),
//! meets each picture with its reference by `pts` in microseconds, whichever arrives first
//! (16 of each wait at most: the oldest references, since Media Foundation's H.264 decoder
//! holds about 38 pictures back, and the newest pictures; a reference older than a picture
//! already decoded goes), and measures PSNR and SSIM as NV12; it disarms the tap before it
//! drops the channel. It answers within ten seconds, or fails with what it got (packets,
//! decoded pictures, references, and the times still unmatched).

pub(crate) mod meter;
pub(crate) mod streams;
pub(crate) mod views;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jstream_platform::{ThreadCpu, ThreadTime};
use jstream_protocol::{
    DEFAULT_PROFILE_SECONDS, DEFAULT_PROFILE_TOP, Drawer, DrawerProfile, Finite32, GpuPartProfile,
    MAX_PROFILE_SECONDS, MAX_PROFILE_TOP, PhaseProfile, PlanProfile, ProfileInfo, ProfileUnit,
    SourceId, SourceProfile, ThreadProfile, UnitProfile,
};

use crate::chain::ChainOwner;
use crate::lock;

use meter::{BUCKETS, PHASES, UnitTotals, bucket_top, nanos};
pub(crate) use meter::{DrawMeter, DrawerSlot, DrawerTotals, Phase, Retired, UnitKey};
pub(crate) use meter::{GpuPart, gpu_part};
pub(crate) use streams::{
    InputTotals, MixerGuard, MixerMeter, MixerSource, StreamGuard, StreamMeter, StreamRegistry,
    StreamTotals,
};
use streams::{
    MixerReading, MixerSlot, StreamMeters, StreamReading, mixer_profile, stream_profiles,
};
use views::{ViewKey, ViewMeters, ViewReading, view_profiles};

/// Samples closer together than this replace each other, so a client that asks often
/// doesn't fill the history.
const SAMPLE_SPACING: Duration = Duration::from_millis(500);

/// What one source cost outside the drawing threads, as running totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct SourceTotals {
    paints: u64,
    paint_nanos: u64,
    looks: u64,
    look_nanos: u64,
    /// The last build: when it ended, and how long it took.
    build: Option<(Instant, u64)>,
}

/// What the `jstream-sources` thread and the planner add per source. Its lock is its
/// own: the planner takes it under the collection lock, the thread without it, and
/// nothing takes the collection lock while holding it.
#[derive(Default)]
pub(crate) struct SourceMeters {
    sources: Mutex<BTreeMap<SourceId, SourceTotals>>,
    plan: Mutex<PlanTotals>,
}

impl SourceMeters {
    /// Counts a plan of the program mix (and the previews' plans after it) that held
    /// the collection lock for `took`.
    pub(crate) fn planned(&self, took: Duration) {
        let took = nanos(took);
        let mut plan = lock(&self.plan);
        plan.plans = plan.plans.saturating_add(1);
        plan.nanos = plan.nanos.saturating_add(took);
        plan.max = plan.max.max(took);
    }

    /// The plan totals, starting a new longest plan.
    fn read_plan(&self) -> PlanTotals {
        let mut plan = lock(&self.plan);
        let read = *plan;
        plan.max = 0;
        read
    }

    /// Counts a paint of `source` that took `took`.
    pub(crate) fn painted(&self, source: &SourceId, took: Duration) {
        self.with(source, |totals| {
            totals.paints = totals.paints.saturating_add(1);
            totals.paint_nanos = totals.paint_nanos.saturating_add(nanos(took));
        });
    }

    /// Counts a plan asking `source` for its frame, which took `took`.
    pub(crate) fn looked(&self, source: &SourceId, took: Duration) {
        self.with(source, |totals| {
            totals.looks = totals.looks.saturating_add(1);
            totals.look_nanos = totals.look_nanos.saturating_add(nanos(took));
        });
    }

    /// Records that building `source` took `took`, ending now.
    pub(crate) fn built(&self, source: &SourceId, took: Duration) {
        self.with(source, |totals| {
            totals.build = Some((Instant::now(), nanos(took)));
        });
    }

    /// Forgets every source `keep` says no to: the deleted ones.
    pub(crate) fn retain(&self, keep: impl Fn(&SourceId) -> bool) {
        lock(&self.sources).retain(|id, _| keep(id));
    }

    fn with(&self, source: &SourceId, add: impl FnOnce(&mut SourceTotals)) {
        let mut sources = lock(&self.sources);
        match sources.get_mut(source) {
            Some(totals) => add(totals),
            None => add(sources.entry(source.clone()).or_default()),
        }
    }

    fn read(&self) -> BTreeMap<SourceId, SourceTotals> {
        lock(&self.sources).clone()
    }

    /// How many plans were counted, for tests.
    #[cfg(test)]
    pub(crate) fn plans(&self) -> u64 {
        lock(&self.plan).plans
    }

    /// How many paints of `source` were counted, for tests.
    #[cfg(test)]
    pub(crate) fn paints(&self, source: &SourceId) -> u64 {
        lock(&self.sources)
            .get(source)
            .map_or(0, |totals| totals.paints)
    }
}

/// What planning the program mix cost, as running totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct PlanTotals {
    plans: u64,
    nanos: u64,
    /// The longest plan since the last sample.
    max: u64,
}

/// Everything the profiler read at one time.
#[derive(Clone)]
struct Sample {
    at: Instant,
    program: Option<Arc<DrawerTotals>>,
    preview: Option<Arc<DrawerTotals>>,
    sources: BTreeMap<SourceId, SourceTotals>,
    plan: PlanTotals,
    /// The longest plan between the sample before and this one.
    plan_max: u64,
    threads: Option<Vec<ThreadTime>>,
    cpu: Option<Duration>,
    streams: BTreeMap<u64, StreamReading>,
    /// The mixer, whose longest mix is the one since the sample before.
    mixer: MixerReading,
    /// The clients' views, as last reported.
    views: BTreeMap<ViewKey, ViewReading>,
}

/// The engine's profiler. Lives in the engine's shared state; every lock in it
/// is its own, never taken with the collection lock held except [`SourceMeters`]'s and
/// the plan's, which nothing holds while taking another.
pub(crate) struct Profiler {
    started: Instant,
    program: Arc<DrawerSlot>,
    preview: Arc<DrawerSlot>,
    sources: Arc<SourceMeters>,
    threads: Mutex<Option<Arc<dyn ThreadCpu>>>,
    history: Mutex<VecDeque<Sample>>,
    streams: Arc<Mutex<StreamMeters>>,
    mixer: Arc<Mutex<MixerSlot>>,
    views: ViewMeters,
    /// The program's frame period, in nanoseconds. The control thread sets it when a
    /// stage opens; the stats thread reads it.
    budget_ns: std::sync::atomic::AtomicU64,
}

fn budget_nanos(budget: Duration) -> u64 {
    u64::try_from(budget.as_nanos()).unwrap_or(u64::MAX)
}

impl Profiler {
    /// A profiler whose drawers keep up at `budget` a frame, reading the per-source
    /// and plan totals from `sources`.
    pub(crate) fn new(budget: Duration, sources: Arc<SourceMeters>) -> Self {
        Self {
            started: Instant::now(),
            program: Arc::default(),
            preview: Arc::default(),
            sources,
            threads: Mutex::new(None),
            history: Mutex::new(VecDeque::new()),
            streams: Arc::default(),
            mixer: Arc::default(),
            views: ViewMeters::default(),
            budget_ns: std::sync::atomic::AtomicU64::new(budget_nanos(budget)),
        }
    }

    fn budget(&self) -> Duration {
        Duration::from_nanos(self.budget_ns.load(std::sync::atomic::Ordering::Relaxed))
    }

    /// The frame period the next stage's meters and `profile.get` use.
    pub(crate) fn set_budget(&self, budget: Duration) {
        self.budget_ns
            .store(budget_nanos(budget), std::sync::atomic::Ordering::Relaxed);
    }

    /// A meter for a new run of the program stage's render thread.
    pub(crate) fn program_meter(&self) -> DrawMeter {
        self.program.meter(self.budget())
    }

    /// The camera `scene` was drawn through last by the program stage or the preview
    /// hub, the most recent one, while one of them drew it in the last second
    /// (`scene.drawn_camera`).
    pub(crate) fn drawn_camera(
        &self,
        scene: &jstream_protocol::SceneId,
        now: Instant,
    ) -> Option<jstream_protocol::SceneCamera> {
        crate::drawn_camera::latest([self.program.cameras(), self.preview.cameras()], scene, now)
    }

    /// A meter for a new run of the preview hub's thread.
    pub(crate) fn preview_meter(&self) -> DrawMeter {
        self.preview.meter(self.budget())
    }

    /// Meters an encoded stream in `profile.get` until the guard drops.
    pub(crate) fn add_stream(&self, meter: StreamMeter) -> StreamGuard {
        streams::add_stream(&self.streams, meter)
    }

    /// Where the preview hub registers its streams.
    pub(crate) fn stream_registry(&self) -> StreamRegistry {
        StreamRegistry(Arc::clone(&self.streams))
    }

    /// Meters the running stage's mixer until the guard drops.
    pub(crate) fn add_mixer(&self, source: MixerSource) -> MixerGuard {
        streams::add_mixer(&self.mixer, source)
    }

    /// Records a session's `preview.report`.
    ///
    /// # Errors
    /// `invalid_argument` on `view` for a session's 17th view.
    pub(crate) fn report_view(
        &self,
        client_id: &jstream_protocol::ClientId,
        client: &str,
        view: &str,
        counts: jstream_protocol::ViewCounts,
    ) -> Result<(), jstream_protocol::ProtocolError> {
        self.views.report(client_id, client, view, counts)
    }

    /// The session has ended: its views stay only in the windows that reach them.
    pub(crate) fn end_views(&self, client_id: &jstream_protocol::ClientId) {
        self.views.end_session(client_id);
    }

    /// Reads each thread's CPU time from `threads` from now on.
    pub(crate) fn set_threads(&self, threads: Arc<dyn ThreadCpu>) {
        *lock(&self.threads) = Some(threads);
    }

    /// Takes a sample now, with the process's CPU time `cpu` and the audio inputs'
    /// totals `inputs`. The stats threads call it once a second, outside the collection
    /// lock.
    pub(crate) fn sample(&self, cpu: Option<Duration>, inputs: InputTotals) {
        let sample = self.read(cpu, inputs);
        self.keep(sample);
    }

    /// The profile of the last `seconds` (or the default), its lists cut at `top`, with
    /// the process's CPU time now `cpu` and the audio inputs' totals `inputs`. Takes a
    /// sample. Called outside the collection lock.
    pub(crate) fn profile(
        &self,
        seconds: Option<u32>,
        top: Option<u32>,
        cpu: Option<Duration>,
        inputs: InputTotals,
    ) -> ProfileInfo {
        let seconds = seconds
            .unwrap_or(DEFAULT_PROFILE_SECONDS)
            .clamp(1, MAX_PROFILE_SECONDS);
        let top = top.unwrap_or(DEFAULT_PROFILE_TOP).min(MAX_PROFILE_TOP) as usize;
        let mut now = self.read(cpu, inputs);
        let plan_max = now.plan_max;
        let block_max = now.mixer.max_nanos;
        let base = {
            let history = lock(&self.history);
            let wanted = now
                .at
                .checked_sub(Duration::from_secs(u64::from(seconds)))
                .unwrap_or(self.started);
            // The newest sample at least `seconds` old, else the oldest there is.
            let base = history
                .iter()
                .rev()
                .find(|sample| sample.at <= wanted)
                .or_else(|| history.front())
                .filter(|sample| sample.at < now.at)
                .cloned();
            // The longest plan of every sample after the base.
            let since = base.as_ref().map(|base| base.at);
            let longest = history
                .iter()
                .filter(|sample| since.is_none_or(|since| sample.at > since))
                .map(|sample| sample.plan_max)
                .max()
                .unwrap_or(0);
            now.plan_max = now.plan_max.max(longest);
            // And the longest mix, the same way.
            let longest = history
                .iter()
                .filter(|sample| since.is_none_or(|since| sample.at > since))
                .map(|sample| sample.mixer.max_nanos)
                .max()
                .unwrap_or(0);
            now.mixer.max_nanos = now.mixer.max_nanos.max(longest);
            base
        };
        let info = window(&now, base.as_ref(), self.started, self.budget(), top);
        // Kept with only its own longest plan, so a later window doesn't count the
        // earlier ones twice over a base after them.
        now.plan_max = plan_max;
        now.mixer.max_nanos = block_max;
        self.keep(now);
        info
    }

    fn read(&self, cpu: Option<Duration>, inputs: InputTotals) -> Sample {
        let reader = lock(&self.threads).clone();
        let threads = reader.and_then(|reader| reader.threads());
        let plan = self.sources.read_plan();
        Sample {
            at: Instant::now(),
            program: self.program.load(),
            preview: self.preview.load(),
            sources: self.sources.read(),
            plan,
            plan_max: plan.max,
            threads,
            cpu,
            streams: lock(&self.streams).read(),
            mixer: lock(&self.mixer).read(inputs),
            views: self.views.read(),
        }
    }

    fn keep(&self, sample: Sample) {
        let mut history = lock(&self.history);
        let keep_for = Duration::from_secs(u64::from(MAX_PROFILE_SECONDS) + 1);
        // One sample just before the window's start is kept, so a full window has a base.
        while history.len() > 1
            && history
                .get(1)
                .is_some_and(|next| sample.at.saturating_duration_since(next.at) > keep_for)
        {
            history.pop_front();
        }
        let crowded = history.len() > 1
            && history
                .back()
                .is_some_and(|last| sample.at.saturating_duration_since(last.at) < SAMPLE_SPACING);
        if crowded && let Some(last) = history.pop_back() {
            // The sample replaced keeps the longest plan it saw.
            let mut sample = sample;
            sample.plan_max = sample.plan_max.max(last.plan_max);
            sample.mixer.max_nanos = sample.mixer.max_nanos.max(last.mixer.max_nanos);
            history.push_back(sample);
        } else {
            history.push_back(sample);
        }
    }
}

/// The profile between `base` (or the start, with none) and `now`.
fn window(
    now: &Sample,
    base: Option<&Sample>,
    started: Instant,
    budget: Duration,
    top: usize,
) -> ProfileInfo {
    let since = base.map_or(started, |base| base.at);
    let span = now.at.saturating_duration_since(since);
    let seconds = span.as_secs_f32();
    let mut drawers = Vec::new();
    let mut units = Vec::new();
    for (drawer, current, before) in [
        (
            Drawer::Program,
            &now.program,
            base.and_then(|b| b.program.as_ref()),
        ),
        (
            Drawer::Preview,
            &now.preview,
            base.and_then(|b| b.preview.as_ref()),
        ),
    ] {
        let Some(current) = current else {
            continue;
        };
        // Totals of an earlier run of the drawer count from zero.
        let before = before.filter(|before| before.run == current.run);
        if let Some((profile, drawn)) = drawer_profile(drawer, current, before) {
            drawers.push(profile);
            units.extend(unit_profiles(drawer, current, before, drawn));
        }
    }
    units.sort_by_key(|unit| std::cmp::Reverse(unit.1));
    let gpu_timing = units.iter().any(|(unit, _)| unit.gpu_ms.is_some());
    let units = units.into_iter().take(top).map(|(unit, _)| unit).collect();
    ProfileInfo {
        seconds: finite(seconds),
        frame_budget_ms: finite(budget.as_secs_f32() * 1000.0),
        gpu_timing,
        thread_cpu: now.threads.is_some(),
        drawers,
        units,
        sources: source_profiles(now, base, top),
        plan: plan_profile(now, base),
        process_cpu_pct: now.cpu.and_then(|cpu| {
            let before = base.map_or(Some(Duration::ZERO), |base| base.cpu)?;
            Some(percent(cpu.saturating_sub(before), span))
        }),
        threads: thread_profiles(now, base, span, top),
        streams: stream_profiles(&now.streams, base.map(|base| &base.streams), span, top),
        mixer: mixer_profile(
            &now.mixer,
            base.map(|base| &base.mixer),
            now.mixer.max_nanos,
        ),
        views: view_profiles(&now.views, base.map(|base| &base.views), since, span),
        // The engine adds the JTunnel receiver's, the warm scenes', the PTZ controller
        // endpoints' and the PTZ cameras', which aren't sampled.
        network: None,
        warm: Vec::new(),
        ptz_controllers: Vec::new(),
        ptz_cameras: Vec::new(),
    }
}

/// A drawer's profile in the window, and the nanoseconds it drew for; `None` when it
/// drew no frame in it.
fn drawer_profile(
    drawer: Drawer,
    now: &DrawerTotals,
    before: Option<&Arc<DrawerTotals>>,
) -> Option<(DrawerProfile, u64)> {
    let frames = now.frames.saturating_sub(before.map_or(0, |b| b.frames));
    if frames == 0 {
        return None;
    }
    let drawn = now.nanos.saturating_sub(before.map_or(0, |b| b.nanos));
    let histogram: Vec<u32> = (0..BUCKETS)
        .map(|bucket| {
            let count = now.histogram.get(bucket).copied().unwrap_or(0);
            let earlier = before.map_or(0, |b| b.histogram.get(bucket).copied().unwrap_or(0));
            count.saturating_sub(earlier)
        })
        .collect();
    let total: u64 = histogram.iter().map(|count| u64::from(*count)).sum();
    // The bucket the frame at 95% of them falls in.
    let at = total.saturating_mul(95).div_ceil(100).max(1);
    let mut seen = 0u64;
    let mut p95 = 0;
    let mut top = 0;
    for (bucket, count) in histogram.iter().enumerate() {
        if *count == 0 {
            continue;
        }
        seen += u64::from(*count);
        if seen >= at && p95 == 0 {
            p95 = bucket_top(bucket);
        }
        top = bucket_top(bucket);
    }
    // The longest frame itself, from the seconds published since the base; the top of
    // its histogram bucket if the meter no longer remembers them.
    let longest = now
        .maxes
        .longest(before.map_or(0, |b| b.seconds), now.seconds);
    let max = if longest > 0 { longest } else { top };
    let phase = |at: usize| {
        let spent = now.phases[at].saturating_sub(before.map_or(0, |b| b.phases[at]));
        ms(spent / frames)
    };
    let phases = PhaseProfile {
        uploads_ms: phase(Phase::Uploads as usize),
        captures_ms: phase(Phase::Captures as usize),
        chains_ms: phase(Phase::Chains as usize),
        passes_ms: phase(Phase::Passes as usize),
        finish_ms: phase(Phase::Finish as usize),
    };
    debug_assert_eq!(PHASES, 5, "every phase is reported");
    Some((
        DrawerProfile {
            drawer,
            frames,
            frame_ms: ms(drawn / frames),
            frame_p95_ms: ms(p95),
            frame_max_ms: ms(max),
            over_budget: now
                .over_budget
                .saturating_sub(before.map_or(0, |b| b.over_budget)),
            skipped: now.skipped.saturating_sub(before.map_or(0, |b| b.skipped)),
            model_resolution: match now.model_percent {
                0 => 100,
                percent => percent,
            },
            model_frames_reduced: now
                .model_reduced
                .saturating_sub(before.map_or(0, |b| b.model_reduced)),
            preview_skipped: now
                .preview_skipped
                .saturating_sub(before.map_or(0, |b| b.preview_skipped)),
            submits: per_frame(
                now.submits.saturating_sub(before.map_or(0, |b| b.submits)),
                frames,
            ),
            phases,
        },
        drawn,
    ))
}

/// The units a drawer ran in the window, each with its total time there.
fn unit_profiles(
    drawer: Drawer,
    now: &DrawerTotals,
    before: Option<&Arc<DrawerTotals>>,
    drawn: u64,
) -> Vec<(UnitProfile, u64)> {
    let earlier: BTreeMap<&UnitKey, &UnitTotals> = before
        .map(|b| b.units.iter().map(|(key, totals)| (key, totals)).collect())
        .unwrap_or_default();
    now.units
        .iter()
        .filter_map(|(key, totals)| {
            let before = earlier.get(key);
            let frames = totals.frames.saturating_sub(before.map_or(0, |b| b.frames));
            if frames == 0 {
                return None;
            }
            let spent = totals.nanos.saturating_sub(before.map_or(0, |b| b.nanos));
            // Over the timed frames it ran in (one in `GPU_EVERY`), where the device
            // times them.
            let gpu_frames = totals
                .gpu_frames
                .saturating_sub(before.map_or(0, |b| b.gpu_frames));
            let gpu_spent = totals
                .gpu_nanos
                .saturating_sub(before.map_or(0, |b| b.gpu_nanos));
            let gpu_ms = (gpu_frames > 0).then(|| ms(gpu_spent / gpu_frames));
            let gpu_parts = totals
                .gpu_parts
                .iter()
                .enumerate()
                .filter_map(|(number, &(part_frames, part_spent))| {
                    let (before_frames, before_spent) =
                        before.map_or((0, 0), |b| b.gpu_parts[number]);
                    let part_frames = part_frames.saturating_sub(before_frames);
                    let part = GpuPart::of(number)?;
                    (part_frames > 0).then(|| GpuPartProfile {
                        part: protocol_part(part),
                        gpu_ms: ms(part_spent.saturating_sub(before_spent) / part_frames),
                    })
                })
                .collect();
            let share = if drawn == 0 {
                0.0
            } else {
                (spent as f64 / drawn as f64).min(1.0) as f32
            };
            Some((
                UnitProfile {
                    drawer,
                    unit: unit(key),
                    frames,
                    ms: ms(spent / frames),
                    recent_max_ms: ms(totals.recent_max),
                    share: finite(share),
                    gpu_ms,
                    gpu_parts,
                },
                spent,
            ))
        })
        .collect()
}

/// The protocol's name for `part`.
fn protocol_part(part: GpuPart) -> jstream_protocol::GpuPart {
    match part {
        GpuPart::Model => jstream_protocol::GpuPart::Model,
        GpuPart::ViewDepth => jstream_protocol::GpuPart::ViewDepth,
        GpuPart::Surface => jstream_protocol::GpuPart::Surface,
        GpuPart::ShadowMaps => jstream_protocol::GpuPart::ShadowMaps,
        GpuPart::Filter(index) => jstream_protocol::GpuPart::Filter {
            index: index as u32,
        },
    }
}

/// The protocol's name for `key`.
fn unit(key: &UnitKey) -> ProfileUnit {
    match key {
        UnitKey::Upload(source_id) => ProfileUnit::Upload {
            source_id: source_id.clone(),
        },
        UnitKey::Capture(capture) => ProfileUnit::Capture {
            source_id: capture.source.clone(),
        },
        UnitKey::Chain(owner) => match owner {
            ChainOwner::Source(source_id) => ProfileUnit::SourceChain {
                source_id: source_id.clone(),
            },
            ChainOwner::Scene(scene_id) => ProfileUnit::SceneChain {
                scene_id: scene_id.clone(),
            },
            // A model source's filters over an item's layer are timed with the item
            // (`run_chains`), so this arm only names them the same way.
            ChainOwner::Item(scene_id, item_id) | ChainOwner::Shown(_, scene_id, item_id) => {
                ProfileUnit::ItemEffects {
                    scene_id: scene_id.clone(),
                    item_id: item_id.clone(),
                }
            }
            ChainOwner::Master(mix_id) => ProfileUnit::MasterChain {
                mix_id: mix_id.clone(),
            },
            ChainOwner::Output(output_id) => ProfileUnit::OutputChain {
                output_id: output_id.clone(),
            },
            ChainOwner::Placed(source_id, scene_id) => ProfileUnit::PlacedChain {
                source_id: source_id.clone(),
                scene_id: scene_id.clone(),
            },
        },
        UnitKey::Pass(scene_id) => ProfileUnit::ScenePass {
            scene_id: scene_id.clone(),
        },
        UnitKey::Composite => ProfileUnit::Composite,
    }
}

/// The sources that cost time in the window, costliest first.
fn source_profiles(now: &Sample, base: Option<&Sample>, top: usize) -> Vec<SourceProfile> {
    let since = base.map(|base| base.at);
    let mut sources: Vec<(SourceProfile, u64)> = now
        .sources
        .iter()
        .filter_map(|(source_id, totals)| {
            let before = base
                .and_then(|base| base.sources.get(source_id))
                .copied()
                .unwrap_or_default();
            let paints = totals.paints.saturating_sub(before.paints);
            let paint = totals.paint_nanos.saturating_sub(before.paint_nanos);
            let looks = totals.looks.saturating_sub(before.looks);
            let look = totals.look_nanos.saturating_sub(before.look_nanos);
            let build = totals
                .build
                .filter(|(at, _)| since.is_none_or(|since| *at > since))
                .map(|(_, took)| took);
            if paints == 0 && looks == 0 && build.is_none() {
                return None;
            }
            let cost = paint
                .saturating_add(look)
                .saturating_add(build.unwrap_or(0));
            Some((
                SourceProfile {
                    source_id: source_id.clone(),
                    paints,
                    paint_ms: ms(paint.checked_div(paints).unwrap_or(0)),
                    looks,
                    look_ms: ms(look.checked_div(looks).unwrap_or(0)),
                    build_ms: build.map(ms),
                },
                cost,
            ))
        })
        .collect();
    sources.sort_by_key(|source| std::cmp::Reverse(source.1));
    sources.into_iter().take(top).map(|(s, _)| s).collect()
}

fn plan_profile(now: &Sample, base: Option<&Sample>) -> PlanProfile {
    let before = base.map(|base| base.plan).unwrap_or_default();
    let plans = now.plan.plans.saturating_sub(before.plans);
    let spent = now.plan.nanos.saturating_sub(before.nanos);
    PlanProfile {
        plans,
        ms: ms(spent.checked_div(plans).unwrap_or(0)),
        recent_max_ms: ms(now.plan_max),
    }
}

/// The threads by name, busiest first. A thread is matched to its earlier reading by its
/// ID and name, so an ID the OS reused for a new thread counts from zero.
fn thread_profiles(
    now: &Sample,
    base: Option<&Sample>,
    span: Duration,
    top: usize,
) -> Vec<ThreadProfile> {
    let Some(threads) = &now.threads else {
        return Vec::new();
    };
    let earlier: BTreeMap<(u64, &str), Duration> = base
        .and_then(|base| base.threads.as_ref())
        .map(|threads| {
            threads
                .iter()
                .map(|t| ((t.id, t.name.as_str()), t.cpu))
                .collect()
        })
        .unwrap_or_default();
    let mut by_name: BTreeMap<&str, (u32, Duration)> = BTreeMap::new();
    for thread in threads {
        let before = earlier
            .get(&(thread.id, thread.name.as_str()))
            .copied()
            .unwrap_or(Duration::ZERO);
        let entry = by_name.entry(thread.name.as_str()).or_default();
        entry.0 = entry.0.saturating_add(1);
        entry.1 = entry.1.saturating_add(thread.cpu.saturating_sub(before));
    }
    let mut named: Vec<(ThreadProfile, Duration)> = by_name
        .into_iter()
        .map(|(name, (count, used))| {
            let own = name.starts_with("jstream-") || name == "jstream";
            let name = (!name.is_empty()).then(|| clean(name));
            (
                ThreadProfile {
                    name: name.clone().filter(|_| own),
                    remote_name: name.filter(|_| !own),
                    count,
                    cpu_pct: percent(used, span),
                },
                used,
            )
        })
        .collect();
    named.sort_by_key(|thread| std::cmp::Reverse(thread.1));
    named.into_iter().take(top).map(|(t, _)| t).collect()
}

/// A thread name with control characters dropped and at most 64 characters.
fn clean(name: &str) -> String {
    name.chars().filter(|c| !c.is_control()).take(64).collect()
}

fn percent(used: Duration, span: Duration) -> Finite32 {
    if span.is_zero() {
        return Finite32::ZERO;
    }
    finite((used.as_secs_f64() / span.as_secs_f64() * 100.0) as f32)
}

/// `nanos` in milliseconds.
fn ms(nanos: u64) -> Finite32 {
    finite((nanos as f64 / 1_000_000.0) as f32)
}

/// `total` over `frames` frames, as an average per frame.
fn per_frame(total: u64, frames: u64) -> Finite32 {
    finite((total as f64 / frames.max(1) as f64) as f32)
}

fn finite(value: f32) -> Finite32 {
    Finite32::new(value).unwrap_or(Finite32::ZERO)
}

#[cfg(test)]
mod tests;
