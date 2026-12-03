# The hardware pass

CI has no GPU, camera, microphone, display or encoder hardware, so every beta is also
checked by hand on a real machine per platform before it lands, from a
[candidate](release.md#candidates). This page is the maintainer's pass. Outside testers
use the test-pass forms ([TESTING.md](../TESTING.md)) instead.

<a id="checklists"></a>
## The checklists

Each platform's checklist is an issue labelled `windows-hardware`, `macos-hardware` or
`linux-hardware`: one line per thing the beta must do on that platform, from the beta
gates in [ROADMAP.md](../../ROADMAP.md). Each line is marked passed, failed or not tried,
and a failure gets its own bug report linked from its line.

Before the maintainer's own run, an agent signs in to the test machine and runs every
check that needs no one, then marks each line AUTO-PASS, AUTO-FAIL or NEEDS PERSON
([agent-pre-pass.md](agent-pre-pass.md)). The maintainer's pass is then only the lines
that take eyes, ears or hands.

<a id="windows"></a>
## Windows: the release pass

`scripts\release-pass.ps1` checks a downloaded release. It runs the release's own
`jstream-daemon.exe` and `jstream-cli.exe`, so it needs no Rust, git or build: only the
zip, and the script beside it. From a checkout, or with the two script files downloaded
from `scripts/` into one folder, in Windows PowerShell 5.1 or PowerShell 7:

```powershell
scripts\release-pass.bat                                   # finds the zip in Downloads
scripts\release-pass.bat -Zip C:\path\jstream-v<version>-windows-x64.zip -Expect <version>
scripts\release-pass.bat -Root C:\path\to\unzipped\folder  # already unzipped
scripts\release-pass.bat -AutomatedOnly                    # the automatic checks only
scripts\release-pass.bat -ManualOnly -PtzController 192.168.1.20
```

- **Order.** The automatic checks run first and need no one. The script then walks the
  [manual checklist](#windows-manual), one item at a time: it says what to do in
  `jstream.exe` and asks pass, fail or skip. Every line that needs you starts with a
  magenta `>>> YOU:` and a beep.
- **The zip.** It checks the zip against the `.sha256` file beside it, when there is one,
  and unzips it under `%LOCALAPPDATA%\JStream-release-pass\release`. `-Expect` names the
  version the release should report.
- **Nothing of yours is touched by the automatic checks.** Their daemon listens on a free
  port with its own token and log folder, and `APPDATA` points into the run folder for it
  alone. Your settings, projects, recent list, effect packs and stream keys are never read
  or changed, and no output goes live. Two manual items use your own app on purpose: the
  agent check starts `jstream.exe --mcp` and reads your `%APPDATA%\JStream\token` in
  memory only, and the PTZ controller check listens on UDP port 52381 on your LAN
  address, answering only the controller's address. Windows may ask once whether the
  daemon may use the network: allow private networks.
- **Report.** The run folder (`%LOCALAPPDATA%\JStream-release-pass\runs\<time>`) gets
  `report.md`, `results.json`, the daemons' logs, the snapshots and the bench's reports.
  The zip beside it holds the text files and the snapshots, with every token replaced by
  `***`; token files and recordings stay out. The script ends by printing the zip's path
  and one line per item to paste back with it.

| Check | What passes |
|---|---|
| zip checksum | the zip's SHA-256 matches its `.sha256` file |
| package files | `jstream.exe`, the daemon, the CLI, the virtual camera DLL, the plugin host, the browser helper and the UI are all there |
| versions | `jstream-daemon --version` and `jstream-cli version` name `-Expect` |
| daemon starts | the daemon prints its `listening on` line |
| kind.list | it lists every kind in the script's `$KindsExpected` |
| profile.get | `thread_cpu` is on (`jstream-render` and `jstream-frames` missing is a warning: they run only while an output or a contact sheet does), and the views and streams counters are there; a program frame over budget or skipped is a warning |
| snapshot of a browser page | a green HTML page snapshots green |
| snapshot of a display capture | the snapshot isn't one flat colour |
| save, new, open | `collection.new`, `save_as` and `open` round-trip a scene, and `collection.info` names the opened project |
| webcam formats | each webcam lists its formats, and its controls when it has any; no webcam is a warning |
| bench | `jstream-cli bench --scenario all,display` (and `webcam` with one plugged in) passes every default gate; the media scenario runs with `-Media` or a file ffmpeg makes |
| graceful stop | Ctrl-C makes the daemon print `stopped` and exit 0 |

A bench failure blocks the beta; report it with the bench's `summary.md`.

<a id="windows-manual"></a>
### The manual checklist

The manual items are the script's `$ManualItems` table: for each, what to do in
`jstream.exe`, the question it asks, and the issues it checks. Two are functions that
help: one sends an agent's hello to `127.0.0.1:4455` for the ask-before-connecting item,
the other starts a daemon with a PTZ controller endpoint and reads its counters. Before a
beta's pass, the wave owner brings the table, `$KindsExpected` and the default of
`-Expect` in line with the `windows-hardware` checklist for that beta, in a pull request
into the wave.

**You need:** the zip; a second monitor; a webcam; a microphone or any sound playing; the
devices the checklist names (a MIDI keyboard, a DAW with a network-audio plugin, a PTZ
controller or camera); ffmpeg on `PATH` for the bench's media scenario (optional).

<a id="linux"></a>
## Linux: the release pass

`scripts/release-pass.py` checks the `.deb` and the AppImage with nobody at the keyboard,
and writes a report whose first table is the `linux-hardware` checklist, each line
AUTO-PASS, AUTO-FAIL or NEEDS PERSON with the reason. The map from checklist lines to
checks is its `CHECKLIST` table. It needs Python 3.8 or later and nothing to build for the
package checks; ffmpeg and ffprobe for the stream, recording and media checks, and vainfo
for the VA-API check (each skipped, and named, without them); and cargo, with
`--checkout`, for the hardware tests.

```sh
python3 scripts/release-pass.py --deb <the .deb> --appimage <the AppImage> --checkout . --launch
python3 scripts/release-pass.py --installed     # the installed package
python3 scripts/release-pass.py --list          # the checks and the checklist map
```

It takes about twenty minutes the first time, most of it building the hardware tests. The
report is `report.md` in `~/.local/share/jstream-release-pass/runs/<time>`.

| Check | What passes |
|---|---|
| VA-API H.264 encode | `vainfo` lists an H.264 `VAEntrypointEncSlice` (HEVC is noted) |
| deb checksum, AppImage checksum | the SHA-256 matches the `.sha256` file or `SHA256SUMS` beside it; none is a warning |
| deb control | the package is `jstream` and depends on WebKitGTK 4.1 |
| deb chrome-sandbox setuid root | the package lists `browser/chrome-sandbox` as `-rws` and `root/root` |
| deb files, menu entry, AAC notice | the unpacked package has the programs, UI, browser helper and sandbox in `/usr/lib/jstream`, links in `/usr/bin`, the menu entry and icon, and `/usr/share/doc/jstream/NOTICE.txt` naming AAC |
| installed … | the same, for the installed package when `dpkg` lists one, and its `chrome-sandbox` is setuid root on disk; not installed is skipped, since installing needs `sudo` |
| AppImage contents | it unpacks and holds `jstream`, the UI, the browser helper and WebKitGTK's processes, and no `chrome-sandbox` |
| AppImage starts | with `--launch`: it runs for 25 seconds with its own data and config folders, starts WebKitGTK's processes, and opens its window |
| versions | `jstream-daemon --version` and `jstream-cli version` name the package's version (or `--expect`) |
| daemon starts, kind.list, profile.get | as on [Windows](#windows), on the package's programs (`--installed` runs the installed ones, `--root` a folder of them); profile.get only needs `thread_cpu` |
| snapshot of a browser page, of a media file | a green page snapshots green, and a red clip ffmpeg makes snapshots red |
| snapshot of a display capture | only with `--display`: on Wayland it shows the screen picker, so someone must be there |
| save, new, open; webcam formats; bench | as on Windows; the bench runs `all` (and `display` with `--display`, `webcam` with a webcam) |
| going live on VA-API | a second daemon, without the session bus so its test key goes to a file in the run folder, streams 1080p for ten seconds on a hardware-only encoder profile to ffmpeg on `127.0.0.1`; the receiver got H.264 at 1920×1080 and AAC |
| recording to a file, quitting stops outputs | it records for eight seconds, then SIGINT stops the daemon: it prints `stopped` and exits 0, and the MP4 is H.264 and AAC and decodes cleanly |
| hw: … | with `--checkout`: `cargo test -p jstream-platform-linux --features hw-tests -- --ignored`, one row per test; the portal tests and the X11 hotkey test are left out |
| hw+validation: … | the VA-API tests again with Vulkan's validation layer, when it is installed |
| e2e-stream on OpenH264 | with `--checkout`: `cargo xtask e2e-stream --openh264-download` |

The zip beside the report holds the text files and the snapshots, with every token and the
test key replaced by `***`; desktop captures stay out unless `--zip-screenshots` is given.
At the end it removes what it unpacked and the daemons' data folders, unless `--keep` is
given, and prints a `Left on this machine:` line. It exits 1 when a check failed.

<a id="macos"></a>
## macOS

There is no macOS release pass script yet. By hand: check the download's SHA-256
(`shasum -a 256`), mount the disk image (`hdiutil attach -nobrowse`), check the app's
contents and signature (`codesign -dv`), run the bundled `jstream-daemon --version`, and
run the receiver harness from a checkout. The Gatekeeper first open and everything behind
a permission prompt (Screen Recording, Camera, Microphone) need a person. To install a
branch that has no package, use the [one-command installer](../guide/build-from-source.md#installers).

<a id="builds"></a>
## Checks on a build from source

Hardware tests that are not part of a release pass run from a checkout with the
platform's `hw-tests` feature, for example
`cargo test -p jstream-platform-windows --features hw-tests -- --ignored`. The smoke test
of a daemon going live is in [build-from-source.md](../guide/build-from-source.md#smoke),
and going live by hand in [headless.md](../guide/headless.md#live).
