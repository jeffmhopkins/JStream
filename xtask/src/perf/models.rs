//! `cargo xtask perf3d`: the 3D benchmark. It builds the daemon with its heap counters
//! (`heap-stats`) and the CLI, starts the daemon as `cargo xtask perf` does, records the
//! program, and builds one generated 3D scene: a floor, a sky that lights it, a key light
//! that casts shadows, a reflection probe, a `floor_reflection` filter and 10 to 50
//! built-in models, every other one a mirror-like metal that reflects the scene and the
//! rest matte ones that don't, under a camera that sways so every frame draws every
//! model. Then it measures the scene through the rendering switches in turn (every 3D
//! extra off at each anti-aliasing count, every extra on with all the models and with a
//! few, and the extras off again), reading `profile.get` for the program's CPU and GPU
//! frame time, the heap counters for what each frame allocates and what stays
//! allocated, the daemon's resident memory and the latest `gpu memory` log line. With
//! `--check` it judges the run against a baseline: times with a wide tolerance and
//! relative to the run's own extras-off row, allocations with a narrow one, and memory
//! that turning the extras off didn't give back.
//!
//! Docs: xtask/perf/README.md#models

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value, json};

use super::client::{self, Daemon, Mcp};
use super::{BASE, RECORDING, Run};

const USAGE: &str = "usage: cargo xtask perf3d [--models <10-50>] [--seconds <n>] [--settle <n>] \
[--release-wait <n>] [--canvas <w>x<h>] [--openh264 <library>] [--out <dir>] \
[--check [--baseline <file>]] [--write-baseline <file>] [--each-extra] [--still] \
[--post-aa <off|fxaa|temporal>] [--lone] [--rigged | --tubes] [--no-build] [--debug]";

/// The models the scene holds unless `--models` says otherwise.
const DEFAULT_MODELS: u32 = 24;
/// The canvas unless `--canvas` names one: small, so lavapipe draws every state at a
/// few frames a second or more.
const DEFAULT_CANVAS: (u32, u32) = (640, 360);
/// The models a `few` state leaves shown; the per-model cost is the difference over
/// the rest.
const FEW: u32 = 8;
/// The scene's ID, and the prefix of everything it makes.
const SCENE: &str = "perf3d";
/// The heap counters' file, in the run folder (`JSTREAM_HEAP_STATS`).
const HEAP_FILE: &str = "heap.json";
/// The baseline `--check` reads unless `--baseline` names another.
const BASELINE: &str = "xtask/perf/models/baseline-lavapipe.toml";
/// How long the first state with the extras on waits before its settle: on software
/// rendering their first frames, which make their pipelines, take seconds.
const WARM_WAIT: Duration = Duration::from_secs(10);
/// The fewest frames a state must draw in its window: fewer, and it stopped drawing.
const MIN_FRAMES: f64 = 3.0;

/// What `perf3d` was asked to do.
struct Options {
    models: u32,
    seconds: u32,
    settle: u32,
    release_wait: u32,
    canvas: (u32, u32),
    openh264: Option<PathBuf>,
    out: Option<PathBuf>,
    check: bool,
    baseline: Option<PathBuf>,
    write_baseline: Option<PathBuf>,
    build: bool,
    release: bool,
    each_extra: bool,
    /// The camera holds still instead of swaying, so a frame changes nothing the last
    /// one drew: what a scene that keeps its draw would save.
    still: bool,
    /// The post anti-aliasing every state draws with (`model_post_antialiasing`).
    post_aa: &'static str,
    /// One model alone in the scene, with no floor or floor reflection: what a scene
    /// whose only model keeps a layer of its own costs.
    lone: bool,
    /// Every model is the generated tube ([`super::rigged`]) in place of a built-in
    /// shape: rigged and morphed, playing its clip (`Some(true)`, `--rigged`), or the
    /// same mesh standing still with neither (`Some(false)`, `--tubes`), so the two
    /// runs' difference is what skinning and morphing in every pass cost (#1986).
    rigged: Option<bool>,
}

fn parse(args: &[String]) -> Result<Options> {
    let mut o = Options {
        models: DEFAULT_MODELS,
        seconds: 6,
        settle: 4,
        release_wait: 12,
        canvas: DEFAULT_CANVAS,
        openh264: None,
        out: None,
        check: false,
        baseline: None,
        write_baseline: None,
        build: true,
        release: true,
        each_extra: false,
        still: false,
        post_aa: "off",
        lone: false,
        rigged: None,
    };
    let mut rest = args.iter();
    while let Some(arg) = rest.next() {
        let mut value = || {
            rest.next()
                .cloned()
                .with_context(|| format!("{arg} needs a value\n{USAGE}"))
        };
        let seconds = |v: String, what: &str| -> Result<u32> {
            v.parse()
                .ok()
                .filter(|s| (1..=60).contains(s))
                .with_context(|| format!("{what} is 1 to 60 seconds"))
        };
        match arg.as_str() {
            "--models" => {
                o.models = value()?
                    .parse()
                    .ok()
                    .filter(|n| (10..=50).contains(n))
                    .context("--models is 10 to 50")?;
            }
            "--seconds" => o.seconds = seconds(value()?, "--seconds")?,
            "--settle" => o.settle = seconds(value()?, "--settle")?,
            "--release-wait" => o.release_wait = seconds(value()?, "--release-wait")?,
            "--canvas" => {
                let v = value()?;
                o.canvas = v
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .filter(|&(w, h): &(u32, u32)| w >= 64 && h >= 64)
                    .with_context(|| format!("--canvas is <width>x<height>, not `{v}`"))?;
            }
            "--openh264" => o.openh264 = Some(value()?.into()),
            "--out" => o.out = Some(value()?.into()),
            "--check" => o.check = true,
            "--baseline" => o.baseline = Some(value()?.into()),
            "--write-baseline" => o.write_baseline = Some(value()?.into()),
            "--no-build" => o.build = false,
            "--debug" => o.release = false,
            "--each-extra" => o.each_extra = true,
            "--still" => o.still = true,
            "--lone" => o.lone = true,
            "--rigged" => o.rigged = Some(true),
            "--tubes" => o.rigged = Some(false),
            "--post-aa" => {
                let v = value()?;
                o.post_aa = ["off", "fxaa", "temporal"]
                    .into_iter()
                    .find(|post| *post == v)
                    .with_context(|| format!("--post-aa is off, fxaa or temporal, not `{v}`"))?;
            }
            _ => bail!("unknown argument `{arg}`\n{USAGE}"),
        }
    }
    if (o.still || o.lone || o.rigged.is_some() || o.post_aa != "off")
        && (o.check || o.write_baseline.is_some())
    {
        bail!(
            "--still, --lone, --rigged, --tubes and --post-aa measure a scene no baseline has\n{USAGE}"
        );
    }
    if o.each_extra && (o.check || o.write_baseline.is_some()) {
        bail!("--each-extra measures states no baseline has\n{USAGE}");
    }
    if o.baseline.is_some() && !o.check {
        bail!("--baseline needs --check\n{USAGE}");
    }
    if o.lone {
        o.models = 1;
    }
    Ok(o)
}

/// One state the scene is measured in: which rendering switches are on, how many
/// samples a model's pixel takes, and whether only [`FEW`] models show.
struct State {
    name: &'static str,
    about: &'static str,
    /// Which of the extras are on: [`SHADOWS`], [`FLOOR`], [`PROBE`] and [`SSR`], or
    /// [`ALL`] of them.
    extras: u8,
    samples: u32,
    few: bool,
    /// Waits `--release-wait` first, so what the compositor keeps for itself and lets
    /// go once idle has gone.
    after: bool,
    /// Waits [`WARM_WAIT`] first: the extras' first frames make their pipelines and
    /// targets, which a window must not average in.
    warm: bool,
}

/// Shadows, in [`State::extras`].
const SHADOWS: u8 = 1;
/// Floor reflections.
const FLOOR: u8 = 2;
/// Reflection probes.
const PROBE: u8 = 4;
/// Screen-space reflections.
const SSR: u8 = 8;
/// Every extra.
const ALL: u8 = SHADOWS | FLOOR | PROBE | SSR;

/// The states `--each-extra` measures instead of [`STATES`]: 4x anti-aliasing with the
/// extras off, each extra on by itself, and all of them, so each extra's cost reads as
/// its row's GPU time less `aa4`'s. No baseline judges them.
const EACH_EXTRA: [State; 6] = [
    State {
        name: "aa4",
        about: "extras off, 4x anti-aliasing",
        extras: 0,
        samples: 4,
        few: false,
        after: false,
        warm: false,
    },
    State {
        name: "shadows",
        about: "shadows alone, 4x anti-aliasing",
        extras: SHADOWS,
        samples: 4,
        few: false,
        after: false,
        warm: true,
    },
    State {
        name: "floor",
        about: "floor reflection alone, 4x anti-aliasing",
        extras: FLOOR,
        samples: 4,
        few: false,
        after: false,
        warm: true,
    },
    State {
        name: "probe",
        about: "reflection probe alone, 4x anti-aliasing",
        extras: PROBE,
        samples: 4,
        few: false,
        after: false,
        warm: true,
    },
    State {
        name: "ssr",
        about: "screen-space reflections alone, 4x anti-aliasing",
        extras: SSR,
        samples: 4,
        few: false,
        after: false,
        warm: true,
    },
    State {
        name: "full",
        about: "shadows, floor reflection, probe and SSR on, 4x anti-aliasing",
        extras: ALL,
        samples: 4,
        few: false,
        after: false,
        warm: true,
    },
];

/// The states, measured in this order. Memory the extras held and didn't give back
/// shows as growth from `bare` to `bare_after`; memory each cycle of them leaks, as
/// growth again from `bare_after` to `bare_again`, while what an allocator keeps once
/// does not grow there.
const STATES: [State; 9] = [
    State {
        name: "bare",
        about: "every 3D extra off, no anti-aliasing",
        extras: 0,
        samples: 1,
        few: false,
        after: false,
        warm: false,
    },
    State {
        name: "aa2",
        about: "extras off, 2x anti-aliasing",
        extras: 0,
        samples: 2,
        few: false,
        after: false,
        warm: false,
    },
    State {
        name: "aa4",
        about: "extras off, 4x anti-aliasing (the default)",
        extras: 0,
        samples: 4,
        few: false,
        after: false,
        warm: false,
    },
    State {
        name: "aa8",
        about: "extras off, 8x anti-aliasing (or the most the GPU draws)",
        extras: 0,
        samples: 8,
        few: false,
        after: false,
        warm: false,
    },
    State {
        name: "full",
        about: "shadows, floor reflection, probe and SSR on, 4x anti-aliasing",
        extras: ALL,
        samples: 4,
        few: false,
        after: false,
        warm: true,
    },
    State {
        name: "full_few",
        about: "as full, with only 8 models shown",
        extras: ALL,
        samples: 4,
        few: true,
        after: false,
        warm: false,
    },
    State {
        name: "bare_after",
        about: "as bare again, after the release wait",
        extras: 0,
        samples: 1,
        few: false,
        after: true,
        warm: false,
    },
    State {
        name: "full_again",
        about: "as full again: a second cycle of the extras",
        extras: ALL,
        samples: 4,
        few: false,
        after: false,
        warm: false,
    },
    State {
        name: "bare_again",
        about: "as bare_after, after the second cycle",
        extras: 0,
        samples: 1,
        few: false,
        after: true,
        warm: false,
    },
];

/// The `studio.set_rendering` call for `state`. Models are always drawn whole
/// (`model_resolution` 100), so the engine never lowers their size and the states
/// compare like with like.
fn rendering(state: &State, post_aa: &str) -> Value {
    json!({
        "type": "studio.set_rendering",
        "shadows": state.extras & SHADOWS != 0,
        "floor_reflections": state.extras & FLOOR != 0,
        "reflection_probes": state.extras & PROBE != 0,
        "screen_space_reflections": state.extras & SSR != 0,
        "screen_space_steps": 16,
        "model_antialiasing": state.samples,
        "model_resolution": 100,
        "model_post_antialiasing": post_aa,
    })
}

/// The model `i`'s item.
fn model_item(i: u32) -> String {
    format!("{SCENE}_mi{i}")
}

/// The scene's edits: a camera over a floor, a sky that lights it, a key light casting
/// shadows, a probe over the set, `models` models in rows of eight on the floor, every
/// even one a reflecting metal and every odd one a matte that doesn't reflect, the floor
/// reflection filter, and a slow sway of the camera so no model's layer is kept from
/// one frame to the next. Everything is generated here, from built-in kinds.
/// With `rigged`, the path of the tube's file every model shows, and whether it moves.
fn scene_edits(
    (cw, ch): (u32, u32),
    models: u32,
    (still, lone): (bool, bool),
    rigged: Option<(&Path, bool)>,
) -> Vec<Value> {
    let (w, h) = (f64::from(cw), f64::from(ch));
    let floor_y = h * 0.82;
    let at = |x: f64, y: f64| json!({"x": x, "y": y});
    let size = |s: f64| json!({"width": s, "height": s});
    let mut edits = vec![
        json!({"type": "scene.create", "scene_id": SCENE, "name": SCENE}),
        json!({"type": "scene.set_camera", "scene_id": SCENE, "camera": {
            "position": {"x": w / 2.0, "y": floor_y - h * 0.55, "z": h * 1.1},
            "target": {"x": w / 2.0, "y": floor_y - h * 0.1, "z": -h * 0.9},
            "fov_deg": 45.0,
        }}),
        json!({"type": "scene.set_options", "scene_id": SCENE, "reflections": true}),
        json!({"type": "source.create", "source_id": format!("{SCENE}_sky"), "name": format!("{SCENE}_sky"),
               "kind": {"type": "builtin", "kind": "light"},
               "settings": {"type": "environment", "backdrop": true, "sky_color": "#3a5a8c",
                            "horizon_color": "#c8d4e0", "ground_color": "#2a2a30", "stars": 0.3}}),
        json!({"type": "item.add", "scene_id": SCENE, "item_id": format!("{SCENE}_sky_i"),
               "source_id": format!("{SCENE}_sky"),
               "geometry": {"center": at(w / 2.0, h / 2.0), "size": size(100.0)}}),
        json!({"type": "source.create", "source_id": format!("{SCENE}_key"), "name": format!("{SCENE}_key"),
               "kind": {"type": "builtin", "kind": "light"},
               "settings": {"type": "directional", "intensity": 1.5, "shadows": true, "color": "#fff4e0"}}),
        json!({"type": "item.add", "scene_id": SCENE, "item_id": format!("{SCENE}_key_i"),
               "source_id": format!("{SCENE}_key"),
               "geometry": {"center": at(w / 2.0, floor_y - h), "size": size(100.0),
                            "tilt_deg": -60.0, "turn_deg": 30.0}}),
        json!({"type": "source.create", "source_id": format!("{SCENE}_floor"), "name": format!("{SCENE}_floor"),
               "kind": {"type": "builtin", "kind": "model"},
               "settings": {"shape": "plane", "color": "#5a5f66ff", "metallic": 0.0,
                            "roughness": 0.35, "lighting": "scene"}}),
        json!({"type": "item.add", "scene_id": SCENE, "item_id": format!("{SCENE}_floor_i"),
               "source_id": format!("{SCENE}_floor"),
               "geometry": {"center": at(w / 2.0, floor_y),
                            "size": {"width": w * 3.0, "height": h * 5.0},
                            "tilt_deg": 90.0, "depth_px": -h * 1.5}}),
        json!({"type": "source.create", "source_id": format!("{SCENE}_probe"), "name": format!("{SCENE}_probe"),
               "kind": {"type": "builtin", "kind": "reflection_probe"},
               "settings": {"width_px": w * 3.0, "height_px": h * 2.0, "depth_px": h * 5.0,
                            "resolution": "128", "refresh_frames": 2}}),
        json!({"type": "item.add", "scene_id": SCENE, "item_id": format!("{SCENE}_probe_i"),
               "source_id": format!("{SCENE}_probe"),
               "geometry": {"center": at(w / 2.0, floor_y - h * 0.5), "size": size(100.0),
                            "depth_px": -h * 1.5}}),
    ];
    if lone {
        // No floor: the one model is the scene's only model.
        let floor = format!("{SCENE}_floor");
        edits.retain(|e| e["source_id"] != floor.as_str());
    }
    const SHAPES: [&str; 4] = ["cube", "sphere", "cylinder", "cone"];
    const COLOURS: [&str; 9] = [
        "#e6194bff",
        "#3cb44bff",
        "#ffe119ff",
        "#4363d8ff",
        "#f58231ff",
        "#911eb4ff",
        "#46f0f0ff",
        "#f032e6ff",
        "#bcf60cff",
    ];
    const COLS: u32 = 8;
    let side = if lone { w * 0.25 } else { w * 0.07 };
    for i in 0..models {
        let (col, row) = (f64::from(i % COLS), f64::from(i / COLS));
        let reflects = i % 2 == 0;
        let source = format!("{SCENE}_m{i}");
        let mut settings = json!({
            "shape": SHAPES[i as usize % SHAPES.len()],
            "color": COLOURS[i as usize % COLOURS.len()],
            "metallic": if reflects { 1.0 } else { 0.0 },
            "roughness": if reflects { 0.15 } else { 0.65 },
            "lighting": "scene",
            "reflections": reflects,
        });
        if let Some((file, moving)) = rigged {
            settings["shape"] = json!("file");
            settings["file"] = json!({
                "type": "asset", "root": "absolute", "path": file.display().to_string(),
            });
            if moving {
                settings["animation"] = json!(super::rigged::CLIP);
                // Out of step with each other, as several rigged models would be.
                settings["animation_speed"] = json!(0.75 + f64::from(i % 4) * 0.125);
            }
        }
        edits.push(json!({
            "type": "source.create", "source_id": source, "name": source,
            "kind": {"type": "builtin", "kind": "model"},
            "settings": settings,
        }));
        edits.push(json!({
            "type": "item.add", "scene_id": SCENE, "item_id": model_item(i), "source_id": source,
            "geometry": {
                "center": if lone {
                    at(w / 2.0, floor_y - side)
                } else {
                    at(w / 2.0 + (col - f64::from(COLS - 1) / 2.0) * w * 0.13, floor_y - side / 2.0)
                },
                "size": size(side),
                "depth_px": -row * h * 0.75,
                "turn_deg": f64::from((i * 37) % 360),
            },
        }));
    }
    if !lone {
        edits.push(json!({
            "type": "filter.add", "owner": {"type": "scene", "scene_id": SCENE}, "chain": "video",
            "filter_id": format!("{SCENE}_floor_reflection"), "kind": "floor_reflection",
            "settings": {"floor_y_px": floor_y, "strength": 0.45, "fade_px": h * 0.3},
        }));
    }
    if still {
        return edits;
    }
    edits.push(json!({
        "type": "scene.set_camera_motion", "scene_id": SCENE,
        "motion": [{"modifier_id": "sway", "property": "position_x", "kind": "oscillate",
                    "amplitude": w * 0.05, "period_ms": 6000, "clock": "engine"}],
    }));
    edits
}

/// Shows every model, or only the first [`FEW`].
fn visibility(models: u32, few: bool) -> Vec<Value> {
    (FEW..models)
        .map(|i| json!({"type": "item.set_visible", "item_id": model_item(i), "visible": !few}))
        .collect()
}

/// Runs `cargo xtask perf3d`; `Ok(false)` when `--check` found a regression.
pub fn run(args: &[String], root: &Path) -> Result<bool> {
    let o = parse(args)?;
    // The engine refuses a recording path with a `..` segment, which `root` has.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap_or(root);
    let baseline = if o.check {
        let path = o.baseline.clone().unwrap_or_else(|| root.join(BASELINE));
        Some(Baseline::load(&path)?)
    } else {
        None
    };
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    if o.build {
        super::build(root, o.release, &["heap-stats"])?;
    }
    let profile = if o.release { "release" } else { "debug" };
    let exe = |name: &str| {
        target
            .join(profile)
            .join(format!("{name}{}", std::env::consts::EXE_SUFFIX))
    };
    let (daemon_bin, cli_bin) = (exe("jstream-daemon"), exe("jstream-cli"));
    for bin in [&daemon_bin, &cli_bin] {
        if !bin.is_file() {
            bail!(
                "{} isn't built (drop --no-build, or build it)",
                bin.display()
            );
        }
    }
    let run_dir = target.join("perf").join("run3d");
    if run_dir.exists() {
        std::fs::remove_dir_all(&run_dir)
            .with_context(|| format!("clearing {}", run_dir.display()))?;
    }
    std::fs::create_dir_all(&run_dir)?;
    let data_home = run_dir.join("data");
    // Where the engine keeps its rendering switches between runs.
    std::fs::create_dir_all(data_home.join("jstream"))?;
    if let Some(library) = &o.openh264 {
        super::install_openh264(library, &data_home)?;
    }
    let heap_path = run_dir.join(HEAP_FILE);
    let daemon = Daemon::start(
        &daemon_bin,
        &run_dir,
        &data_home,
        &[("JSTREAM_HEAP_STATS", &heap_path)],
    )?;
    let mut mcp = Mcp::start(&cli_bin, &daemon, &run_dir.join("token"))?;
    eprintln!(
        "xtask perf3d: engine at {}, {} models on {}x{}, {} s windows after {} s",
        daemon.url, o.models, o.canvas.0, o.canvas.1, o.seconds, o.settle
    );
    let mut run = Run {
        mcp: &mut mcp,
        pid: daemon.pid(),
        seconds: o.seconds,
        settle: o.settle,
        rows: Vec::new(),
    };
    run.build_base(o.canvas)?;
    run.record(&run_dir.join("program.mp4"))?;
    // Built in chunks, as the perf scenes are, so no one batch is huge.
    let rigged = match o.rigged {
        Some(moving) => {
            let path = run_dir.join(super::rigged::FILE);
            std::fs::write(&path, super::rigged::glb(moving))
                .with_context(|| format!("writing {}", path.display()))?;
            Some((path, moving))
        }
        None => None,
    };
    let tube = rigged
        .as_ref()
        .map(|(path, moving)| (path.as_path(), *moving));
    for chunk in scene_edits(o.canvas, o.models, (o.still, o.lone), tube).chunks(40) {
        run.mcp.batch(chunk)?;
    }
    run.mcp.switch(SCENE)?;
    if read_heap(&heap_path).is_none() {
        // Give the writer one more period before saying it's missing.
        thread::sleep(Duration::from_millis(500));
        if read_heap(&heap_path).is_none() {
            bail!(
                "the daemon wrote no heap counters to {}: is it built with \
                 `--features jstream-daemon/heap-stats`?",
                heap_path.display()
            );
        }
    }
    let logs = run_dir.join("logs");
    let mut rows = Vec::new();
    let mut few = false;
    let states: &[State] = if o.each_extra { &EACH_EXTRA } else { &STATES };
    for state in states {
        eprintln!("xtask perf3d: {}", state.name);
        if state.few != few {
            // With no more than [`FEW`] models (`--lone`) there is nothing to hide.
            let edits = visibility(o.models, state.few);
            if !edits.is_empty() {
                run.mcp.batch(&edits)?;
            }
            few = state.few;
        }
        run.mcp
            .call("studio", json!({"op": rendering(state, o.post_aa)}))
            .with_context(|| format!("setting the rendering for {}", state.name))?;
        if state.after {
            thread::sleep(Duration::from_secs(u64::from(o.release_wait)));
        }
        if state.warm {
            thread::sleep(WARM_WAIT);
        }
        thread::sleep(Duration::from_secs(u64::from(o.settle)));
        let before = read_heap(&heap_path);
        let started = Instant::now();
        thread::sleep(Duration::from_secs(u64::from(o.seconds)));
        let after = read_heap(&heap_path);
        let heap_seconds = started.elapsed().as_secs_f64();
        let profile = run.mcp.profile(o.seconds, 200)?;
        let process = client::process(run.pid);
        let mut r = row(state, &profile, o.seconds);
        r["heap"] = heap_row(before.as_ref(), after.as_ref(), heap_seconds, &r);
        r["process"] = process.unwrap_or(Value::Null);
        r["gpu_memory"] = gpu_memory(&logs).unwrap_or(Value::Null);
        r["profile"] = profile;
        rows.push(r);
    }
    let _ = run.mcp.switch(BASE);
    let _ = run
        .mcp
        .output(json!({"type": "output.stop", "output_id": RECORDING}));

    let verdict = baseline.as_ref().map(|b| b.judge(&rows));
    let out_dir = o
        .out
        .clone()
        .unwrap_or_else(|| target.join("perf").join("perf3d"));
    std::fs::create_dir_all(&out_dir)?;
    let summary = summary(&rows, o.models, o.canvas, verdict.as_deref());
    std::fs::write(out_dir.join("summary.md"), &summary)?;
    let report = json!({
        "canvas": {"width": o.canvas.0, "height": o.canvas.1},
        "models": o.models,
        "seconds": o.seconds,
        "settle": o.settle,
        "release_wait": o.release_wait,
        "rows": rows,
        "failures": verdict.clone().unwrap_or_default(),
    });
    std::fs::write(
        out_dir.join("report.json"),
        serde_json::to_string_pretty(&report)?,
    )?;
    std::io::stdout().write_all(summary.as_bytes())?;
    eprintln!("xtask perf3d: report in {}", out_dir.display());
    if let Some(path) = &o.write_baseline {
        let kept = std::fs::read_to_string(path).ok();
        std::fs::write(path, write_baseline(&rows, kept.as_deref())?)
            .with_context(|| format!("writing {}", path.display()))?;
        eprintln!("xtask perf3d: baseline written to {}", path.display());
    }
    Ok(match verdict {
        None => true,
        Some(failures) if failures.is_empty() => {
            eprintln!("xtask perf3d: every state within the baseline's tolerances");
            true
        }
        Some(failures) => {
            for f in &failures {
                eprintln!("xtask perf3d: FAIL {f}");
            }
            false
        }
    })
}

/// The heap counters the daemon last wrote, or `None` when there are none yet.
fn read_heap(path: &Path) -> Option<Value> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// The latest `gpu memory` line in the daemon's logs (the compositor's allocator
/// report, which it writes when the reserve moves), as its fields, or `None` without
/// one.
fn gpu_memory(logs: &Path) -> Option<Value> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log"))
        .collect();
    files.sort();
    files
        .iter()
        .rev()
        .find_map(|f| last_gpu_memory(&std::fs::read_to_string(f).ok()?))
}

/// The fields of the last `gpu memory` line in `log`: each `key=value` whose value is a
/// number.
fn last_gpu_memory(log: &str) -> Option<Value> {
    let line = log.lines().rev().find(|l| l.contains(" gpu memory"))?;
    let fields: Map<String, Value> = line
        .split_whitespace()
        .filter_map(|token| {
            let (key, value) = token.split_once('=')?;
            Some((key.to_owned(), json!(value.parse::<f64>().ok()?)))
        })
        .collect();
    Some(Value::Object(fields))
}

/// A state's row: the program drawer's frames and times, its GPU time a frame and where
/// it went, from `profile`.
fn row(state: &State, profile: &Value, seconds: u32) -> Value {
    let program = profile["drawers"]
        .as_array()
        .and_then(|d| d.iter().find(|d| d["drawer"] == "program"))
        .cloned()
        .unwrap_or(Value::Null);
    let frames = program["frames"].as_f64().unwrap_or(0.0);
    let covered = profile["seconds"].as_f64().unwrap_or(f64::from(seconds));
    let fps = if covered > 0.0 { frames / covered } else { 0.0 };
    // The units' GPU time is an average over the frames each ran in; a frame's is the
    // sum over its units.
    let mut gpu = 0.0;
    let mut parts = Map::new();
    let timed = profile["gpu_timing"].as_bool().unwrap_or(false);
    for unit in profile["units"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|u| u["drawer"] == "program")
    {
        let ran = unit["frames"].as_f64().unwrap_or(0.0);
        let share = if frames > 0.0 { ran / frames } else { 0.0 };
        gpu += unit["gpu_ms"].as_f64().unwrap_or(0.0) * share;
        for part in unit["gpu_parts"].as_array().into_iter().flatten() {
            let name = part["part"]["type"].as_str().unwrap_or("other").to_owned();
            let ms = part["gpu_ms"].as_f64().unwrap_or(0.0) * share;
            let slot = parts.entry(name).or_insert(json!(0.0));
            *slot = json!(round(slot.as_f64().unwrap_or(0.0) + ms, 2));
        }
    }
    json!({
        "state": state.name,
        "about": state.about,
        "frames": frames,
        "fps": round(fps, 1),
        "cpu_frame_ms": program["frame_ms"],
        "cpu_frame_p95_ms": program["frame_p95_ms"],
        "cpu_frame_max_ms": program["frame_max_ms"],
        "submits": program["submits"],
        "model_resolution": program["model_resolution"],
        "gpu_frame_ms": if timed { json!(round(gpu, 2)) } else { Value::Null },
        "gpu_parts_ms": parts,
    })
}

/// What the daemon allocated over the window, a program frame, from the counters
/// `before` and `after` it, `seconds` apart; and what was left allocated at its end.
/// Every thread's allocations count: the program's frames drive them all.
fn heap_row(before: Option<&Value>, after: Option<&Value>, seconds: f64, row: &Value) -> Value {
    let (Some(before), Some(after)) = (before, after) else {
        return Value::Null;
    };
    let delta =
        |key: &str| after[key].as_f64().unwrap_or(0.0) - before[key].as_f64().unwrap_or(0.0);
    let frames = row["fps"].as_f64().unwrap_or(0.0) * seconds;
    let per_frame = |x: f64| if frames > 0.0 { x / frames } else { 0.0 };
    json!({
        "allocs_per_frame": round(per_frame(delta("allocations") + delta("reallocations")), 0),
        "alloc_kb_per_frame": round(per_frame(delta("bytes_allocated")) / 1024.0, 1),
        "live_mb": round(after["live_bytes"].as_f64().unwrap_or(0.0) / (1024.0 * 1024.0), 1),
    })
}

fn round(x: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    (x * scale).round() / scale
}

/// The Markdown summary: one line a state, the per-model costs, what turning the extras
/// off gave back, and the failures.
fn summary(rows: &[Value], models: u32, canvas: (u32, u32), failures: Option<&[String]>) -> String {
    let mut out = format!(
        "## 3D benchmark: {models} models at {}x{}\n\n\
         | State | fps | CPU ms | CPU p95 | GPU ms | submits | allocs/frame | KB/frame | live heap MB | RSS MB |\n\
         |---|---|---|---|---|---|---|---|---|---|\n",
        canvas.0, canvas.1
    );
    let num = |v: &Value, digits: usize| match v.as_f64() {
        Some(x) => format!("{x:.digits$}"),
        None => "-".to_owned(),
    };
    for r in rows {
        let _ = writeln!(
            out,
            "| `{}` | {} | {} | {} | {} | {} | {} | {} | {} | {} |",
            r["state"].as_str().unwrap_or("?"),
            num(&r["fps"], 1),
            num(&r["cpu_frame_ms"], 1),
            num(&r["cpu_frame_p95_ms"], 0),
            num(&r["gpu_frame_ms"], 1),
            num(&r["submits"], 0),
            num(&r["heap"]["allocs_per_frame"], 0),
            num(&r["heap"]["alloc_kb_per_frame"], 0),
            num(&r["heap"]["live_mb"], 1),
            num(&r["process"]["rss_mb"], 0),
        );
    }
    let by = |name: &str| rows.iter().find(|r| r["state"] == name);
    if let (Some(full), Some(few)) = (by("full"), by("full_few")) {
        let shown = f64::from(models.saturating_sub(FEW).max(1));
        let per = |key: &str| Some((full[key].as_f64()? - few[key].as_f64()?) / shown);
        let _ = writeln!(
            out,
            "\nEach model past the first {FEW}, with every extra on: {} ms of GPU and {} ms \
             of CPU a frame, {} allocations a frame.",
            per("gpu_frame_ms").map_or("-".into(), |x| format!("{x:.2}")),
            per("cpu_frame_ms").map_or("-".into(), |x| format!("{x:.2}")),
            (|| Some(
                (full["heap"]["allocs_per_frame"].as_f64()?
                    - few["heap"]["allocs_per_frame"].as_f64()?)
                    / shown
            ))()
            .map_or("-".into(), |x| format!("{x:.0}")),
        );
    }
    for (from, to, what) in [
        ("bare", "bare_after", "After the extras went off again"),
        ("bare_after", "bare_again", "After a second cycle of them"),
    ] {
        let (Some(a), Some(b)) = (by(from), by(to)) else {
            continue;
        };
        let growth = |key: &[&str]| {
            let get = |r: &Value| key.iter().fold(r, |v, k| &v[*k]).as_f64();
            Some(get(b)? - get(a)?)
        };
        let _ = writeln!(
            out,
            "\n{what}: live heap {} MB, resident {} MB against `{from}`.",
            growth(&["heap", "live_mb"]).map_or("-".into(), |x| format!("{x:+.1}")),
            growth(&["process", "rss_mb"]).map_or("-".into(), |x| format!("{x:+.0}")),
        );
    }
    if let Some(m) = rows
        .last()
        .map(|r| &r["gpu_memory"])
        .filter(|m| m.is_object())
    {
        let _ = writeln!(out, "\nLast `gpu memory` log line: `{m}`.");
    }
    match failures {
        None => {}
        Some([]) => out.push_str("\nEvery state is within the baseline's tolerances.\n"),
        Some(failures) => {
            out.push_str("\n**Regressions:**\n\n");
            for f in failures {
                let _ = writeln!(out, "- {f}");
            }
        }
    }
    out
}

/// The numbers a state is held to, from the baseline's `[state.<name>]`.
#[derive(Debug, Clone, Default)]
struct Expected {
    cpu_frame_ms: Option<f64>,
    gpu_frame_ms: Option<f64>,
    allocs_per_frame: Option<f64>,
    alloc_kb_per_frame: Option<f64>,
}

/// What `--check` judges a run by (`xtask/perf/models/baseline-lavapipe.toml`).
#[derive(Debug, Clone)]
struct Baseline {
    /// A time may be this many times its baseline.
    time: f64,
    /// A state's time over the run's `bare` time may be this many times the baseline's
    /// same ratio: the runner's speed cancels out.
    relative: f64,
    /// Allocations and allocated bytes a frame may be this many times the baseline's...
    allocs: f64,
    /// ...plus this many allocations...
    allocs_slack: f64,
    /// ...and this many KB.
    alloc_kb_slack: f64,
    /// How much the live heap may grow from `bare` to `bare_after`, and again from
    /// `bare_after` to `bare_again`.
    max_heap_growth_mb: f64,
    /// How much resident memory may stay from `bare` to `bare_after`: what the first
    /// cycle of the extras kept.
    max_rss_retained_mb: f64,
    /// How much resident memory may grow from `bare_after` to `bare_again`: what a
    /// second cycle added to the first's.
    max_rss_growth_mb: f64,
    states: Vec<(String, Expected)>,
}

impl Default for Baseline {
    fn default() -> Self {
        Baseline {
            time: 3.0,
            relative: 2.0,
            allocs: 1.5,
            allocs_slack: 200.0,
            alloc_kb_slack: 256.0,
            max_heap_growth_mb: 16.0,
            max_rss_retained_mb: 512.0,
            max_rss_growth_mb: 128.0,
            states: Vec::new(),
        }
    }
}

fn number(v: &toml::Value, what: &str) -> Result<f64> {
    v.as_float()
        .or_else(|| v.as_integer().map(|i| i as f64))
        .with_context(|| format!("{what} is a number"))
}

impl Baseline {
    fn load(path: &Path) -> Result<Baseline> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        Baseline::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    fn parse(text: &str) -> Result<Baseline> {
        let table: toml::Table = text.parse()?;
        let mut b = Baseline::default();
        for (k, v) in &table {
            let sub = v.as_table().with_context(|| format!("[{k}] is a table"))?;
            match k.as_str() {
                "tolerance" => {
                    for (key, v) in sub {
                        let n = number(v, &format!("tolerance.{key}"))?;
                        match key.as_str() {
                            "time" => b.time = n,
                            "relative" => b.relative = n,
                            "allocs" => b.allocs = n,
                            "allocs_slack" => b.allocs_slack = n,
                            "alloc_kb_slack" => b.alloc_kb_slack = n,
                            _ => bail!("tolerance: unknown key `{key}`"),
                        }
                    }
                }
                "leak" => {
                    for (key, v) in sub {
                        let n = number(v, &format!("leak.{key}"))?;
                        match key.as_str() {
                            "max_heap_growth_mb" => b.max_heap_growth_mb = n,
                            "max_rss_retained_mb" => b.max_rss_retained_mb = n,
                            "max_rss_growth_mb" => b.max_rss_growth_mb = n,
                            _ => bail!("leak: unknown key `{key}`"),
                        }
                    }
                }
                "state" => {
                    for (name, values) in sub {
                        if !STATES.iter().any(|s| s.name == name) {
                            bail!("[state.{name}] names no state");
                        }
                        let values = values
                            .as_table()
                            .with_context(|| format!("[state.{name}] is a table"))?;
                        let mut e = Expected::default();
                        for (key, v) in values {
                            let n = Some(number(v, &format!("state.{name}.{key}"))?);
                            match key.as_str() {
                                "cpu_frame_ms" => e.cpu_frame_ms = n,
                                "gpu_frame_ms" => e.gpu_frame_ms = n,
                                "allocs_per_frame" => e.allocs_per_frame = n,
                                "alloc_kb_per_frame" => e.alloc_kb_per_frame = n,
                                _ => bail!("state.{name}: unknown key `{key}`"),
                            }
                        }
                        b.states.push((name.clone(), e));
                    }
                }
                _ => bail!("unknown table [{k}]"),
            }
        }
        Ok(b)
    }

    fn expected(&self, state: &str) -> Option<&Expected> {
        self.states.iter().find(|(n, _)| n == state).map(|(_, e)| e)
    }

    /// Every regression in `rows`, one line each.
    fn judge(&self, rows: &[Value]) -> Vec<String> {
        let mut fails = Vec::new();
        let by = |name: &str| rows.iter().find(|r| r["state"] == name);
        let bare_row = by("bare");
        let bare = self.expected("bare");
        for state in &STATES {
            let name = state.name;
            let Some(r) = by(name) else {
                fails.push(format!("{name}: not measured"));
                continue;
            };
            let frames = r["frames"].as_f64().unwrap_or(0.0);
            if frames < MIN_FRAMES {
                fails.push(format!(
                    "{name}: {frames} frames in the window, under {MIN_FRAMES}: it stopped drawing"
                ));
                continue;
            }
            let Some(e) = self.expected(name) else {
                fails.push(format!(
                    "{name}: the baseline has no [state.{name}] (cargo xtask perf3d --write-baseline)"
                ));
                continue;
            };
            for (key, base, label) in [
                ("cpu_frame_ms", e.cpu_frame_ms, "CPU"),
                ("gpu_frame_ms", e.gpu_frame_ms, "GPU"),
            ] {
                let (Some(x), Some(base)) = (r[key].as_f64(), base) else {
                    continue;
                };
                if x > base * self.time {
                    fails.push(format!(
                        "{name}: {label} {x:.1} ms a frame, over {:.1} ({}x the baseline's {base:.1})",
                        base * self.time,
                        self.time
                    ));
                }
                // Against the run's own `bare`, so a slow runner doesn't move it.
                let ratio = |row: Option<&Value>, exp: Option<f64>| -> Option<(f64, f64)> {
                    Some((x / row?[key].as_f64()?, base / exp?))
                };
                if name != "bare"
                    && let Some((now, then)) = ratio(
                        bare_row,
                        bare.and_then(|b| match key {
                            "cpu_frame_ms" => b.cpu_frame_ms,
                            _ => b.gpu_frame_ms,
                        }),
                    )
                    && then.is_finite()
                    && now > then * self.relative
                {
                    fails.push(format!(
                        "{name}: {label} time {now:.2}x bare's, over {:.2} ({}x the baseline's {then:.2}x)",
                        then * self.relative,
                        self.relative
                    ));
                }
            }
            if !r["heap"].is_object() {
                fails.push(format!(
                    "{name}: no heap counters (is the daemon built with `heap-stats`?)"
                ));
            }
            for (key, base, slack, label) in [
                (
                    "allocs_per_frame",
                    e.allocs_per_frame,
                    self.allocs_slack,
                    "allocations",
                ),
                (
                    "alloc_kb_per_frame",
                    e.alloc_kb_per_frame,
                    self.alloc_kb_slack,
                    "KB allocated",
                ),
            ] {
                let (Some(x), Some(base)) = (r["heap"][key].as_f64(), base) else {
                    continue;
                };
                let limit = base * self.allocs + slack;
                if x > limit {
                    fails.push(format!(
                        "{name}: {x:.0} {label} a frame, over {limit:.0} (the baseline's {base:.0} x{} + {slack})",
                        self.allocs
                    ));
                }
            }
        }
        for (from, to, rss_max, why) in [
            (
                "bare",
                "bare_after",
                self.max_rss_retained_mb,
                "turning the extras off didn't give it back",
            ),
            (
                "bare_after",
                "bare_again",
                self.max_rss_growth_mb,
                "a second cycle of the extras kept more",
            ),
        ] {
            let (Some(a), Some(b)) = (by(from), by(to)) else {
                continue;
            };
            for (path, max, label) in [
                (["heap", "live_mb"], self.max_heap_growth_mb, "live heap"),
                (["process", "rss_mb"], rss_max, "resident memory"),
            ] {
                let get = |r: &Value| r[path[0]][path[1]].as_f64();
                if let (Some(x), Some(y)) = (get(a), get(b))
                    && y - x > max
                {
                    fails.push(format!(
                        "leak: {label} grew {x:.1} -> {y:.1} MB from {from} to {to}, \
                         more than {max} MB: {why}"
                    ));
                }
            }
        }
        fails
    }
}

/// A baseline from `rows`: their times and allocations as `[state.*]`, under the
/// `[tolerance]` and `[leak]` of the baseline `kept` (or the defaults), so rewriting it
/// keeps the tolerances someone set.
fn write_baseline(rows: &[Value], kept: Option<&str>) -> Result<String> {
    let old = match kept {
        Some(text) => Baseline::parse(text)?,
        None => Baseline::default(),
    };
    let mut out = String::from(
        "# The 3D benchmark's baseline (`cargo xtask perf3d --check`, xtask/perf/README.md#models):\n\
         # lavapipe on a 4-CPU GitHub-hosted runner. Rewrite the [state.*] tables with\n\
         # `cargo xtask perf3d --write-baseline <this file>` from a run on that runner; the\n\
         # tolerances are kept.\n\n",
    );
    let _ = writeln!(
        out,
        "[tolerance]\ntime = {}\nrelative = {}\nallocs = {}\nallocs_slack = {}\nalloc_kb_slack = {}\n",
        old.time, old.relative, old.allocs, old.allocs_slack, old.alloc_kb_slack
    );
    let _ = writeln!(
        out,
        "[leak]\nmax_heap_growth_mb = {}\nmax_rss_retained_mb = {}\nmax_rss_growth_mb = {}",
        old.max_heap_growth_mb, old.max_rss_retained_mb, old.max_rss_growth_mb
    );
    for r in rows {
        let name = r["state"].as_str().unwrap_or("?");
        let _ = write!(out, "\n[state.{name}]\n");
        for (key, v, digits) in [
            ("cpu_frame_ms", &r["cpu_frame_ms"], 1),
            ("gpu_frame_ms", &r["gpu_frame_ms"], 1),
            ("allocs_per_frame", &r["heap"]["allocs_per_frame"], 0),
            ("alloc_kb_per_frame", &r["heap"]["alloc_kb_per_frame"], 1),
        ] {
            if let Some(x) = v.as_f64() {
                let _ = writeln!(out, "{key} = {:?}", round(x, digits));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_of(state: &str, cpu: f64, gpu: f64, allocs: f64, live: f64, rss: f64) -> Value {
        json!({"state": state, "frames": 30.0, "cpu_frame_ms": cpu, "gpu_frame_ms": gpu,
               "heap": {"allocs_per_frame": allocs, "alloc_kb_per_frame": 10.0, "live_mb": live},
               "process": {"rss_mb": rss}})
    }

    fn baseline() -> Baseline {
        let mut text = String::from(
            "[tolerance]\ntime = 3\nrelative = 1.5\nallocs = 1.5\nallocs_slack = 100\nalloc_kb_slack = 64\n\
             [leak]\nmax_heap_growth_mb = 8\nmax_rss_retained_mb = 256\nmax_rss_growth_mb = 64\n",
        );
        for s in &STATES {
            let _ = write!(
                text,
                "[state.{}]\ncpu_frame_ms = 50\ngpu_frame_ms = 40\nallocs_per_frame = 1000\nalloc_kb_per_frame = 10\n",
                s.name
            );
        }
        Baseline::parse(&text).expect("parses")
    }

    fn rows() -> Vec<Value> {
        STATES
            .iter()
            .map(|s| row_of(s.name, 50.0, 40.0, 1000.0, 100.0, 500.0))
            .collect()
    }

    #[test]
    fn a_run_like_the_baseline_passes() {
        assert_eq!(baseline().judge(&rows()), Vec::<String>::new());
    }

    #[test]
    fn regressions_in_time_allocations_and_memory_fail() {
        let mut rows = rows();
        // full: 2x bare's GPU time where the baseline has 1x, within 3x absolute.
        rows[4]["gpu_frame_ms"] = json!(80.0);
        // aa2: allocations up past 1.5x + 100.
        rows[1]["heap"]["allocs_per_frame"] = json!(1700.0);
        // bare_after: 20 MB of heap kept, and 200 MB resident (within what may stay).
        rows[6]["heap"]["live_mb"] = json!(120.0);
        rows[6]["process"]["rss_mb"] = json!(700.0);
        // bare_again: the heap held (120 MB as bare_after) but 100 MB more resident.
        rows[8]["heap"]["live_mb"] = json!(120.0);
        rows[8]["process"]["rss_mb"] = json!(800.0);
        // aa8: stopped drawing.
        rows[3]["frames"] = json!(1.0);
        let fails = baseline().judge(&rows);
        assert_eq!(fails.len(), 5, "{fails:#?}");
        assert!(fails.iter().any(|f| f.starts_with(
            "leak: resident memory grew 700.0 -> 800.0 MB from bare_after to bare_again"
        )));
        assert!(
            fails
                .iter()
                .any(|f| f.starts_with("full: GPU time 2.00x bare's"))
        );
        assert!(fails.iter().any(|f| f.starts_with("aa2: 1700 allocations")));
        assert!(
            fails
                .iter()
                .any(|f| f.starts_with("leak: live heap grew 100.0 -> 120.0"))
        );
        assert!(fails.iter().any(|f| f.starts_with("aa8: 1 frames")));
        // A run without the heap counters fails rather than skipping their checks.
        let mut rows = self::rows();
        rows[0]["heap"] = Value::Null;
        let fails = baseline().judge(&rows);
        assert_eq!(
            fails,
            vec!["bare: no heap counters (is the daemon built with `heap-stats`?)".to_owned()]
        );
    }

    #[test]
    fn a_slow_runner_alone_does_not_fail() {
        // Every time 2.5x the baseline: within `time`, and the ratios hold.
        let rows: Vec<Value> = STATES
            .iter()
            .map(|s| row_of(s.name, 125.0, 100.0, 1000.0, 100.0, 500.0))
            .collect();
        assert_eq!(baseline().judge(&rows), Vec::<String>::new());
    }

    #[test]
    fn the_baseline_refuses_unknown_keys_and_states() {
        assert!(Baseline::parse("[tolerance]\ntimes = 1\n").is_err());
        assert!(Baseline::parse("[state.nope]\ncpu_frame_ms = 1\n").is_err());
        assert!(Baseline::parse("[state.bare]\ncpu_ms = 1\n").is_err());
        assert!(Baseline::parse("[leaks]\n").is_err());
    }

    #[test]
    fn a_written_baseline_reads_back_and_keeps_its_tolerances() {
        let kept = "[tolerance]\ntime = 4.0\n";
        let text = write_baseline(&rows(), Some(kept)).expect("writes");
        let b = Baseline::parse(&text).expect("reads back");
        assert!((b.time - 4.0).abs() < f64::EPSILON);
        assert_eq!(b.states.len(), STATES.len());
        assert_eq!(b.judge(&rows()), Vec::<String>::new());
    }

    #[test]
    fn the_shipped_baseline_parses_and_names_every_state() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("perf/models/baseline-lavapipe.toml");
        let b = Baseline::load(&path).expect("parses");
        for s in &STATES {
            assert!(
                b.expected(s.name).is_some(),
                "[state.{}] is missing",
                s.name
            );
        }
    }

    #[test]
    fn the_scene_is_fixed_and_mixes_reflecting_and_matte_models() {
        let edits = scene_edits(DEFAULT_CANVAS, 24, (false, false), None);
        assert_eq!(
            edits,
            scene_edits(DEFAULT_CANVAS, 24, (false, false), None),
            "generated the same each time"
        );
        let models: Vec<&Value> = edits
            .iter()
            .filter(|e| e["type"] == "source.create" && e["kind"]["kind"] == "model")
            .collect();
        // The floor and the 24.
        assert_eq!(models.len(), 25);
        let reflecting = models
            .iter()
            .filter(|m| m["settings"]["reflections"] == true)
            .count();
        assert_eq!(reflecting, 12);
        for kind in ["reflection_probe", "light"] {
            assert!(edits.iter().any(|e| e["kind"]["kind"] == kind), "{kind}");
        }
        assert!(edits.iter().any(|e| e["kind"] == "floor_reflection"));
        assert_eq!(visibility(24, true).len(), 16);
    }

    #[test]
    fn reads_the_last_gpu_memory_line() {
        let log = "2026-11-28T20:00:00Z  INFO jstream_render::compositor: gpu memory allocated_mib=10 reserved_mib=64 blocks=3\n\
                   2026-11-28T20:00:08Z  INFO jstream_render::compositor: gpu memory allocated_mib=12 reserved_mib=128 blocks=4\n\
                   2026-11-28T20:00:09Z  INFO other: something else";
        assert_eq!(
            last_gpu_memory(log),
            Some(json!({"allocated_mib": 12.0, "reserved_mib": 128.0, "blocks": 4.0}))
        );
        assert_eq!(last_gpu_memory("nothing here"), None);
    }

    #[test]
    fn options_parse_and_refuse() {
        let a = |s: &[&str]| s.iter().map(|x| (*x).to_owned()).collect::<Vec<_>>();
        let o = parse(&a(&["--models", "40", "--check", "--no-build"])).expect("ok");
        assert_eq!((o.models, o.check, o.build), (40, true, false));
        assert!(parse(&a(&["--models", "60"])).is_err());
        assert!(parse(&a(&["--baseline", "b.toml"])).is_err());
        assert!(parse(&a(&["--nope"])).is_err());
        assert!(parse(&a(&["--each-extra"])).expect("ok").each_extra);
        assert!(parse(&a(&["--each-extra", "--check"])).is_err());
    }

    #[test]
    fn each_extra_turns_on_one_extra_a_state() {
        let on = |s: &State| {
            let r = rendering(s, "off");
            [
                "shadows",
                "floor_reflections",
                "reflection_probes",
                "screen_space_reflections",
            ]
            .map(|k| r[k] == true)
        };
        let alone: Vec<_> = EACH_EXTRA[1..5].iter().map(on).collect();
        for (i, flags) in alone.iter().enumerate() {
            assert_eq!(flags.iter().filter(|f| **f).count(), 1, "{i}");
            assert!(flags[i]);
        }
        assert_eq!(on(&EACH_EXTRA[0]), [false; 4]);
        assert_eq!(on(&EACH_EXTRA[5]), [true; 4]);
    }
}
