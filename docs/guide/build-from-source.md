# Build from source

Everything builds on Windows, macOS and Linux, and the tests run on fakes. The engine
goes live on Windows, macOS and 64-bit Linux, on each system's own media backends.

<a id="tools"></a>
## Tools

- **Rust through rustup.** `rust-toolchain.toml` pins the version (1.97.0<!--fact:rust-toolchain-->)
  and the `wasm32-unknown-unknown` target the UI needs; rustup installs both on the first
  build.
- **trunk** and the **wasm-bindgen CLI**, for the web UI, at the versions
  `scripts/install-tools.txt` pins. The wasm-bindgen CLI must match the version
  `Cargo.lock` resolves.
- **On Linux:** a C compiler, the Vulkan loader and Mesa's drivers, and the development
  packages for PipeWire, ALSA and libva. The window needs WebKitGTK 4.1's
  (`libwebkit2gtk-4.1-dev` on Debian and Ubuntu, `webkit2gtk4.1-devel` on Fedora).
- **For browser sources:** CMake and Ninja, to build CEF's wrapper.

<a id="build"></a>
## Build and run

Build the UI first, then the app, pointing it at the UI:

```sh
cd crates/jstream-ui && trunk build --release && cd ../..
cargo run --release -p jstream-desktop -- --ui-dir crates/jstream-ui/dist
```

On Linux add `--features webkitgtk` for the window. Browser sources need the `cef`
feature and the browser helper beside the app: on Linux `cargo xtask browser-linux`
builds the helper and CEF's runtime, and on macOS `scripts/mac/build-browser-helper.sh`
does. Without them the app runs and a browser source draws nothing.

The daemon and CLI ([Headless](headless.md)):

```sh
cargo build --release -p jstream-daemon -p jstream-cli
target/release/jstream-daemon --token-file ~/.config/jstream/token --port 4460 \
    --ui-dir crates/jstream-ui/dist
```

Tests: `cargo test --workspace`. On Linux the GPU tests need a Vulkan driver
(`mesa-vulkan-drivers` gives a software one).

<a id="packages"></a>
## Packages

| Package | Command | Where it runs |
|---|---|---|
| Windows zip | `cargo xtask dist` | Windows |
| Linux `.deb`, and the AppImage with `--linuxdeploy` and `--appimage-runtime` | `cargo xtask dist-linux` | Linux (CI uses Ubuntu 24.04) |
| macOS `JStream.app` and `.dmg` | `scripts/mac/bundle-app.sh --exe target/release/jstream --ui-dir crates/jstream-ui/dist` | macOS |

Each command's `--help` lists its options. `bundle-app.sh` signs the app ad hoc; with
`--browser-helper` and `--cef` (from `build-browser-helper.sh`) it also bundles browser
sources. A Mac build is unsigned, so macOS asks for each permission again after every new
build.

<a id="installers"></a>
## One-command installers

`scripts/mac/install.sh` and `scripts/linux/install.sh` build JStream from source on the
machine they run on and install it for the current user, which is handy for testing a
branch that has no package. Each installs what the build needs (Linux asks through `sudo`
for distribution packages, and for Chromium's sandbox helper where the kernel restricts
user namespaces), downloads the UI tools at the versions and SHA-256 sums
`scripts/install-tools.txt` pins, builds the UI and the daemon, and installs a launcher.
Making the sandbox helper setuid root inside a folder the user owns can't stop code that
already runs as that user from swapping the file first, a risk accepted for test installs.

```sh
curl -fsSL https://raw.githubusercontent.com/jeffmhopkins/JStream/main/scripts/linux/install.sh | bash
```

Use `scripts/mac/install.sh` on a Mac. Put `bash -s -- <options>` in place of the final
`bash` to pass options: `--ref <tag or branch>` (default: the newest release with the
installer, else `main`), `--source <dir>` to build a checkout as it is, `--no-open`, and
`--uninstall` (with `--purge` to delete the data folder too). Linux also takes
`--no-browser-sources` and `--no-packages`.

The launcher (**JStream.command** in Applications on macOS, `jstream` and an app-menu
entry on Linux) starts the daemon and opens the web UI in your browser, with the token on
the clipboard for two minutes: paste it as the password, with any user name. On macOS,
permission prompts name Terminal, which runs the daemon. On Linux, `jstream --stop` stops
it. Running the install again updates it.

<a id="smoke"></a>
## The smoke script

`scripts/smoke.ps1` checks a build end to end without a person: it starts the daemon,
creates an output over MCP, sets a key with the CLI, goes live, takes a snapshot, stops,
and checks the events and what arrived. By default it streams to a local `ffmpeg -listen`
sink with a placeholder key, so it sends nothing off the machine. `ffmpeg` and `ffprobe`
must be on `PATH`. It runs on Windows PowerShell 5.1 and PowerShell 7, on Windows and
Linux; on macOS it refuses with exit 2.

```powershell
powershell -ExecutionPolicy Bypass -File scripts\smoke.ps1 -Release
pwsh scripts/smoke.ps1                  # debug build, also on Linux
```

| Option | Meaning |
|---|---|
| `-Release` | Use `target/release` instead of `target/debug` |
| `-NoBuild` | Skip building the daemon and CLI |
| `-Seconds <n>` | How long to stay live. Default 20 |
| `-SinkPort <port>` | The local sink's port. Default 1935 |
| `-RtmpUrl <url> -KeyFile <path>` | Stream to a real server instead of the sink |
| `-OutDir <dir>` | Where the run's files go. Default: a new folder in the temp directory |

Each step prints `PASS`, `FAIL`, `WARN` or `SKIP`, and the script exits 0 when nothing
failed and 1 when something did. On Linux with no H.264 encoder, the live steps are
`SKIP` with the reason and the run still passes. On Windows the daemon can't be sent
Ctrl-C from the script, so check the graceful stop by hand ([Headless](headless.md#live),
step 6). The run's folder keeps the logs, the snapshot and the sink's recording, and also
the run's token file, so don't attach the whole folder to an issue.
