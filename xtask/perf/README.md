# The perf suite

`cargo xtask perf` loads the engine with stress scenes and reads where the time and the
memory go, so a regression in drawing cost, a leak or a scene that stops drawing shows up
as a number, not as a stream that stutters. It reads the engine through `profile.get` and
the daemon's process, and needs no hardware: on Linux it runs on lavapipe, Mesa's software
Vulkan. `cargo xtask perf3d` is its 3D counterpart ([below](#models)).

It is not a release gate on real hardware. `jstream bench`
([jstream-cli › Usage](../../apps/jstream-cli/README.md#usage)) runs a standard load
through outputs and judges it against fixed gates. The perf suite measures many small
scenes one at a time, to say which kind of work costs what.

<a id="runner"></a>
## The runner

```sh
cargo xtask perf --openh264 ~/libopenh264-2.6.0-linux64.8.so          # every scene
cargo xtask perf --scene 'vf_*' --seconds 10 --no-build                # some of them
cargo xtask perf --check                                               # judge the run
cargo xtask perf --list                                                # what there is
```

It builds `jstream-daemon` and `jstream-cli` (release, unless `--debug`; `--no-build` uses
what is built), then:

1. Starts the daemon on a free port with everything it writes under `target/perf/run/`,
   which each run clears. On Linux without `VK_DRIVER_FILES` it points Vulkan at
   lavapipe when Mesa's manifest is installed. It generates the scenes' media there (a
   1080p still, a mask, an animated GIF, a 3D LUT, two HTML pages), so the repository
   holds none.
2. Talks to it through `jstream-cli mcp`, the stdio MCP proxy, as JSON lines.
3. Sets the canvas (`--canvas`, 1280×720), builds the base scene (one colour) and records
   the program to `program.mp4`, since the program stage draws only while something takes
   its frames. Without VA-API that needs Cisco's OpenH264: `--openh264 <library>` puts a
   copy of the pinned release where the daemon looks for it. Without an encoder the run
   stops and says so.
4. Measures the base scene, then each scene in turn: builds it in `batch` calls, cuts to
   it, waits `--settle` (3 s) and a window (`--seconds`, 5 s), reads `profile.get` over
   the window and the process, cuts back and deletes what it made. A scene that fails is
   an error row and the run goes on. A churn scene (`cycles`) is built, shown for 2 s,
   left and deleted that many times, then measured on the base scene. Last, the base
   scene again.
5. Prints a table and writes every row with its full profile to `target/perf/report.json`
   (`--out` for elsewhere): frames a second, mean and worst frame time, frames over
   budget and skipped, plans, process CPU, and the daemon's resident MB, threads, open
   handles and child processes (Linux and Windows only).

`--browser` adds the scenes that need the browser helper; without it they are listed as
skipped. `--scene` takes a name or a prefix ending in `*`, and may be repeated.
`--bench <gates.json>` also runs `jstream bench --scenario all --preset cut` against the
same daemon afterwards and judges it against that gates file; a failing bench fails the
run. The `perf-linux` job in `.github/workflows/bench.yml` runs
`--check --bench xtask/perf/bench/gates-lavapipe.json` on lavapipe.

<a id="scenes"></a>
## Scenes

Each `*.json` file here holds one scene or an array of them, run in file-name order. They
use built-in kinds only and are self-contained. A scene is
`{"name", "about", "edits", "needs"?, "cycles"?}`; the runner creates the scene `name`,
and `edits` are `batch` edits. An entry `{"each": {"count", "cols"?, "cycle"?}, "edits":
[...]}` repeats its edits once per index, and inside them:

- `{i}` in a string is the index, and `"$i"` the index as a number;
- `"$cell"` is the geometry of cell `i` of a `count`-cell grid (`cols` wide, the square
  root of `count` rounded up unless given), and `"$canvas"` the whole canvas; as object
  keys (`{"$cell": 1, "turn_deg": 30}`, `{"$canvas": 0.8}`) they take the other keys;
- `"$asset:<file>"` is one of the generated files, and `"$<name>"` entry `i`, wrapping,
  of the block's `cycle.<name>` list.

Any other string starting with `$` fails at load, and `cargo test -p xtask` loads every
shipped scene. The files cover sources (`10-`), nesting (`20-`), 3D (`30-`), browser
pages (`40-`), each video filter, item effects and a scene chain (`50-`), and churn
(`60-`).

<a id="thresholds"></a>
## Thresholds

`--check` judges the run against `thresholds.toml` (`--thresholds` for another file) and
exits non-zero when a row breaks a limit or a scene didn't run, naming each:

- `[default]`, and `[scene.<name>]` on top of it: `min_fps`, `max_frame_ms` (mean frame
  time) and `max_over_budget_pct`.
- `[leak]`: `max_rss_growth_mb`, `max_thread_growth` and `max_handle_growth` across a
  churn scene, from after its first cycle to after its last; threads and handles also
  from the first base row to the last. Resident memory isn't judged across the run,
  because the allocator keeps what a heavy scene used.

The shipped limits are for the `perf-linux` job: lavapipe on a 4-CPU hosted runner. They
are loose enough for the spread between hosted runs (up to 3x in a scene's mean frame
time) and tight enough that a scene that stops drawing, a several-fold regression or a
leak fails. Frames over budget are left at 100%, since that share flips for any scene
drawing near the 33 ms budget. The base scene has a tighter frame-time bar, so a
regression in a frame's fixed cost shows there first, and the scenes software rendering
makes slow (1080p filters, models, many item effects, deep nesting) have looser ones. An
unknown key fails, so a typo can't turn a limit off.

`bench/gates-lavapipe.json` holds the `--bench` gates for the same runner: at least a
fifth of the target frame rate, no budget on late frames, up to 30 frames encoded more
than a frame period late (lavapipe takes every core and sometimes starves the encode
thread; an encoder that can't keep up is late on most frames), and quality-probe floors
of 30 dB luma PSNR and 0.90 SSIM for OpenH264. It sits in its own folder because every
`*.json` beside this file is read as a scene.

<a id="models"></a>
## The 3D benchmark

```sh
cargo xtask perf3d --openh264 ~/libopenh264-2.6.0-linux64.8.so        # measure
cargo xtask perf3d --check                                             # judge the run
cargo xtask perf3d --each-extra --canvas 1920x1080                     # each extra's cost
cargo xtask perf3d --write-baseline xtask/perf/models/baseline-lavapipe.toml
```

One generated 3D scene with many models, so a small saving per model shows: a floor, a
sky that lights it, a shadow-casting key light, a reflection probe (128 px faces, captured
every other frame), a `floor_reflection` filter, and `--models` built-in shapes (24; 10 to
50) in rows of eight, alternating polished reflective metal and matte. The camera sways,
so every frame draws every model. It is built from built-in kinds, so the repository holds
no assets.

It builds the daemon with its heap counters (feature `heap-stats`) and the CLI, starts the
daemon as [the runner](#runner) does (under `target/perf/run3d/`), sets the canvas
(`--canvas`, 640×360) and measures the scene in nine states, each after
`studio.set_rendering`, a settle (`--settle`, 4 s) and a window (`--seconds`, 6 s).
Models are always drawn whole (`model_resolution` 100).

| State | Rendering |
|---|---|
| `bare` | shadows, floor reflections, probes and screen-space reflections off; no anti-aliasing |
| `aa2`, `aa4`, `aa8` | the same, at 2, 4 and 8 samples (8 draws with the most the GPU has) |
| `full` | every extra on, 4 samples, after 10 s more for the extras' pipelines |
| `full_few` | as `full`, with only the first 8 models shown |
| `bare_after` | as `bare`, after `--release-wait` (12 s) more, so what the compositor frees when idle has gone |
| `full_again`, `bare_again` | a second cycle |

Other modes measure something else and can't be used with `--check` or
`--write-baseline`:

- `--each-extra`: `aa4`, then `shadows`, `floor`, `probe` and `ssr` each alone, then
  `full`. An extra's cost is its row's GPU time less `aa4`'s.
- `--still`: no camera sway, so what reusing the last frame saves shows against a swaying
  run. `--post-aa <off|fxaa|temporal>` sets post-process anti-aliasing for every state.
- `--lone`: one model and no floor, so the model keeps a layer of its own.
- `--rigged`: every model a rigged, morphed tube (`perf/rigged.rs`, written to the run
  folder as `rigged.glb`) playing its `flex` clip. `--tubes` shows the same mesh still and
  unrigged; the difference is the cost of skinning, morphing and posing.

Each row has frames a second, CPU frame time (mean and p95), GPU time a frame and where it
went (`gpu_parts`), submits a frame, allocations and KB a frame, the live heap, resident
memory, and the last `gpu memory` log line's fields. The summary adds the cost of each
model past the first 8 (`full` less `full_few`) and what the heap and resident memory
gained across the cycles. It goes to `target/perf/perf3d/summary.md` and `report.json`
(`--out` for another folder). On lavapipe the GPU's memory is the daemon's own, so
resident memory counts the extras' textures and buffers.

`--check` judges the run against `models/baseline-lavapipe.toml` (`--baseline` for
another file) and fails, naming each:

- a state that drew fewer than 3 frames, that the baseline lacks, or that has no heap
  counters;
- CPU or GPU time a frame over `time` (3) times the baseline's, which catches a
  several-fold regression across hosted runners;
- a state's CPU or GPU time relative to the run's own `bare` more than `relative` (2)
  times the baseline's ratio, so the runner's speed cancels out;
- allocations or KB a frame over `allocs` (1.5) times the baseline's, plus `allocs_slack`
  (200) or `alloc_kb_slack` (256);
- `[leak]`: the live heap grown by more than `max_heap_growth_mb` (16) from `bare` to
  `bare_after` or on to `bare_again`; resident memory grown by more than
  `max_rss_retained_mb` (224) from `bare` to `bare_after`, or `max_rss_growth_mb` (128)
  from `bare_after` to `bare_again`. A leak grows every cycle; memory an allocator keeps
  once does not. On lavapipe the first cycle keeps about 150 to 170 MB resident, most of
  it the multisampled targets `aa4` and `aa8` first draw, and the second a few MB more.

An unknown key or state fails. `--write-baseline <file>` writes the run's times and
allocations as `[state.*]` tables and keeps `[tolerance]` and `[leak]`; rewrite it from a
run on the job's runner (its `report.json` artifact) when a change moves them on purpose.
The `perf-3d` job in `.github/workflows/perf3d.yml` runs `--check` on `main`, on demand,
and on a ready PR into `main` that touches 3D drawing and carries the `bench` label.
