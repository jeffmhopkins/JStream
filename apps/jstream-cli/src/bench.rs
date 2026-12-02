//! `bench`: a reproducible load run, judged against pass or fail gates (#1220).
//!
//! It builds a standard scenario on the engine it is connected to, made only of built-in
//! sources that need no hardware, so every run is the same. It records the program to a
//! file in `--out`, switches between the scenario's scenes with a transition on a fixed
//! beat, and reads `stats.tick` and `profile.get` while it does. Then it removes what it
//! made, writes `report.json`, `summary.md` and one frame sheet per switch to `--out`,
//! and fails ([`exit::GATES_FAILED`](crate::exit::GATES_FAILED)) if any gate fails.
//!
//! The gates are the alpha.5 bar by default ([`Gates::default`]): no dropped frame or
//! packet at any stage, no skipped render tick, the recording at the program's rate and
//! the program's frames inside their budget. `--gates <file>` reads other limits from a
//! JSON file; a field it leaves out keeps its default.
//!
//! After each switch it probes the recording's stream (`quality.probe`, ADR-0145): PSNR
//! and SSIM of three encoded frames against what the encoder was given. The probe gates
//! read the worst frame of every probe, and a probe the engine couldn't take fails its
//! own gate.

use crate::block::block_on;
use crate::exit::CliError;
use jstream_control::protocol::{
    Action, ActionResult, Batch, BlendMode, Call, CallResult, DropCounts, Easing, Edit, Event,
    FrameSheet, FrameStrip, ItemGeometry, ItemId, OutputId, OutputKind, OutputStatsInfo,
    ProfileInfo, Query, QueryResult, RecordContainer, SceneId, Settings, Size, SourceId,
    SourceKind, TransitionPresetId, Vec2, ViewCounts,
};
use jstream_control::protocol::{MAX_PSNR_DB, ProbeStream, QualityProbeInfo};
use jstream_control::{Control, EventStream};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fmt::Write as _;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

/// The run's length when `--seconds` names none.
pub const DEFAULT_SECONDS: u32 = 20;
/// The beat of the scene switches when `--switch-every` names none, in milliseconds.
pub const DEFAULT_SWITCH_MS: u32 = 4000;
/// The transition each switch takes when `--preset` names none.
pub const DEFAULT_PRESET: &str = "fade";
/// The shortest run: the stats come once a second, and a gate needs a few of them.
pub const MIN_SECONDS: u32 = 5;
/// The longest run: `profile.get` covers at most a minute.
pub const MAX_SECONDS: u32 = 60;
/// How long the recording may take to send its first frame before the run gives up.
const START_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });
/// How long to wait for one more `stats.tick` after the run, so the last second counts.
const LAST_TICK_TIMEOUT: Duration = Duration::from_secs(3);
/// The canvas size the scenarios lay their items out for, when `state.get` has none.
const FALLBACK_CANVAS: (u32, u32) = (1920, 1080);

/// A standard scenario.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scenario {
    /// Two scenes, each a solid colour and a running timer: the floor every machine
    /// should hold.
    Basic,
    /// Two scenes of layered, moving work: an animated backdrop, shapes blended over it
    /// with transparency, a nested scene, a 3D-tilted item and a running timer.
    Layered,
    /// Two scenes of 48 small 2D items each, animated backdrops and timers drawn at a
    /// tenth of the canvas: each one rebuilds its mip chain whenever its source changes.
    Small2d,
    /// A looping media file (`--media`), full canvas and then smaller over a colour.
    Media,
    /// An animated browser page the bench writes, full canvas and then smaller.
    Browser,
    /// The primary display's capture, full canvas and then smaller.
    Display,
    /// The first webcam, full canvas and then smaller.
    Webcam,
}

impl Scenario {
    /// Every scenario, in order.
    pub const EVERY: [Scenario; 7] = [
        Scenario::Basic,
        Scenario::Layered,
        Scenario::Small2d,
        Scenario::Media,
        Scenario::Browser,
        Scenario::Display,
        Scenario::Webcam,
    ];

    /// What `--scenario all`, the default, runs: every scenario but the two that capture
    /// the machine's screen and camera, which run only when named. One the machine can't
    /// build is skipped with its reason.
    pub const ALL: [Scenario; 5] = [
        Scenario::Basic,
        Scenario::Layered,
        Scenario::Small2d,
        Scenario::Media,
        Scenario::Browser,
    ];

    /// Its name on the command line and in the report.
    pub fn name(self) -> &'static str {
        match self {
            Scenario::Basic => "basic",
            Scenario::Layered => "layered",
            Scenario::Small2d => "small_2d",
            Scenario::Media => "media",
            Scenario::Browser => "browser",
            Scenario::Display => "display",
            Scenario::Webcam => "webcam",
        }
    }

    /// The source kind it shows that not every engine has, if any.
    fn needs_kind(self) -> Option<&'static str> {
        match self {
            Scenario::Basic | Scenario::Layered | Scenario::Small2d => None,
            Scenario::Media => Some("media"),
            Scenario::Browser => Some("browser"),
            Scenario::Display => Some("display"),
            Scenario::Webcam => Some("webcam"),
        }
    }

    /// The scenarios a comma-separated list of names selects, `all` standing for
    /// [`Scenario::ALL`], each once, in the order given.
    pub fn parse(names: &str) -> Option<Vec<Scenario>> {
        let mut out: Vec<Scenario> = Vec::new();
        for name in names.split(',') {
            let picked = match name {
                "all" => Scenario::ALL.to_vec(),
                _ => vec![
                    Scenario::EVERY
                        .into_iter()
                        .find(|scenario| scenario.name() == name)?,
                ],
            };
            for scenario in picked {
                if !out.contains(&scenario) {
                    out.push(scenario);
                }
            }
        }
        Some(out)
    }
}

/// What `bench` was asked to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BenchOptions {
    /// The scenarios to run, one after another.
    pub scenarios: Vec<Scenario>,
    /// How long each one runs, from its recording's first frame.
    pub seconds: u32,
    /// The beat of the scene switches, in milliseconds.
    pub switch_ms: u32,
    /// The transition preset each switch takes.
    pub preset: String,
    /// The directory the recordings, frame sheets and reports go to. Created if missing.
    pub out: String,
    /// A JSON file of gate limits to use instead of the defaults.
    pub gates: Option<String>,
    /// The file the `media` scenario loops, on the engine's machine.
    pub media: Option<String>,
}

/// The limits a run must stay within. Every count is over the measured window, from the
/// recording's first frame to the end of the run.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Gates {
    /// Capture frames dropped that the canvas could have shown (a capture faster than
    /// the canvas replaces the frames it can't show, and those don't count).
    pub capture_frames: u64,
    /// Audio frames dropped before the mixer.
    pub audio_frames: u64,
    /// Render ticks skipped to catch up with the clock.
    pub render_ticks: u64,
    /// Video frames dropped before an encoder took them.
    pub encode_frames: u64,
    /// Audio blocks dropped before an encoder took them.
    pub encode_blocks: u64,
    /// Encoded packets dropped on the way to an output.
    pub output_packets: u64,
    /// The recording's own dropped video frames.
    pub recording_dropped_frames: u64,
    /// The recording's other dropped packets.
    pub recording_dropped_packets: u64,
    /// The recording's frame rate over the window, as a share of the program's.
    pub min_fps_ratio: f64,
    /// The share of the program's frames, in percent, that took longer than their
    /// budget.
    pub max_over_budget_pct: f64,
    /// Scene switches whose frame sheet couldn't be read.
    pub failed_switches: u64,
    /// Video frames any encoded stream (an output's or a preview's) lost between its
    /// encoder's input and where it sends them, from `profile.get`'s `streams`.
    pub stream_dropped_frames: u64,
    /// Video frames any encoded stream's encoder took more than a frame period late.
    pub stream_late_frames: u64,
    /// Mixer blocks whose mix took longer than the audio they hold.
    pub mixer_late_blocks: u64,
    /// Frames the mixer skipped to catch up with the clock.
    pub mixer_skipped_frames: u64,
    /// Frames the audio inputs had no audio for when the mixer read them.
    pub mixer_underrun_frames: u64,
    /// Frames the audio inputs dropped before the mixer read them.
    pub mixer_dropped_frames: u64,
    /// Times a client's view showed its waiting text where a picture belongs, from
    /// `profile.get`'s `views` (ADR-0132). A scene switch that flashes "Starting…"
    /// counts here.
    pub view_placeholders: u64,
    /// Times a client's view showed why it had no picture instead of one.
    pub view_blanks: u64,
    /// Frames a client's view left undecoded to catch up.
    pub view_skipped: u64,
    /// Frames or decoders a client's view had refused.
    pub view_decode_errors: u64,
    /// Switches whose quality probe of the recording failed (ADR-0145).
    pub failed_probes: u64,
    /// The lowest luma PSNR, in dB, any probed frame of the recording may have.
    pub min_probe_psnr_y: f64,
    /// The lowest luma SSIM any probed frame of the recording may have.
    pub min_probe_ssim_y: f64,
}

impl Default for Gates {
    /// The alpha.5 bar: nothing dropped or late anywhere, the recording at the
    /// program's rate (within 2%, for the stats' one-second granularity), every program
    /// frame in budget, every client view showing pictures without a placeholder, and
    /// every probed frame of the recording at 35 dB luma PSNR and 0.95 SSIM or better,
    /// where a hardware H.264 encoder at the default profile's rate sits well above.
    fn default() -> Self {
        Gates {
            capture_frames: 0,
            audio_frames: 0,
            render_ticks: 0,
            encode_frames: 0,
            encode_blocks: 0,
            output_packets: 0,
            recording_dropped_frames: 0,
            recording_dropped_packets: 0,
            min_fps_ratio: 0.98,
            max_over_budget_pct: 0.0,
            failed_switches: 0,
            stream_dropped_frames: 0,
            stream_late_frames: 0,
            mixer_late_blocks: 0,
            mixer_skipped_frames: 0,
            mixer_underrun_frames: 0,
            mixer_dropped_frames: 0,
            view_placeholders: 0,
            view_blanks: 0,
            view_skipped: 0,
            view_decode_errors: 0,
            failed_probes: 0,
            min_probe_psnr_y: 35.0,
            min_probe_ssim_y: 0.95,
        }
    }
}

impl Gates {
    /// The gates in `path`, or the defaults without one.
    ///
    /// # Errors
    /// [`CliError::Usage`] when the file can't be read or isn't a gates object.
    pub fn load(path: Option<&str>) -> Result<Gates, CliError> {
        let Some(path) = path else {
            return Ok(Gates::default());
        };
        let text = std::fs::read_to_string(path)
            .map_err(|error| CliError::Usage(format!("could not read `{path}`: {error}")))?;
        serde_json::from_str(&text)
            .map_err(|error| CliError::Usage(format!("`{path}` is not a gates file: {error}")))
    }
}

/// One gate's verdict.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Check {
    /// What it measures.
    pub name: &'static str,
    /// What the run measured.
    pub value: f64,
    /// The limit.
    pub limit: f64,
    /// Whether the limit is a floor (`>=`) rather than a ceiling (`<=`).
    pub at_least: bool,
    /// Whether the run passed it.
    pub pass: bool,
}

impl Check {
    fn at_most(name: &'static str, value: f64, limit: f64) -> Check {
        Check {
            name,
            value,
            limit,
            at_least: false,
            pass: value <= limit,
        }
    }

    fn at_least(name: &'static str, value: f64, limit: f64) -> Check {
        Check {
            name,
            value,
            limit,
            at_least: true,
            pass: value >= limit,
        }
    }
}

/// One scene switch of a run.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Switch {
    /// The scene switched to.
    pub scene: String,
    /// Milliseconds into the run.
    pub at_ms: u64,
    /// The frame sheet's file in the output directory, when it was read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sheet: Option<String>,
    /// Why there is no sheet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// The recording's quality probe after the switch, when it answered.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe: Option<QualityProbeInfo>,
    /// Why there is no probe.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub probe_error: Option<String>,
}

/// What the recording did over the window.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Recording {
    /// Video frames handed to the muxer.
    pub frames: u64,
    /// The window's length on the engine's clock, in milliseconds.
    pub ms: u64,
    /// `frames` over `ms`, a second.
    pub fps: f64,
    /// Dropped video frames.
    pub dropped_frames: u64,
    /// Other dropped packets.
    pub dropped_packets: u64,
    /// The mean bit rate, in kilobits a second.
    pub kbps: f64,
}

/// One scenario's run.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Run {
    /// The scenario.
    pub scenario: Scenario,
    /// The `stats.tick` events the window covers.
    pub ticks: u64,
    /// The program's frame rate, from `profile.get`'s frame budget.
    pub program_fps: f64,
    /// The drops at each stage over the window.
    pub drops: DropCounts,
    /// The recording over the window.
    pub recording: Recording,
    /// The switches, in order.
    pub switches: Vec<Switch>,
    /// `profile.get` over the window, read before the recording stopped.
    pub profile: ProfileInfo,
    /// The views (client, label) a client opened or reloaded during the run: listed, but
    /// not gated.
    pub views_opened_during: Vec<(String, String)>,
    /// Every gate's verdict.
    pub checks: Vec<Check>,
    /// Whether every gate passed.
    pub pass: bool,
}

/// The whole bench: every scenario's run.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Report {
    /// The CLI that ran it.
    pub cli: &'static str,
    /// The limits it was judged by.
    pub gates: Gates,
    /// Each scenario's run.
    pub runs: Vec<Run>,
    /// The scenarios the machine couldn't build, and why. They pass.
    pub skipped: Vec<Skipped>,
    /// Whether every run passed.
    pub pass: bool,
}

/// A scenario the bench didn't run.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Skipped {
    /// The scenario.
    pub scenario: Scenario,
    /// Why: the engine has no such source kind, `--media` names no file, or its source
    /// showed no picture in time.
    pub reason: String,
}

/// Runs the bench on `control` and writes its summary to `out`. Returns whether every
/// gate passed.
///
/// # Errors
/// A [`CliError`] when the engine refuses the scenario or the output directory can't be
/// written. What the run made is removed again either way.
pub fn run(
    control: &dyn Control,
    options: &BenchOptions,
    out: &mut dyn Write,
) -> Result<bool, CliError> {
    let gates = Gates::load(options.gates.as_deref())?;
    let dir = PathBuf::from(&options.out);
    std::fs::create_dir_all(&dir)?;
    // Absolute for the engine, another process, but not `canonicalize`d: on Windows
    // that gives a `\\?\` path, which the engine refuses as a recording path.
    let dir = std::path::absolute(&dir)?;
    let canvas = canvas(control)?;
    let program = program_scene(control)?;
    let kinds = kinds(control);
    let inputs = Inputs {
        media: options.media.clone(),
        page: dir.join(PAGE_FILE),
    };
    if options.scenarios.contains(&Scenario::Browser) {
        std::fs::write(&inputs.page, PAGE)?;
    }
    let added_preset = ensure_preset(control, &options.preset)?;
    let with_added;
    let options = match &added_preset {
        Some(preset) => {
            with_added = BenchOptions {
                preset: preset.to_string(),
                ..options.clone()
            };
            &with_added
        }
        None => options,
    };
    let mut runs = Vec::new();
    let mut skipped = Vec::new();
    for &scenario in &options.scenarios {
        let plan = match (scenario.needs_kind(), &kinds) {
            (Some(_), None) => Err("the engine's source kinds couldn't be read".to_owned()),
            (Some(kind), Some(kinds)) if !kinds.iter().any(|k| k == kind) => {
                Err(format!("the engine has no `{kind}` source kind"))
            }
            _ => Plan::new(scenario, canvas, &inputs),
        };
        let plan = match plan {
            Ok(plan) => plan,
            Err(reason) => {
                writeln!(out, "bench: {} skipped: {reason}", scenario.name())?;
                skipped.push(Skipped { scenario, reason });
                continue;
            }
        };
        writeln!(out, "bench: {} for {}s", scenario.name(), options.seconds)?;
        let measured = plan
            .create(control)
            .and_then(|()| measure(control, &plan, options, &dir));
        // Removed whatever happened, and the program put back where it was.
        plan.remove(control, program.as_ref());
        match measured? {
            Ok(measured) => runs.push(judge(scenario, measured, &gates)),
            Err(reason) => {
                writeln!(out, "bench: {} skipped: {reason}", scenario.name())?;
                skipped.push(Skipped { scenario, reason });
            }
        }
    }
    if let Some(preset) = added_preset {
        // Best effort, like a plan's removal: a preset left behind is harmless.
        let _ = batch(control, vec![Edit::TransitionDelete { preset_id: preset }]);
    }
    let pass = runs.iter().all(|run| run.pass);
    let report = Report {
        cli: env!("CARGO_PKG_VERSION"),
        gates,
        runs,
        skipped,
        pass,
    };
    let summary = summary(&report);
    std::fs::write(
        dir.join("report.json"),
        serde_json::to_string_pretty(&report).map_err(std::io::Error::other)?,
    )?;
    std::fs::write(dir.join("summary.md"), &summary)?;
    out.write_all(summary.as_bytes())?;
    writeln!(out, "report: {}", dir.join("report.json").display())?;
    Ok(pass)
}

/// How long the default preset's fade takes when the bench adds it.
const DEFAULT_PRESET_MS: u32 = 400;

/// Adds a fade preset of its own (`bench_fade_<pid>`) when the default `fade` is asked
/// for and the engine's collection has none by that ID, as a new collection doesn't (it
/// starts with the one `cut` preset), and returns its ID: the switches take it, and the
/// run removes it again. A preset named with `--preset` is the caller's to have:
/// missing, its switches fail and say so, as they do when the engine refuses the preset.
fn ensure_preset(
    control: &dyn Control,
    preset: &str,
) -> Result<Option<TransitionPresetId>, CliError> {
    let state =
        serde_json::to_value(query(control, Query::StateGet)?).map_err(std::io::Error::other)?;
    let Some(edit) = preset_to_add(&state, preset) else {
        return Ok(None);
    };
    // An engine that refuses it still runs the bench: each switch then names the missing
    // preset in the report.
    let Edit::TransitionCreate { preset_id, .. } = &edit else {
        return Ok(None);
    };
    let preset_id = preset_id.clone();
    Ok(batch(control, vec![edit]).ok().map(|()| preset_id))
}

/// The `transition.create` that adds the bench's fade, when `preset` is the default and
/// `state` (a `state.get` result) has no preset by that ID.
fn preset_to_add(state: &Value, preset: &str) -> Option<Edit> {
    let has = state["transitions"]["presets"]
        .as_array()
        .is_some_and(|presets| presets.iter().any(|p| p["preset_id"] == preset));
    (preset == DEFAULT_PRESET && !has).then(|| Edit::TransitionCreate {
        preset_id: TransitionPresetId::new(format!("bench_{preset}_{}", std::process::id())),
        name: "Fade (bench)".into(),
        kind: preset.into(),
        duration_ms: DEFAULT_PRESET_MS,
        easing: Easing::EaseInOut,
        settings: Settings::new(),
    })
}

/// The page the `browser` scenario shows, written to the output directory.
const PAGE_FILE: &str = "bench-page.html";
/// Something that changes every frame: a rotating gradient and a counter.
const PAGE: &str = r##"<!doctype html>
<html><head><meta charset="utf-8"><style>
html,body{margin:0;height:100%;background:#102030;overflow:hidden}
.spin{position:absolute;left:50%;top:50%;width:60vmin;height:60vmin;margin:-30vmin;
border-radius:50%;background:conic-gradient(#f06040,#40f080,#4080f0,#f06040);
animation:spin 2s linear infinite}
@keyframes spin{to{transform:rotate(1turn)}}
#n{position:absolute;left:4vw;bottom:4vh;font:bold 10vmin sans-serif;color:#fff}
</style></head><body><div class="spin"></div><div id="n">0</div>
<script>let n=0;(function f(){document.getElementById("n").textContent=++n;requestAnimationFrame(f)})();</script>
</body></html>
"##;
/// How long a capture, media or browser source may take to show a picture once the
/// recording runs before its scenario is skipped.
const FRAME_TIMEOUT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 10 });

/// What a scenario may need from outside the engine.
struct Inputs {
    /// `--media`.
    media: Option<String>,
    /// The browser page, written to the output directory.
    page: PathBuf,
}

/// The kinds the engine lists, or `None` when `kind.list` failed or listed nothing (an
/// engine always has built-in kinds), which skips every scenario that needs one.
fn kinds(control: &dyn Control) -> Option<Vec<String>> {
    match query(control, Query::KindList) {
        Ok(QueryResult::KindList { kinds }) if !kinds.is_empty() => {
            Some(kinds.into_iter().map(|k| k.kind_id).collect())
        }
        _ => None,
    }
}

/// A file reference the engine resolves as it is: `path` is absolute.
fn absolute_file(path: &str) -> Value {
    json!({"type": "asset", "root": "absolute", "path": path})
}

/// The canvas size from `state.get`.
fn canvas(control: &dyn Control) -> Result<(u32, u32), CliError> {
    match query(control, Query::StateGet)? {
        QueryResult::StateGet { canvas, .. } => Ok((canvas.width, canvas.height)),
        _ => Ok(FALLBACK_CANVAS),
    }
}

/// The scene on program before the bench, to put back after it.
fn program_scene(control: &dyn Control) -> Result<Option<SceneId>, CliError> {
    match query(control, Query::StudioGet)? {
        QueryResult::StudioGet { program_scene, .. } => Ok(program_scene),
        _ => Ok(None),
    }
}

fn query(control: &dyn Control, query: Query) -> Result<QueryResult, CliError> {
    match block_on(control.call(Call::Query { query }))?.result {
        CallResult::Query { result } => Ok(result),
        other => Err(CliError::Bench(format!(
            "the engine answered a query with {other:?}"
        ))),
    }
}

fn action(control: &dyn Control, action: Action) -> Result<Option<ActionResult>, CliError> {
    match block_on(control.call(Call::Action { action }))?.result {
        CallResult::Action { result } => Ok(result),
        _ => Ok(None),
    }
}

fn batch(control: &dyn Control, edits: Vec<Edit>) -> Result<(), CliError> {
    block_on(control.call(Call::Batch(Batch {
        edits,
        expected_rev: None,
        idempotency_key: None,
        ends_gesture: None,
    })))?;
    Ok(())
}

/// What a scenario puts on the engine: its scenes (the ones it switches between first,
/// then the nested ones), its sources and its recording, all under IDs of its own.
struct Plan {
    scenario: Scenario,
    prefix: String,
    edits: Vec<Edit>,
    /// The scenes it switches between.
    scenes: Vec<SceneId>,
    /// Every scene it creates, nested ones last.
    created_scenes: Vec<SceneId>,
    sources: Vec<SourceId>,
    /// The sources among `sources` that show a nested scene.
    scene_sources: Vec<SourceId>,
    /// The sources that must show a picture for the run to mean anything: a capture, a
    /// media file or a page. A scenario whose one doesn't is skipped.
    needs_frames: Vec<SourceId>,
    output: OutputId,
}

impl Plan {
    /// The plan for `scenario` on a canvas `width` by `height`.
    ///
    /// # Errors
    /// Why it can't run here: `media` without `--media`.
    fn new(
        scenario: Scenario,
        (width, height): (u32, u32),
        inputs: &Inputs,
    ) -> Result<Plan, String> {
        let prefix = format!("bench_{}_{}", scenario.name(), std::process::id());
        let mut plan = Plan {
            scenario,
            output: OutputId::new(format!("{prefix}_rec")),
            prefix,
            edits: Vec::new(),
            scenes: Vec::new(),
            created_scenes: Vec::new(),
            sources: Vec::new(),
            scene_sources: Vec::new(),
            needs_frames: Vec::new(),
        };
        let (w, h) = (width as f32, height as f32);
        let full = (w * 0.5, h * 0.5, w, h, 0.0);
        match scenario {
            Scenario::Basic => {
                for (n, colour) in [(1, "#203a5cff"), (2, "#5c2034ff")] {
                    let scene = plan.scene(&format!("a{n}"), true);
                    let bg = plan.source(&format!("bg{n}"), "color", json!({"color": colour}));
                    plan.item(&scene, &bg, full, None, None);
                    let timer = plan.source(&format!("timer{n}"), "timer", json!({}));
                    plan.item(
                        &scene,
                        &timer,
                        (w * 0.5, h * 0.5, w * 0.4, h * 0.15, 0.0),
                        None,
                        None,
                    );
                }
            }
            Scenario::Layered => {
                // A nested scene both top scenes place: a colour and a shape.
                let inner = plan.scene("inner", false);
                let inner_bg = plan.source("inner_bg", "color", json!({"color": "#10203080"}));
                plan.item(&inner, &inner_bg, full, None, None);
                let ring = plan.source("ring", "shape", json!({"color": "#f0c040ff"}));
                plan.item(
                    &inner,
                    &ring,
                    (w * 0.5, h * 0.5, h * 0.6, h * 0.6, 0.0),
                    None,
                    None,
                );
                let nested = plan.scene_source("nested", &inner);
                for (n, colour, blend) in [
                    (1, "#2a4a6a", BlendMode::Screen),
                    (2, "#6a2a4a", BlendMode::Multiply),
                ] {
                    let scene = plan.scene(&format!("a{n}"), true);
                    let backdrop = plan.source(
                        &format!("backdrop{n}"),
                        "backdrop",
                        json!({"color": colour}),
                    );
                    plan.item(&scene, &backdrop, full, None, None);
                    for (k, (x, colour)) in
                        [(0.25, "#ff6040c0"), (0.5, "#40ff80c0"), (0.75, "#4080ffc0")]
                            .into_iter()
                            .enumerate()
                    {
                        let shape = plan.source(
                            &format!("shape{n}_{k}"),
                            "shape",
                            json!({"color": colour}),
                        );
                        plan.item(
                            &scene,
                            &shape,
                            (w * x, h * 0.35, h * 0.4, h * 0.4, 15.0 * k as f32),
                            Some(0.8),
                            Some(blend),
                        );
                    }
                    let tilted = plan.item(
                        &scene,
                        &nested,
                        (w * 0.7, h * 0.7, w * 0.45, h * 0.45, 0.0),
                        Some(0.9),
                        None,
                    );
                    plan.tilt(&tilted, 25.0);
                    let timer = plan.source(&format!("timer{n}"), "timer", json!({}));
                    plan.item(
                        &scene,
                        &timer,
                        (w * 0.3, h * 0.8, w * 0.35, h * 0.12, 0.0),
                        None,
                        None,
                    );
                }
            }
            Scenario::Small2d => {
                // 8 animated backdrops and 8 timers, shared by both scenes, each placed
                // three times a scene in an 8 by 6 grid of cells a tenth of the canvas.
                let pool: Vec<SourceId> = (0..8)
                    .flat_map(|k| {
                        let hue = ["#a03030", "#30a030", "#3030a0", "#a0a030"][k % 4];
                        [
                            plan.source(&format!("bd{k}"), "backdrop", json!({"color": hue})),
                            plan.source(&format!("tm{k}"), "timer", json!({})),
                        ]
                    })
                    .collect();
                for n in 1..=2 {
                    let scene = plan.scene(&format!("a{n}"), true);
                    let bg = plan.source(&format!("bg{n}"), "color", json!({"color": "#101418ff"}));
                    plan.item(&scene, &bg, full, None, None);
                    for cell in 0..48usize {
                        let (col, row) = ((cell % 8) as f32, (cell / 8) as f32);
                        let source = pool[(cell + n) % pool.len()].clone();
                        plan.item(
                            &scene,
                            &source,
                            (
                                w * (col + 0.5) / 8.0,
                                h * (row + 0.5) / 6.0,
                                w * 0.1,
                                h * 0.1,
                                if n == 2 { 10.0 } else { 0.0 },
                            ),
                            None,
                            None,
                        );
                    }
                }
            }
            Scenario::Media | Scenario::Browser | Scenario::Display | Scenario::Webcam => {
                let (kind, settings) = match scenario {
                    Scenario::Media => {
                        let file = inputs
                            .media
                            .as_deref()
                            .ok_or_else(|| "no `--media <file>` to loop".to_owned())?;
                        ("media", json!({"file": absolute_file(file), "loop": true}))
                    }
                    Scenario::Browser => (
                        "browser",
                        json!({
                            "file": absolute_file(&inputs.page.display().to_string()),
                            "width": width,
                            "height": height,
                        }),
                    ),
                    Scenario::Display => ("display", json!({})),
                    _ => ("webcam", json!({})),
                };
                let shown = plan.source("shown", kind, settings);
                plan.needs_frames.push(shown.clone());
                // Full canvas, then smaller and turned over a colour: the switch between
                // them redraws the source at another size.
                let one = plan.scene("a1", true);
                plan.item(&one, &shown, full, None, None);
                let timer = plan.source("timer", "timer", json!({}));
                plan.item(
                    &one,
                    &timer,
                    (w * 0.8, h * 0.9, w * 0.3, h * 0.1, 0.0),
                    None,
                    None,
                );
                let two = plan.scene("a2", true);
                let bg = plan.source("bg", "color", json!({"color": "#203a5cff"}));
                plan.item(&two, &bg, full, None, None);
                plan.item(
                    &two,
                    &shown,
                    (w * 0.4, h * 0.45, w * 0.55, h * 0.55, -6.0),
                    None,
                    None,
                );
                plan.item(
                    &two,
                    &timer,
                    (w * 0.8, h * 0.9, w * 0.3, h * 0.1, 0.0),
                    None,
                    None,
                );
            }
        }
        Ok(plan)
    }

    fn id(&self, name: &str) -> String {
        format!("{}_{name}", self.prefix)
    }

    fn scene(&mut self, name: &str, top: bool) -> SceneId {
        let scene = SceneId::new(self.id(name));
        self.edits.push(Edit::SceneCreate {
            scene_id: scene.clone(),
            name: format!("Bench {} {name}", self.scenario.name()),
            role: None,
        });
        if top {
            self.scenes.push(scene.clone());
            self.created_scenes.insert(0, scene.clone());
        } else {
            self.created_scenes.push(scene.clone());
        }
        scene
    }

    fn source(&mut self, name: &str, kind: &str, settings: Value) -> SourceId {
        let source = SourceId::new(self.id(name));
        let settings = match settings {
            Value::Object(map) => Settings(map.into_iter().collect()),
            _ => Settings::new(),
        };
        self.edits.push(Edit::SourceCreate {
            source_id: source.clone(),
            name: format!("Bench {name}"),
            kind: SourceKind::Builtin { kind: kind.into() },
            settings,
            duplicated_from: None,
        });
        self.sources.push(source.clone());
        source
    }

    fn scene_source(&mut self, name: &str, scene: &SceneId) -> SourceId {
        let source = SourceId::new(self.id(name));
        self.edits.push(Edit::SourceCreate {
            source_id: source.clone(),
            name: format!("Bench {name}"),
            kind: SourceKind::Scene {
                scene_id: scene.clone(),
            },
            settings: Settings::new(),
            duplicated_from: None,
        });
        self.sources.push(source.clone());
        self.scene_sources.push(source.clone());
        source
    }

    /// Places `source` in `scene` centred at `(x, y)`, `width` by `height`, turned by
    /// `rotation` degrees.
    fn item(
        &mut self,
        scene: &SceneId,
        source: &SourceId,
        (x, y, width, height, rotation): (f32, f32, f32, f32, f32),
        opacity: Option<f32>,
        blend: Option<BlendMode>,
    ) -> ItemId {
        let n = self
            .edits
            .iter()
            .filter(|edit| matches!(edit, Edit::ItemAdd { .. }))
            .count();
        let item = ItemId::new(self.id(&format!("item{n}")));
        let geometry = geometry(x, y, width, height, rotation);
        self.edits.push(Edit::ItemAdd {
            scene_id: scene.clone(),
            item_id: item.clone(),
            source_id: source.clone(),
            transform: None,
            geometry,
            opacity: opacity.and_then(jstream_control::protocol::Finite32::new),
            blend,
        });
        item
    }

    /// Tilts `item`'s placement back by `degrees`, in 3D.
    fn tilt(&mut self, item: &ItemId, degrees: f32) {
        for edit in self.edits.iter_mut().rev() {
            if let Edit::ItemAdd {
                item_id,
                geometry: Some(geometry),
                ..
            } = edit
                && item_id == item
            {
                if let Some(tilt) = jstream_control::protocol::Finite32::new(degrees) {
                    geometry.tilt_deg = tilt;
                }
                return;
            }
        }
    }

    /// Creates the scenario and its recording to `path`.
    fn create(&self, control: &dyn Control) -> Result<(), CliError> {
        batch(control, self.edits.clone())
    }

    /// Removes everything the scenario made, ignoring what is already gone, after
    /// putting `program` back on program.
    fn remove(&self, control: &dyn Control, program: Option<&SceneId>) {
        let _ = action(
            control,
            Action::OutputStop {
                output_id: self.output.clone(),
            },
        );
        if let Some(program) = program {
            let _ = action(
                control,
                Action::SceneSwitch {
                    scene_id: program.clone(),
                    preset_id: Some(TransitionPresetId::new("cut")),
                    via: Vec::new(),
                },
            );
        }
        let mut edits = vec![Edit::OutputDelete {
            output_id: self.output.clone(),
        }];
        // What shows a thing goes before it: the top scenes, the sources that show the
        // nested scenes, the nested scenes, then the other sources.
        let (top, nested) = self.created_scenes.split_at(self.scenes.len());
        let (showing_scenes, others): (Vec<_>, Vec<_>) = self
            .sources
            .iter()
            .partition(|source| self.scene_sources.contains(source));
        let scenes = |scenes: &[SceneId]| {
            scenes
                .iter()
                .map(|scene| Edit::SceneDelete {
                    scene_id: scene.clone(),
                })
                .collect::<Vec<_>>()
        };
        let sources = |sources: Vec<&SourceId>| {
            sources
                .into_iter()
                .map(|source| Edit::SourceDelete {
                    source_id: source.clone(),
                })
                .collect::<Vec<_>>()
        };
        edits.extend(scenes(top));
        edits.extend(sources(showing_scenes));
        edits.extend(scenes(nested));
        edits.extend(sources(others));
        // One batch when it all goes; else one edit at a time, so a part already gone
        // doesn't keep the rest.
        if batch(control, edits.clone()).is_err() {
            for edit in edits {
                let _ = batch(control, vec![edit]);
            }
        }
    }
}

/// A placement centred at `(x, y)`, `width` by `height`, turned by `rotation` degrees.
fn geometry(x: f32, y: f32, width: f32, height: f32, rotation: f32) -> Option<ItemGeometry> {
    let mut geometry =
        ItemGeometry::try_new(Vec2::new(x, y)?, Size::try_new(width, height).ok()?).ok()?;
    geometry.rotation_deg = jstream_control::protocol::Finite32::new(rotation)?;
    Some(geometry)
}

/// What one scenario's run measured, before it is judged.
struct Measured {
    first: Tick,
    last: Tick,
    ticks: u64,
    switches: Vec<Switch>,
    profile: ProfileInfo,
    /// Each view (client, label) reported as the window opened.
    views_at_start: Vec<(String, String)>,
}

/// What one `stats.tick` said: the drop totals and the recording's stats.
#[derive(Clone, Debug, Default, PartialEq)]
struct Tick {
    drops: DropCounts,
    recording: Option<OutputStatsInfo>,
}

impl Tick {
    fn read(event: &Event, output: &OutputId) -> Option<Tick> {
        match event {
            Event::StatsTick { drops, outputs, .. } => Some(Tick {
                drops: *drops,
                recording: outputs
                    .iter()
                    .find(|stats| &stats.output_id == output)
                    .cloned(),
            }),
            _ => None,
        }
    }

    fn recording_frames(&self) -> u64 {
        self.recording.as_ref().map_or(0, |stats| stats.frames)
    }
}

/// Every event that has arrived, without waiting for more.
fn drain(events: &mut EventStream) -> Vec<Event> {
    let mut cx = Context::from_waker(Waker::noop());
    let mut arrived = Vec::new();
    while let Poll::Ready(Some(event)) = events.as_mut().poll_next(&mut cx) {
        arrived.push(event);
    }
    arrived
}

/// Starts the recording, waits for its first frame, then switches on the beat for the
/// run's length, reading the stats as they come.
/// Runs `plan` and measures it. The inner `Err` is why it was skipped: a source it needs
/// showed no picture within [`FRAME_TIMEOUT`] of the recording's start.
fn measure(
    control: &dyn Control,
    plan: &Plan,
    options: &BenchOptions,
    dir: &Path,
) -> Result<Result<Measured, String>, CliError> {
    let path = dir.join(format!("bench-{}.mp4", plan.scenario.name()));
    batch(
        control,
        vec![Edit::OutputCreate {
            output_id: plan.output.clone(),
            kind: OutputKind::Record {
                path: path.display().to_string(),
                container: RecordContainer::Mp4,
                folder: false,
            },
        }],
    )?;
    let first_scene = plan.scenes.first().cloned();
    if let Some(scene) = &first_scene {
        action(
            control,
            Action::SceneSwitch {
                scene_id: scene.clone(),
                preset_id: Some(TransitionPresetId::new("cut")),
                via: Vec::new(),
            },
        )?;
    }
    let mut events = control.events();
    action(
        control,
        Action::OutputStart {
            output_id: plan.output.clone(),
        },
    )?;
    // The window opens on the first tick with a frame recorded.
    let started = Instant::now();
    let mut first = loop {
        if let Some(tick) = drain(&mut events)
            .iter()
            .filter_map(|event| Tick::read(event, &plan.output))
            .find(|tick| tick.recording_frames() > 0)
        {
            break tick;
        }
        if started.elapsed() > START_TIMEOUT {
            return Err(CliError::Bench(format!(
                "the recording sent no frame within {}s",
                START_TIMEOUT.as_secs()
            )));
        }
        thread::sleep(Duration::from_millis(50));
    };
    // A capture, media file or page that shows nothing makes the run meaningless.
    if let Some(blank) = wait_for_frames(control, &plan.needs_frames)? {
        return Ok(Err(format!(
            "its source `{blank}` showed no picture within {}s",
            FRAME_TIMEOUT.as_secs()
        )));
    }
    // The views the clients had open as the window opens: only those are gated, so a
    // page opened or reloaded during the run is listed but doesn't fail it (its first
    // "Starting…" is no regression).
    let views_at_start = match query(
        control,
        Query::ProfileGet {
            seconds: Some(MIN_SECONDS),
            top: Some(0),
        },
    ) {
        Ok(QueryResult::ProfileGet { profile }) => profile
            .views
            .into_iter()
            .map(|view| (view.client, view.view))
            .collect(),
        _ => Vec::new(),
    };
    // Waiting for the sources' first pictures took up to FRAME_TIMEOUT: the baseline is
    // the latest tick since, so the window's deltas leave out the sources' start.
    if let Some(latest) = drain(&mut events)
        .iter()
        .filter_map(|event| Tick::read(event, &plan.output))
        .next_back()
    {
        let recording = latest.recording.or_else(|| first.recording.take());
        first = Tick {
            recording,
            ..latest
        };
    }
    let window = Instant::now();
    let length = Duration::from_secs(options.seconds.into());
    let beat = Duration::from_millis(options.switch_ms.max(500).into());
    let mut last = first.clone();
    let mut ticks = 0u64;
    let mut switches = Vec::new();
    let mut next_switch = window + beat;
    let mut target = 1usize;
    let take = |events: &mut EventStream, last: &mut Tick, ticks: &mut u64| {
        for tick in drain(events)
            .iter()
            .filter_map(|event| Tick::read(event, &plan.output))
        {
            // A tick that doesn't list the recording keeps its last stats.
            let recording = tick.recording.or_else(|| last.recording.take());
            *last = Tick {
                drops: tick.drops,
                recording,
            };
            *ticks += 1;
        }
    };
    while window.elapsed() < length {
        take(&mut events, &mut last, &mut ticks);
        if Instant::now() >= next_switch && plan.scenes.len() > 1 {
            let scene = plan.scenes[target % plan.scenes.len()].clone();
            target += 1;
            let mut switched = switch(
                control,
                &scene,
                options,
                dir,
                window,
                (plan.scenario, switches.len()),
            );
            match probe(control, &plan.output) {
                Ok(probe) => switched.probe = Some(probe),
                Err(error) => switched.probe_error = Some(error.to_string()),
            }
            switches.push(switched);
            next_switch += beat;
        }
        thread::sleep(Duration::from_millis(20));
    }
    // One more tick, so the run's last second is in the window.
    let waited = Instant::now();
    let before = ticks;
    while ticks == before && waited.elapsed() < LAST_TICK_TIMEOUT {
        take(&mut events, &mut last, &mut ticks);
        thread::sleep(Duration::from_millis(50));
    }
    let seconds = profile_seconds(window.elapsed());
    let profile = match query(
        control,
        Query::ProfileGet {
            seconds: Some(seconds),
            top: None,
        },
    )? {
        QueryResult::ProfileGet { profile } => *profile,
        _ => ProfileInfo::default(),
    };
    Ok(Ok(Measured {
        first,
        last,
        ticks,
        switches,
        profile,
        views_at_start,
    }))
}

/// The `seconds` of the run's `profile.get`, `elapsed` after the window opened: whole
/// seconds less one. `profile.get` starts at the newest sample at least that old, and the
/// engine samples about once a second, so its start falls inside the window and leaves
/// out the sources' first frames before it, as the window's other counts do. Asking for
/// `--seconds` reached back past the window's start whenever the switches and probes
/// made the run end early in a second, and gated the first upload of a 1080p colour
/// (one ~124 ms frame on a Radeon 780M, #2059).
fn profile_seconds(elapsed: Duration) -> u32 {
    let whole = u32::try_from(elapsed.as_secs()).unwrap_or(u32::MAX);
    whole.saturating_sub(1).clamp(1, MAX_SECONDS)
}

/// The first of `sources` with no picture once [`FRAME_TIMEOUT`] has passed, if any.
fn wait_for_frames(
    control: &dyn Control,
    sources: &[SourceId],
) -> Result<Option<SourceId>, CliError> {
    if sources.is_empty() {
        return Ok(None);
    }
    let started = Instant::now();
    loop {
        let sized: Vec<SourceId> = match query(control, Query::SourceSizes)? {
            QueryResult::SourceSizes { sources } => sources
                .into_iter()
                .filter(|source| source.size.is_some())
                .map(|source| source.source_id)
                .collect(),
            _ => Vec::new(),
        };
        let blank = sources.iter().find(|source| !sized.contains(source));
        match blank {
            None => return Ok(None),
            Some(blank) if started.elapsed() >= FRAME_TIMEOUT => return Ok(Some(blank.clone())),
            Some(_) => thread::sleep(Duration::from_millis(100)),
        }
    }
}

/// Switches to `scene` with the run's transition, keeping its frame sheet as
/// `<scenario>-switch-<n>.png` in `dir`.
fn switch(
    control: &dyn Control,
    scene: &SceneId,
    options: &BenchOptions,
    dir: &Path,
    window: Instant,
    (scenario, n): (Scenario, usize),
) -> Switch {
    let at_ms = u64::try_from(window.elapsed().as_millis()).unwrap_or(u64::MAX);
    let watched = action(
        control,
        Action::SceneSwitchAndWatch {
            scene_id: scene.clone(),
            preset_id: Some(TransitionPresetId::new(options.preset.clone())),
            strip: FrameStrip::new(6, 150),
            via: Vec::new(),
        },
    );
    let saved = watched.and_then(|result| match result {
        Some(ActionResult::SceneSwitchAndWatch { sheet }) => save_sheet(&sheet, dir, scenario, n),
        _ => Err(CliError::Bench("no frame sheet came back".into())),
    });
    match saved {
        Ok(file) => Switch {
            scene: scene.to_string(),
            at_ms,
            sheet: Some(file),
            error: None,
            probe: None,
            probe_error: None,
        },
        Err(error) => Switch {
            scene: scene.to_string(),
            at_ms,
            sheet: None,
            error: Some(error.to_string()),
            probe: None,
            probe_error: None,
        },
    }
}

/// The recording's quality probe (ADR-0145): three frames from its next keyframe on.
fn probe(control: &dyn Control, output: &OutputId) -> Result<QualityProbeInfo, CliError> {
    match query(
        control,
        Query::QualityProbe {
            stream: ProbeStream::Output {
                output_id: output.clone(),
            },
            frames: None,
        },
    )? {
        QueryResult::QualityProbe { probe } => Ok(probe),
        other => Err(CliError::Bench(format!(
            "the engine answered quality.probe with {}",
            other.name()
        ))),
    }
}

/// The worst luma PSNR and SSIM of any frame the switches' probes measured, or the
/// best possible values when none did.
fn worst_probe(switches: &[Switch]) -> (f64, f64) {
    switches
        .iter()
        .filter_map(|switch| switch.probe.as_ref())
        .flat_map(|probe| &probe.frames)
        .fold((f64::from(MAX_PSNR_DB), 1.0), |(psnr, ssim), frame| {
            (
                psnr.min(f64::from(frame.psnr_y.get())),
                ssim.min(f64::from(frame.ssim_y.get())),
            )
        })
}

fn save_sheet(
    sheet: &FrameSheet,
    dir: &Path,
    scenario: Scenario,
    n: usize,
) -> Result<String, CliError> {
    let png = decode_base64(&sheet.png)
        .ok_or_else(|| CliError::Bench("the frame sheet's PNG is not base64".into()))?;
    let file = format!("{}-switch-{n}.png", scenario.name());
    std::fs::write(dir.join(&file), png)?;
    Ok(file)
}

/// Standard base64 with padding, as frame sheets carry their PNG.
fn decode_base64(text: &str) -> Option<Vec<u8>> {
    fn value(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    for chunk in bytes.chunks(4) {
        let pad = chunk.iter().rev().take_while(|&&c| c == b'=').count();
        if pad > 2 {
            return None;
        }
        let mut word = 0u32;
        for &c in &chunk[..4 - pad] {
            word = word << 6 | value(c)?;
        }
        word <<= 6 * pad as u32;
        let decoded = [(word >> 16) as u8, (word >> 8) as u8, word as u8];
        out.extend_from_slice(&decoded[..3 - pad]);
    }
    Some(out)
}

/// The run's verdict against `gates`.
fn judge(scenario: Scenario, measured: Measured, gates: &Gates) -> Run {
    let Measured {
        first,
        last,
        ticks,
        switches,
        profile,
        views_at_start,
    } = measured;
    let drops = delta(&first.drops, &last.drops);
    let recording = recording(first.recording.as_ref(), last.recording.as_ref());
    let budget = f64::from(profile.frame_budget_ms.get());
    let program_fps = if budget > 0.0 { 1000.0 / budget } else { 0.0 };
    let (frames, over) = profile
        .drawers
        .iter()
        .filter(|drawer| drawer.drawer == jstream_control::protocol::Drawer::Program)
        .fold((0u64, 0u64), |(frames, over), drawer| {
            (frames + drawer.frames, over + drawer.over_budget)
        });
    let over_pct = if frames > 0 {
        over as f64 * 100.0 / frames as f64
    } else {
        0.0
    };
    let fps_ratio = if program_fps > 0.0 {
        recording.fps / program_fps
    } else {
        0.0
    };
    let failed = switches.iter().filter(|s| s.sheet.is_none()).count() as u64;
    let failed_probes = switches.iter().filter(|s| s.probe.is_none()).count() as u64;
    let (probe_psnr_y, probe_ssim_y) = worst_probe(&switches);
    let streams = profile
        .streams
        .iter()
        .fold((0u64, 0u64), |(dropped, late), stream| {
            (
                dropped.saturating_add(stream.dropped),
                late.saturating_add(stream.late),
            )
        });
    let mixer = profile.mixer.unwrap_or_default();
    let views = profile
        .views
        .iter()
        .filter(|view| {
            views_at_start
                .iter()
                .any(|(client, label)| *client == view.client && *label == view.view)
        })
        .fold(ViewCounts::default(), |sum, view| ViewCounts {
            received: sum.received.saturating_add(view.counts.received),
            shown: sum.shown.saturating_add(view.counts.shown),
            skipped: sum.skipped.saturating_add(view.counts.skipped),
            decode_errors: sum.decode_errors.saturating_add(view.counts.decode_errors),
            placeholders: sum.placeholders.saturating_add(view.counts.placeholders),
            blanks: sum.blanks.saturating_add(view.counts.blanks),
            reopens: sum.reopens.saturating_add(view.counts.reopens),
        });
    let count = |n: u64| n as f64;
    let checks = vec![
        Check::at_most(
            "capture_frames",
            count(drops.capture_frames),
            count(gates.capture_frames),
        ),
        Check::at_most(
            "audio_frames",
            count(drops.audio_frames),
            count(gates.audio_frames),
        ),
        Check::at_most(
            "render_ticks",
            count(drops.render_ticks),
            count(gates.render_ticks),
        ),
        Check::at_most(
            "encode_frames",
            count(drops.encode_frames),
            count(gates.encode_frames),
        ),
        Check::at_most(
            "encode_blocks",
            count(drops.encode_blocks),
            count(gates.encode_blocks),
        ),
        Check::at_most(
            "output_packets",
            count(drops.output_packets),
            count(gates.output_packets),
        ),
        Check::at_most(
            "recording_dropped_frames",
            count(recording.dropped_frames),
            count(gates.recording_dropped_frames),
        ),
        Check::at_most(
            "recording_dropped_packets",
            count(recording.dropped_packets),
            count(gates.recording_dropped_packets),
        ),
        Check::at_least("fps_ratio", fps_ratio, gates.min_fps_ratio),
        Check::at_most("over_budget_pct", over_pct, gates.max_over_budget_pct),
        Check::at_most(
            "failed_switches",
            count(failed),
            count(gates.failed_switches),
        ),
        Check::at_most(
            "stream_dropped_frames",
            count(streams.0),
            count(gates.stream_dropped_frames),
        ),
        Check::at_most(
            "stream_late_frames",
            count(streams.1),
            count(gates.stream_late_frames),
        ),
        Check::at_most(
            "mixer_late_blocks",
            count(mixer.late_blocks),
            count(gates.mixer_late_blocks),
        ),
        Check::at_most(
            "mixer_skipped_frames",
            count(mixer.skipped_frames),
            count(gates.mixer_skipped_frames),
        ),
        Check::at_most(
            "mixer_underrun_frames",
            count(mixer.underrun_frames),
            count(gates.mixer_underrun_frames),
        ),
        Check::at_most(
            "mixer_dropped_frames",
            count(mixer.dropped_frames),
            count(gates.mixer_dropped_frames),
        ),
        // A client that reports no view (a CLI, an MCP agent) passes these vacuously;
        // the summary says so.
        Check::at_most(
            "view_placeholders",
            count(views.placeholders),
            count(gates.view_placeholders),
        ),
        Check::at_most("view_blanks", count(views.blanks), count(gates.view_blanks)),
        Check::at_most(
            "view_skipped",
            count(views.skipped),
            count(gates.view_skipped),
        ),
        Check::at_most(
            "view_decode_errors",
            count(views.decode_errors),
            count(gates.view_decode_errors),
        ),
        Check::at_most(
            "failed_probes",
            count(failed_probes),
            count(gates.failed_probes),
        ),
        Check::at_least("probe_psnr_y", probe_psnr_y, gates.min_probe_psnr_y),
        Check::at_least("probe_ssim_y", probe_ssim_y, gates.min_probe_ssim_y),
    ];
    let views_opened_during = profile
        .views
        .iter()
        .map(|view| (view.client.clone(), view.view.clone()))
        .filter(|key| !views_at_start.contains(key))
        .collect();
    let pass = checks.iter().all(|check| check.pass);
    Run {
        scenario,
        ticks,
        program_fps,
        drops,
        recording,
        switches,
        profile,
        views_opened_during,
        checks,
        pass,
    }
}

/// `last` less `first`, field by field.
fn delta(first: &DropCounts, last: &DropCounts) -> DropCounts {
    DropCounts {
        capture_frames: last.capture_frames.saturating_sub(first.capture_frames),
        audio_frames: last.audio_frames.saturating_sub(first.audio_frames),
        render_ticks: last.render_ticks.saturating_sub(first.render_ticks),
        encode_frames: last.encode_frames.saturating_sub(first.encode_frames),
        encode_blocks: last.encode_blocks.saturating_sub(first.encode_blocks),
        output_packets: last.output_packets.saturating_sub(first.output_packets),
    }
}

/// The recording over the window, from its first and last stats.
fn recording(first: Option<&OutputStatsInfo>, last: Option<&OutputStatsInfo>) -> Recording {
    let (Some(first), Some(last)) = (first, last) else {
        return Recording::default();
    };
    let frames = last.frames.saturating_sub(first.frames);
    let ms = last.uptime_ms.saturating_sub(first.uptime_ms);
    let bytes = last.bytes.saturating_sub(first.bytes);
    let (fps, kbps) = if ms > 0 {
        (
            frames as f64 * 1000.0 / ms as f64,
            bytes as f64 * 8.0 / ms as f64,
        )
    } else {
        (0.0, 0.0)
    };
    Recording {
        frames,
        ms,
        fps,
        // Run totals: the run started with the recording, so they are the window's.
        dropped_frames: last.dropped_frames,
        dropped_packets: last.dropped_packets,
        kbps,
    }
}

/// The Markdown pass or fail summary.
pub fn summary(report: &Report) -> String {
    let mut text = String::new();
    let verdict = if report.pass { "PASS" } else { "FAIL" };
    let _ = writeln!(text, "# jstream bench: {verdict}\n");
    for run in &report.runs {
        let _ = writeln!(
            text,
            "## {} ({})\n\nRecording {:.1} fps of the program's {:.1}, {:.0} kbit/s over {:.1}s and {} stats ticks; {} switches.\n",
            run.scenario.name(),
            if run.pass { "pass" } else { "fail" },
            run.recording.fps,
            run.program_fps,
            run.recording.kbps,
            run.recording.ms as f64 / 1000.0,
            run.ticks,
            run.switches.len(),
        );
        if run.profile.views.is_empty() {
            let _ = writeln!(
                text,
                "No client reported a view, so the view gates pass without a picture shown.\n"
            );
        } else {
            for view in &run.profile.views {
                let c = &view.counts;
                let _ = writeln!(
                    text,
                    "View `{}` of `{}`: {} frames received, {} shown, {} skipped, {} placeholders, {} reopens.",
                    view.view,
                    view.client,
                    c.received,
                    c.shown,
                    c.skipped,
                    c.placeholders,
                    c.reopens,
                );
                if run
                    .views_opened_during
                    .iter()
                    .any(|(client, label)| *client == view.client && *label == view.view)
                {
                    text.push_str("It opened during the run, so its gates don't apply.\n");
                }
            }
            text.push('\n');
        }
        let _ = writeln!(text, "| Gate | Measured | Limit | |\n|---|---|---|---|");
        for check in &run.checks {
            let _ = writeln!(
                text,
                "| {} | {} | {} {} | {} |",
                check.name,
                number(check.value),
                if check.at_least { ">=" } else { "<=" },
                number(check.limit),
                if check.pass { "pass" } else { "**fail**" },
            );
        }
        for (n, switch) in run.switches.iter().enumerate() {
            if let Some(error) = &switch.error {
                let _ = writeln!(
                    text,
                    "\nSwitch {n} to `{}`: no frame sheet ({error}).",
                    switch.scene
                );
            }
            if let Some(error) = &switch.probe_error {
                let _ = writeln!(
                    text,
                    "\nSwitch {n} to `{}`: no quality probe ({error}).",
                    switch.scene
                );
            }
        }
        text.push('\n');
    }
    for skipped in &report.skipped {
        let _ = writeln!(
            text,
            "## {} (skipped)\n\n{}.\n",
            skipped.scenario.name(),
            skipped.reason
        );
    }
    text
}

fn number(value: f64) -> String {
    if value.fract() == 0.0 && value.abs() < 1e15 {
        format!("{value:.0}")
    } else {
        format!("{value:.3}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_control::protocol::{DrawerProfile, Finite32, OutputHealth};

    /// #2059: the profile's window stays inside the measured one. A 20 s run that ended
    /// 20.7 s after its window opened asked for 20 s, so the engine's sample from before
    /// the window (with the scene's first frame) was the base; 19 s keeps it out.
    #[test]
    fn the_profile_window_starts_inside_the_run() {
        let at = |ms| profile_seconds(Duration::from_millis(ms));
        assert_eq!(at(20_700), 19);
        assert_eq!(at(20_000), 19);
        assert_eq!(at(25_900), 24);
        assert_eq!(at(1_500), 1, "at least one second");
        assert_eq!(at(0), 1);
        assert_eq!(at(3_600_000), MAX_SECONDS, "at most the engine's longest");
    }

    fn stats(frames: u64, uptime_ms: u64, bytes: u64, dropped: u64) -> OutputStatsInfo {
        OutputStatsInfo {
            output_id: OutputId::new("rec"),
            uptime_ms,
            bytes,
            frames,
            kbps: 0,
            dropped_frames: dropped,
            dropped_packets: 0,
            health: OutputHealth::Good,
        }
    }

    fn profile(budget_ms: f32, frames: u64, over: u64) -> ProfileInfo {
        let drawer: DrawerProfile = serde_json::from_value(json!({
            "drawer": "program",
            "frames": frames,
            "over_budget": over,
        }))
        .expect("a drawer");
        ProfileInfo {
            frame_budget_ms: Finite32::new(budget_ms).expect("finite"),
            drawers: vec![drawer],
            ..ProfileInfo::default()
        }
    }

    fn measured(first: Tick, last: Tick, profile: ProfileInfo) -> Measured {
        Measured {
            first,
            last,
            ticks: 10,
            switches: vec![Switch {
                scene: "a".into(),
                at_ms: 4000,
                sheet: Some("basic-switch-0.png".into()),
                error: None,
                probe: Some(probed(&[(42.0, 0.99), (41.0, 0.985)])),
                probe_error: None,
            }],
            profile,
            views_at_start: vec![("jstream-ui".into(), "canvas".into())],
        }
    }

    /// A probe whose frames have these luma PSNRs and SSIMs.
    fn probed(frames: &[(f32, f32)]) -> QualityProbeInfo {
        let finite = |v: f32| Finite32::new(v).expect("finite");
        QualityProbeInfo {
            frames: frames
                .iter()
                .map(
                    |&(psnr_y, ssim_y)| jstream_control::protocol::FrameQuality {
                        psnr_y: finite(psnr_y),
                        psnr: finite(psnr_y),
                        ssim_y: finite(ssim_y),
                        ..Default::default()
                    },
                )
                .collect(),
            ..QualityProbeInfo::default()
        }
    }

    /// ADR-0145: the worst probed frame is gated, and a switch without a probe fails
    /// its own gate.
    #[test]
    fn a_blurry_probe_or_a_missing_one_fails() {
        let tick = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(0, 0, 0, 0)),
        };
        let last = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(600, 10_000, 1, 0)),
        };
        let mut run = measured(tick, last, profile(1000.0 / 60.0, 600, 0));
        run.switches[0].probe = Some(probed(&[(44.0, 0.99), (31.5, 0.93)]));
        let mut missing = run.switches[0].clone();
        missing.probe = None;
        missing.probe_error = Some("no decoder".into());
        run.switches.push(missing);
        let judged = judge(Scenario::Basic, run, &Gates::default());
        let failed: Vec<_> = judged
            .checks
            .iter()
            .filter(|check| !check.pass)
            .map(|check| (check.name, check.value))
            .collect();
        assert_eq!(
            failed,
            [
                ("failed_probes", 1.0),
                ("probe_psnr_y", 31.5),
                ("probe_ssim_y", f64::from(0.93f32))
            ]
        );
        let text = summary(&Report {
            cli: "test",
            gates: Gates::default(),
            runs: vec![judged],
            skipped: Vec::new(),
            pass: false,
        });
        assert!(text.contains("no quality probe (no decoder)"), "{text}");
    }

    #[test]
    fn a_clean_run_at_the_programs_rate_passes() {
        let first = Tick {
            drops: DropCounts {
                capture_frames: 4,
                ..DropCounts::default()
            },
            recording: Some(stats(10, 1_000, 1_000, 0)),
        };
        let last = Tick {
            drops: DropCounts {
                capture_frames: 4,
                ..DropCounts::default()
            },
            recording: Some(stats(10 + 600, 11_000, 1_000 + 10_000_000, 0)),
        };
        let run = judge(
            Scenario::Basic,
            measured(first, last, profile(1000.0 / 60.0, 600, 0)),
            &Gates::default(),
        );
        assert!(run.pass, "{:?}", run.checks);
        assert!((run.recording.fps - 60.0).abs() < 1e-9);
        assert!((run.recording.kbps - 8000.0).abs() < 1e-9);
        // Drops before the window don't count.
        assert_eq!(run.drops.capture_frames, 0);
    }

    #[test]
    fn a_drop_a_slow_recording_or_a_frame_over_budget_fails() {
        let first = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(0, 0, 0, 0)),
        };
        let last = Tick {
            drops: DropCounts {
                render_ticks: 2,
                ..DropCounts::default()
            },
            recording: Some(stats(500, 10_000, 1, 3)),
        };
        let run = judge(
            Scenario::Layered,
            measured(first, last, profile(1000.0 / 60.0, 600, 6)),
            &Gates::default(),
        );
        let failed: Vec<_> = run
            .checks
            .iter()
            .filter(|check| !check.pass)
            .map(|check| check.name)
            .collect();
        assert_eq!(
            failed,
            [
                "render_ticks",
                "recording_dropped_frames",
                "fps_ratio",
                "over_budget_pct"
            ]
        );
        assert!(!run.pass);
        let text = summary(&Report {
            cli: "test",
            gates: Gates::default(),
            runs: vec![run],
            skipped: Vec::new(),
            pass: false,
        });
        assert!(text.starts_with("# jstream bench: FAIL"), "{text}");
        assert!(
            text.contains("| render_ticks | 2 | <= 0 | **fail** |"),
            "{text}"
        );
    }

    /// ADR-0132: a stream's late frame, a late mixer block and a view's placeholder fail
    /// the run like a drop does, and the summary lists the views.
    #[test]
    fn a_late_stream_a_late_block_or_a_placeholder_fails() {
        let tick = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(0, 0, 0, 0)),
        };
        let last = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(600, 10_000, 1, 0)),
        };
        let mut info = profile(1000.0 / 60.0, 600, 0);
        info.streams = vec![
            serde_json::from_value(json!({
                "stream": {"type": "preview", "channel": 1},
                "late": 2,
            }))
            .expect("a stream"),
        ];
        info.mixer = Some(jstream_control::protocol::MixerProfile {
            late_blocks: 1,
            ..Default::default()
        });
        info.views = vec![
            serde_json::from_value(json!({
                "client": "jstream-ui",
                "view": "canvas",
                "counts": {"received": 600, "shown": 600, "placeholders": 1, "reopens": 2},
            }))
            .expect("a view"),
        ];
        let run = judge(
            Scenario::Basic,
            measured(tick, last, info),
            &Gates::default(),
        );
        let failed: Vec<_> = run
            .checks
            .iter()
            .filter(|check| !check.pass)
            .map(|check| check.name)
            .collect();
        assert_eq!(
            failed,
            [
                "stream_late_frames",
                "mixer_late_blocks",
                "view_placeholders"
            ]
        );
        let text = summary(&Report {
            cli: "test",
            gates: Gates::default(),
            runs: vec![run],
            skipped: Vec::new(),
            pass: false,
        });
        assert!(
            text.contains("View `canvas` of `jstream-ui`: 600 frames received"),
            "{text}"
        );
    }

    /// Review N1 on #1336: a view a client opened during the run is listed but not
    /// gated, so its first "Starting…" doesn't fail the bench.
    #[test]
    fn a_view_opened_during_the_run_is_listed_not_gated() {
        let tick = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(0, 0, 0, 0)),
        };
        let last = Tick {
            drops: DropCounts::default(),
            recording: Some(stats(600, 10_000, 1, 0)),
        };
        let mut info = profile(1000.0 / 60.0, 600, 0);
        info.views = vec![
            serde_json::from_value(json!({
                "client": "jstream-ui",
                "view": "projector#3:program",
                "counts": {"received": 20, "shown": 20, "placeholders": 1},
            }))
            .expect("a view"),
        ];
        let run = judge(
            Scenario::Basic,
            measured(tick, last, info),
            &Gates::default(),
        );
        assert!(run.pass, "{:?}", run.checks);
        assert_eq!(
            run.views_opened_during,
            [("jstream-ui".to_owned(), "projector#3:program".to_owned())]
        );
        let text = summary(&Report {
            cli: "test",
            gates: Gates::default(),
            runs: vec![run],
            skipped: Vec::new(),
            pass: true,
        });
        assert!(text.contains("It opened during the run"), "{text}");
    }

    #[test]
    fn a_gates_file_overrides_only_what_it_names() {
        let gates: Gates =
            serde_json::from_str(r#"{"min_fps_ratio": 0.9, "render_ticks": 3}"#).expect("gates");
        assert_eq!(gates.render_ticks, 3);
        assert!((gates.min_fps_ratio - 0.9).abs() < 1e-12);
        assert_eq!(gates.encode_frames, 0);
        assert!(serde_json::from_str::<Gates>(r#"{"renderticks": 3}"#).is_err());
    }

    /// Emits a `stats.tick` every 100 ms for `output`, its frames at 60 a second, until
    /// `stop`.
    fn ticking(
        engine: &jstream_control::MockEngine,
        output: OutputId,
        stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> thread::JoinHandle<()> {
        let engine = engine.clone();
        thread::spawn(move || {
            let mut n = 0u64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                n += 1;
                let mut recording = stats(n * 6, n * 100, n * 1000, 0);
                recording.output_id = output.clone();
                engine.emit(Event::StatsTick {
                    seq: n,
                    drops: DropCounts::default(),
                    load: None,
                    chains: None,
                    outputs: vec![recording],
                });
                thread::sleep(Duration::from_millis(100));
            }
        })
    }

    fn leftovers(control: &dyn Control) -> Vec<String> {
        let state = serde_json::to_value(query(control, Query::StateGet).expect("state"))
            .expect("json")
            .to_string();
        state
            .match_indices("bench_")
            .map(|(at, _)| state[at..].chars().take(40).collect())
            .collect()
    }

    fn options(dir: &Path) -> BenchOptions {
        BenchOptions {
            scenarios: Scenario::ALL.to_vec(),
            seconds: 1,
            switch_ms: 500,
            preset: DEFAULT_PRESET.into(),
            out: dir.display().to_string(),
            gates: None,
            media: None,
        }
    }

    fn inputs() -> Inputs {
        Inputs {
            media: Some("/clips/loop.mp4".into()),
            page: PathBuf::from("/out/bench-page.html"),
        }
    }

    #[test]
    fn a_mock_run_builds_records_switches_reports_and_cleans_up() {
        let engine = jstream_control::MockEngine::new();
        let control = engine.connect();
        block_on(control.hello(jstream_control::protocol::Hello {
            protocol: jstream_control::protocol::PROTOCOL_VERSION,
            client_name: "bench-test".into(),
        }))
        .expect("hello");
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let tickers: Vec<_> = Scenario::ALL
            .into_iter()
            .map(|scenario| {
                ticking(
                    &engine,
                    Plan::new(scenario, FALLBACK_CANVAS, &inputs())
                        .expect("a plan")
                        .output,
                    stop.clone(),
                )
            })
            .collect();
        let dir = std::env::temp_dir().join(format!("jstream-bench-test-{}", std::process::id()));
        let mut out = Vec::new();
        let pass = run(&control, &options(&dir), &mut out);
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for ticker in tickers {
            ticker.join().expect("ticker");
        }
        let out = String::from_utf8(out).expect("utf-8");
        // The mock has no profile (so no frame budget) and no frame sheets.
        assert!(!pass.expect("the bench ran"), "{out}");
        assert!(out.contains("## basic (fail)"), "{out}");
        assert!(out.contains("## layered (fail)"), "{out}");
        assert!(out.contains("## small_2d (fail)"), "{out}");
        // The mock lists no kinds, so what needs one is skipped.
        assert!(
            out.contains("## media (skipped)\n\nthe engine's source kinds couldn't be read."),
            "{out}"
        );
        assert!(out.contains("## browser (skipped)"), "{out}");
        // The captures run only when named.
        assert!(!out.contains("webcam") && !out.contains("display"), "{out}");
        assert!(out.contains("| encode_frames | 0 | <= 0 | pass |"), "{out}");
        assert!(out.contains("| failed_switches |"), "{out}");
        let report: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("report.json")).expect("report.json"),
        )
        .expect("a JSON report");
        assert_eq!(report["runs"].as_array().map(Vec::len), Some(3));
        assert_eq!(report["skipped"].as_array().map(Vec::len), Some(2));
        assert!(
            report["runs"][0]["recording"]["frames"].as_u64() > Some(0),
            "{report}"
        );
        assert!(dir.join("summary.md").exists());
        assert_eq!(leftovers(&control), Vec::<String>::new());
        // The mock refuses transition.create, and the run goes on without it.
        assert_eq!(presets(&control), ["cut"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn presets(control: &dyn Control) -> Vec<String> {
        let state =
            serde_json::to_value(query(control, Query::StateGet).expect("state")).expect("json");
        state["transitions"]["presets"]
            .as_array()
            .expect("presets")
            .iter()
            .map(|p| p["preset_id"].as_str().expect("an ID").to_owned())
            .collect()
    }

    #[test]
    fn a_new_collection_gets_the_default_fade_for_the_run_only() {
        // A new collection has only `cut`, so every switch with `fade` was not_found on
        // the alpha.6 Windows release pass.
        let new = engine_state(&jstream_control::protocol::TransitionsInfo::default());
        let Some(Edit::TransitionCreate {
            preset_id, kind, ..
        }) = preset_to_add(&new, DEFAULT_PRESET)
        else {
            panic!("the default preset is added");
        };
        assert_eq!(kind, "fade");
        assert!(preset_id.as_str().starts_with("bench_fade_"), "{preset_id}");
        // A preset the caller named is theirs to have.
        assert!(preset_to_add(&new, "wipe").is_none());
        // Already there: nothing added, so nothing for the run to remove.
        let with_fade = json!({ "transitions": { "presets": [
            { "preset_id": "cut" }, { "preset_id": "fade" }
        ] } });
        assert!(preset_to_add(&with_fade, DEFAULT_PRESET).is_none());
    }

    fn engine_state(transitions: &jstream_control::protocol::TransitionsInfo) -> Value {
        json!({ "transitions": transitions })
    }

    #[test]
    fn a_recording_that_never_starts_fails_the_run_and_still_cleans_up() {
        let engine = jstream_control::MockEngine::new();
        let control = engine.connect();
        block_on(control.hello(jstream_control::protocol::Hello {
            protocol: jstream_control::protocol::PROTOCOL_VERSION,
            client_name: "bench-test".into(),
        }))
        .expect("hello");
        let dir = std::env::temp_dir().join(format!("jstream-bench-idle-{}", std::process::id()));
        let mut options = options(&dir);
        options.scenarios = vec![Scenario::Layered];
        let error = run(&control, &options, &mut Vec::new()).expect_err("no stats ticks");
        assert!(error.to_string().contains("no frame"), "{error}");
        assert_eq!(error.exit_code(), crate::exit::BENCH_FAILED);
        assert_eq!(leftovers(&control), Vec::<String>::new());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn base64_decodes_with_and_without_padding() {
        assert_eq!(decode_base64("aGVsbG8=").as_deref(), Some(&b"hello"[..]));
        assert_eq!(decode_base64("aGk=").as_deref(), Some(&b"hi"[..]));
        assert_eq!(decode_base64("YWJj").as_deref(), Some(&b"abc"[..]));
        assert_eq!(decode_base64(""), Some(Vec::new()));
        assert_eq!(decode_base64("abc"), None);
        assert_eq!(decode_base64("a*c="), None);
    }

    #[test]
    fn each_scenario_names_its_scenes_sources_and_items_under_its_own_prefix() {
        for scenario in Scenario::EVERY {
            let plan = Plan::new(scenario, (1920, 1080), &inputs()).expect("a plan");
            assert_eq!(
                plan.scenes.len(),
                2,
                "{scenario:?} switches between two scenes"
            );
            for edit in &plan.edits {
                let id = match edit {
                    Edit::SceneCreate { scene_id, .. } => scene_id.to_string(),
                    Edit::SourceCreate { source_id, .. } => source_id.to_string(),
                    Edit::ItemAdd {
                        item_id, geometry, ..
                    } => {
                        assert!(geometry.is_some(), "every item is placed");
                        item_id.to_string()
                    }
                    other => panic!("unexpected {other:?}"),
                };
                assert!(id.starts_with(&plan.prefix), "{id}");
            }
        }
        assert_eq!(Scenario::parse("all"), Some(Scenario::ALL.to_vec()));
        assert!(!Scenario::ALL.contains(&Scenario::Display));
        assert!(!Scenario::ALL.contains(&Scenario::Webcam));
        assert_eq!(
            Scenario::parse("webcam,all,basic").map(|s| s.len()),
            Some(6),
            "named captures join `all`, each once"
        );
        assert_eq!(Scenario::parse("basic,tv"), None);
        assert_eq!(Scenario::parse("layered"), Some(vec![Scenario::Layered]));
        assert_eq!(Scenario::parse("small_2d"), Some(vec![Scenario::Small2d]));
        assert_eq!(Scenario::parse("tv"), None);
        // Only `media` needs an input, and says so without one.
        let none = Inputs {
            media: None,
            page: PathBuf::from("/out/bench-page.html"),
        };
        assert_eq!(
            Plan::new(Scenario::Media, (1920, 1080), &none).err(),
            Some("no `--media <file>` to loop".to_owned())
        );
    }
}
