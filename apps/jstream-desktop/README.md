<!-- @doc
id = "CRATE-jstream-desktop"
title = "jstream-desktop"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-desktop

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["apps/jstream-desktop/src/**", "apps/jstream-desktop/tests/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/apps/*"]
-->

The desktop app ([ARCH › Shape](../../docs/ARCHITECTURE.md#shape)): a
[Tauri](https://v2.tauri.app/) window that shows the web UI (`jstream-ui`), with a
`jstream-core` `Engine` running in the same process. The window's UI talks to the engine
over `jstream-server`'s authenticated WebSocket API on `127.0.0.1`, the same one a
browser or the CLI uses, so the UI has one code path
([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)). It ships as `jstream.exe` in the
portable folder ([ADR-0066](../../docs/adr/0066-portable-windows-distribution-v2.md)), and
on macOS as `JStream.app` in an unsigned disk image
([ADR-0144](../../docs/adr/0144-the-desktop-app-on-macos.md)).
Layer 6, an app that links core and server
([ARCH › Crate map](../../docs/ARCHITECTURE.md#crate-map)).

Contents (the window runs on Windows, on WebView2, on macOS, on WKWebView
([ADR-0144](../../docs/adr/0144-the-desktop-app-on-macos.md)), and on Linux with the
`webkitgtk` feature, on WebKitGTK; [ADR-0141](../../docs/adr/0141-desktop-app-on-linux.md)):
- **Startup** (`app.rs`, `main.rs`): the command line, the log file, then the engine,
  its server and the UI bundle. Anything that fails becomes the page the window shows.
- **Engine host** (`host.rs`): the engine (on Windows, macOS and 64-bit Linux a live one,
  wired as the daemon's is, plus the virtual camera on Windows and Linux) and its server on a free port, with a token made fresh
  at each start (with `--mcp`, on a fixed port with the data folder's token file and MCP
  on, the window on a token of its own, and a new agent held until the person answers;
  and with `Network` the paired devices' file, and the TLS network listener opened at
  start when the setting is on); `vcam_status`, whether the
  camera is registered and current.
- **Network access** (`network.rs`): "Allow devices on my network"
  ([ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)), the setting in the
  data folder's `network.json`, the network listener's configuration, and `set_network`,
  the command that saves it and opens or closes the listener at once
  ([ADR-0234](../../docs/adr/0234-network-access-applies-at-once.md)); and "Let devices
  find JStream on my network"
  ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)) in the same
  file, saved and applied by `set_network_announce`.
- **JTunnel** (`jtunnel.rs`): "Receive from JTunnel senders"
  ([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)), the setting and
  its accepted senders and the one live sender in the data folder's `jtunnel.json`,
  starting the engine's JTunnel receiver with the live sender, and `set_jtunnel`, the
  command that saves it and applies it at once.
- **PTZ controllers** (`ptz.rs`): "Accept a PTZ controller"
  ([ADR-0153](../../docs/adr/0153-ptz-controller-idle-stop-counters-and-setting.md)
  §3), the setting with its endpoints and allowed controllers in the data folder's
  `ptz_controllers.json`, opening the engine's controller endpoints from it, and
  `set_ptz_controllers`, the command that saves it.
- **PTZ cameras** (`ptz_cameras.rs`): "Control PTZ cameras"
  ([ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md) decision 1), the
  switch and the machine's camera list in the data folder's `ptz_cameras.json`, giving
  the engine its cameras from it at start (`Engine::start_ptz`), and `set_ptz_cameras`,
  the command that saves it and applies it at once.
- **Global hotkeys** (`hotkeys.rs`, wired in `host.rs` on Windows, macOS, X11 and Wayland): hears the bound
  chords while another application has the focus and runs their actions
  ([Design](#design)). Tested with a fake listener on every platform.
- **UI scheme** (`ui.rs`): serves the UI bundle from a folder to the webview, or the
  page that says why the app couldn't start.
- **Update check** (`updates.rs`): answers `GET /jstream-update-check` with GitHub's
  public releases list, or a short error. The page cannot choose the address. The
  request sends no body, token or version. Tested without the network.
- **Bootstrap script** (`bootstrap.rs`): hands the page the engine's URL and token,
  the virtual camera's status, the default project's folder (so a picked file under it
  can be stored relative to the collection), whether "Allow devices on my network" is on,
  `browse`, which opens a native dialog, and `allowNetwork`, which saves that setting,
  "Let devices find JStream on my network" with `setAnnounce`, which saves it,
  the JTunnel setting as it was at start with `setJtunnel`, which saves it, the PTZ
  controller setting with `setPtz`, the PTZ camera list with `setPtzCameras`,
  `saveScreenshot`, `openSaved` and `showSaved`, the screenshot commands,
  `setZoom`, which zooms the window for the UI scale, `answerClose`, which answers a close
  held over unsaved changes, `drop_script`, the event that tells the page about files
  dragged onto the window, and `close_script`, the one that asks it about such a close.
- **Close guard** (`closing.rs`,
  [ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)): holds the
  main window's close while the project has unsaved changes, and takes the page's
  answer (`answer_close`: close, discard or cancel); a second close while the page is
  asked goes ahead.
- **The person's folders** (`folders.rs`, `screenshots.rs`;
  [ADR-0163](../../docs/adr/0163-projects-and-screenshots-in-the-persons-folders.md)):
  the default project in `Documents\JStream`, which `host::startup_project` moves the
  old `collection.json` from the data folder to once, and screenshots saved in
  Downloads, never replacing a file, with the commands that open a saved one or show it
  in its folder; and a portable app's own webview profile, in its data folder
  ([Usage](#usage)).
- **Browser sources** (`browser.rs`, Windows, macOS and 64-bit Linux with the `cef`
  feature): the CEF backend the engine opens `browser` sources' pages in; on macOS its
  helper is in the app bundle ([ADR-0157](../../docs/adr/0157-browser-sources-on-macos.md)),
  on Linux beside the app ([ADR-0158](../../docs/adr/0158-browser-sources-in-the-linux-app.md)).
- **Window** (`shell.rs`, Windows, macOS, and Linux with `webkitgtk`): the Tauri window, its navigation guard, the
  projector windows the UI opens, the links it hands to the system browser (the
  project's pages, and Cisco's OpenH264 licence; `links.rs`, which builds and is
  tested everywhere), shutdown, and the commands the page may call: a native file,
  save or folder dialog (`pick.rs`; on Linux the FileChooser portal's, on macOS AppKit's
  panels), saving the
  network setting (`network.rs`), the JTunnel setting (`jtunnel.rs`), the PTZ
  controller setting (`ptz.rs`) and the PTZ camera list (`ptz_cameras.rs`), and saving, opening and showing a screenshot
  (`screenshots.rs`); and the main window's drags of files from the desktop, passed on
  to the page as `bootstrap::drop_script` events ([Design](#design)).
- **Log file** (`logs.rs`), in the data folder `jstream-platform`'s `paths` module finds:
  a new user-only file at each start, through `create_private_file` on Windows and
  `jstream-crash`'s `create_new` elsewhere, with the last starts' logs moved aside and
  kept ([Usage](#usage)).
- **Crash reports**: `jstream-crash`'s panic hook, which writes a redacted report beside
  the log file, and on Windows a minidump for a native crash
  ([ADR-0258](../../docs/adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md))
  (none for a panic on a thread in `jstream_core::HANDLED_PANIC_THREADS`,
  an effect-pack load the engine catches and logs, #999), and its `Redacting` key store wrapper, which registers each stream key
  with the redaction.
- **Tests** (unit tests in each module, run on every platform: the server behind the
  token and the webview's origin, the bundle's paths, types and CSP, the bootstrap
  script's escaping, the command line, the virtual camera's status values, the
  capped log file (user-only, checked on Unix, and the last starts' logs kept), the update check's request and the
  replies it gives a releases list, a rate limit and a malformed message, the network
  setting (off until saved on, user-only, off when malformed; announcing on until saved
  off, each switch keeping the other), the JTunnel setting (off
  until turned on, user-only, a refused sender never saved, off when malformed, a
  sender's MIDI running no bindings until its `midi` is on), the network listener and
  pairing it turns on, the UI folder inside a macOS app, the control token registered
  for redaction, the default project's path, its move from the data folder with its
  stream keys and recent-list place, and a screenshot's name, its never-replacing save
  and the files Open and Show in folder accept; the crash hook's own
  tests are `jstream-crash`'s), and one integration test, `tests/delay_load.rs` (Windows MSVC
  only), which reads the built `jstream.exe`'s PE headers to check that each Media
  Foundation DLL `build.rs` delay-loads is delay-loaded and none is a load-time import,
  and `tests/webkitgtk.rs` (Linux with `webkitgtk`, ignored without a display and the
  UI bundle; CI's `desktop-linux` job runs it on Xvfb), which opens the window and reads
  the log file to check that WebKitGTK loaded the UI, the UI connected to the engine with
  its token and the X11 global hotkeys started. The Browse portal's request and answer
  are tested in `jstream-platform-linux`.

Not here yet: signing and notarising the macOS app (ADR-0063's question 1;
`scripts/mac/bundle-app.sh` takes an identity when there is one), Linux packages, the
virtual camera's optional registration and unregistration modes (`jstream.exe --register-vcam`, which
`jstream-daemon` provides for now), a native dialog when WebView2 is missing, renewing the network
certificate from the app (the daemon's `--lan-renew` renews the same file), and browser sources in a default build
(the `cef` feature is off). `cargo xtask dist` builds the portable folder, and
`cargo xtask dist-linux` the Linux `.deb`, which installs `jstream` in the application menu
with browser sources on (it builds with `cef` and carries the browser helper), and, given
linuxdeploy, an AppImage of the app
([ARCH › Packaging](../../docs/ARCHITECTURE.md#packaging)).

<a id="usage"></a>
## Usage
<!-- @section
covers = ["apps/jstream-desktop/src/main.rs", "apps/jstream-desktop/src/app.rs", "apps/jstream-desktop/src/logs.rs", "apps/jstream-desktop/Cargo.toml"]
-->

On Windows or macOS, with the UI built first:

```sh
cd crates/jstream-ui && trunk build --release && cd ../..
cargo run -p jstream-desktop -- --ui-dir crates/jstream-ui/dist
```

On macOS, `scripts/mac/bundle-app.sh` then makes `JStream.app` and its disk image from
a release build: the UI goes in the app's `Contents/Resources/ui`, where the app looks
for it, and the bundle is ad-hoc signed
([ADR-0144](../../docs/adr/0144-the-desktop-app-on-macos.md)). `--sign <identity>` signs
it with a Developer ID and the hardened runtime (`entitlements.plist`) instead, and
`--notarize <profile>` also notarises the image, once there is an Apple Developer account
(ADR-0063's question 1). The after-review `macos-app` job builds the image and starts the
app from it.

```sh
cargo build --release -p jstream-desktop
scripts/mac/bundle-app.sh --exe target/release/jstream --ui-dir crates/jstream-ui/dist
open dist/JStream.app
```

With browser sources ([ADR-0157](../../docs/adr/0157-browser-sources-on-macos.md)), build
the app with `cef`, and the browser helper with CEF (its build downloads the pinned CEF
and builds its wrapper, so CMake and Ninja must be on the path), then hand both to the
script: it puts the helper beside the app, CEF's framework and the helper apps CEF's
subprocesses run from in `Contents/Frameworks`, and signs them ad hoc from the inside
out. The after-review `macos-app` job builds it this way and opens a page through the
bundled helper.

```sh
cargo build --release -p jstream-desktop --features cef
cef=$(scripts/mac/build-browser-helper.sh)
scripts/mac/bundle-app.sh --exe target/release/jstream --ui-dir crates/jstream-ui/dist \
  --browser-helper target/release/jstream-browser-helper --cef "$cef"
```

A downloaded image is blocked by Gatekeeper the first time: allow it in System Settings ›
Privacy & Security. Each new build asks again for the camera, microphone, screen
recording and Accessibility, and for the Keychain, because it isn't signed with a stable
identity (ADR-0063's consequences).

On Linux the window needs WebKitGTK 4.1's development package
(`libwebkit2gtk-4.1-dev` on Debian and Ubuntu, `webkit2gtk4.1-devel` on Fedora) and the
`webkitgtk` feature:

```sh
cargo run -p jstream-desktop --features webkitgtk -- --ui-dir crates/jstream-ui/dist
```

The binary is `jstream` (`jstream.exe`). It opens a window on the UI and connects it to
its engine at once, with no connect form: `jstream-server` takes the token from the
WebSocket subprotocol the UI offers ([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)).
If the connection is refused, the window shows the connect form with that error.
Closing the window stops the engine.

| Option | Meaning |
|---|---|
| `--ui-dir <folder>` | The UI bundle (`trunk build`'s `dist`). Default: the `ui` folder beside the exe, or in a macOS app the one in `Contents/Resources`. |
| `--no-vcam` | Run without the virtual camera: a `virtual_cam` output can't start. On Linux the camera writes to a v4l2loopback device the user loads (ADR-0156); macOS has no virtual camera, so it changes nothing there. |
| `--mcp` | Let agents in: listen on `127.0.0.1:4455` with the data folder's `token` file, and serve MCP at `/mcp` (see **Agents** below). Off by default. |
| `--port <port>` | With `--mcp`, the port instead of 4455. Without `--mcp` it is refused. |

**Browser sources** need the `cef` feature (`cargo run -p jstream-desktop --features
cef`) and the sandboxed browser helper in the `browser` folder beside `jstream.exe` (or
next to it, in a build folder): CEF's bootstrap exe renamed `jstream-browser-helper.exe`,
`jstream-browser-helper.dll` and CEF's runtime files
([ADR-0048](../../docs/adr/0048-sandboxed-browser-helper.md),
[the helper's README](../jstream-browser-helper/README.md#purpose)). The app itself
doesn't build or link CEF, so it starts without them; a `browser` source fails to open
until they are there. On macOS the helper is in the app bundle instead, beside the app,
with CEF's framework and helper apps in `Contents/Frameworks`, as
`scripts/mac/bundle-app.sh` lays them out (above). The feature is off by default, because
only Windows and macOS have the backend in the app; the portable zip and the macOS
bundle turn it on and ship the helper
([ARCH › Packaging](../../docs/ARCHITECTURE.md#packaging)). Without it, a `browser`
source draws nothing. CEF's cache is the data folder's `cef`
folder, and its log `logs\cef.log`.

- **Data folder.** `%APPDATA%\JStream`, the daemon's too. When a file named `portable`
  sits beside the exe, a `data` folder beside the exe instead, so the app can run from
  a USB stick ([ADR-0066](../../docs/adr/0066-portable-windows-distribution-v2.md)). Both
  hosts find it through `jstream-platform`'s `paths` module
  ([jstream-platform › Purpose](../../crates/jstream-platform/README.md#purpose)).
- **The webview's profile** holds what the UI keeps in browser storage, such as the
  layout and the open show. An installed app uses the platform's default (on Windows
  `%LOCALAPPDATA%\dev.jstream.desktop\EBWebView`), shared by every installed copy as
  their data folder is. A portable app keeps its own in the data folder's `webview`
  folder (`folders::webview_profile`), for the main window and its projectors alike, so
  a portable copy beside an installed one neither starts with its layout nor changes it.
- **The collection** is the project opened most recently, from
  `recent-collections.json` in the data folder, if it still loads, and otherwise the
  default project, `Documents\JStream\My project.json` (`~/Documents/JStream` on macOS
  and Linux), created the first time with nothing in it but the prototype's four sample
  labels ([ADR-0163](../../docs/adr/0163-projects-and-screenshots-in-the-persons-folders.md)).
  A portable app, or one with no Documents folder, keeps `collection.json` in the data
  folder instead. An app that saved there before moves that file to the default
  project's path the first time it starts, with its stream keys and its place in the
  recent list, and keeps the old file as `collection.json.moved`
  (`host::startup_project`, `Engine::move_collection_file`). New project… and Save
  project as… start beside the open project, so in Documents too. It is written only
  when the person saves it (File › Save project, Ctrl+S,
  [ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)); until then
  the engine keeps the changes in `recovery` in the data folder, and a start after a
  crash restores them, unsaved. A client switches projects with `collection.open`,
  `collection.new` and `collection.save_as`
  ([ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md)); the publish opener
  reads a stream key under the open project's name for it (`Engine::stream_key_name`).
- **Screenshots** (Screenshot (scene) and Screenshot (source)) are saved by the app in
  Downloads, never replacing a file (`name (2).png` when the name is taken), and the
  toast says where, with Open and Show in folder (`folders.rs`, `screenshots.rs`). The
  window's `save_screenshot`, `open_saved` and `show_saved` commands, granted by the
  `screenshots` capability to the main window only, do it; the last two open only a file
  the app saved in this run.
- **Effect packs** are the pack folders in the data folder's `effects`, the folder the
  daemon watches by default: the engine loads them at start and reloads them when they
  change (`Engine::watch_effect_packs`,
  [jstream-core › Design](../../crates/jstream-core/README.md#design)).
- **The workspace layout** (the dock and saved layouts) is kept in `ui-settings.json` in
  the data folder, the file the daemon keeps it in too, so the window and a browser of
  the daemon show the same layout
  ([ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)).
- **The warm scenes** budget (Settings › General › Keep ready, `studio.set_warm`,
  ADR-0117 §7) is kept by the engine in `warm-scenes.json` in the data folder
  (`Engine::with_warm_file`, in `startup_collection`), the file the daemon names too, so
  it holds whatever project opens.
- **The 3D rendering switches** (Settings › 3D rendering, `studio.set_rendering`,
  [ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)) are
  kept by the engine in `rendering.json` in the data folder
  (`Engine::with_rendering_file`, in `startup_collection`), the file the daemon names
  too, so they hold whatever project opens.
- **Recordings** ([ADR-0262](../../docs/adr/0262-a-recording-output-records-into-a-folder.md)):
  a folder recording output with no folder of its own records into `JStream` in the
  person's Videos folder (the shell's known folder on Windows,
  `Engine::with_recordings_folder`, in `startup_collection`), and the last recording's
  encoding is kept in `last-recording.json` in the data folder
  (`Engine::with_last_recording_file`), the file the daemon names too, so a recording in
  any project takes the settings last recorded with.
- **Logs.** `logs\jstream-desktop.log` in the data folder, a new, user-only file at each
  start (a protected DACL for SYSTEM and the user on Windows, mode `0600` on Unix, in a
  folder created `0700`, #780), capped at 10 MiB. The last 4 starts' logs are kept
  beside it as `jstream-desktop.1.log` (the newest) to `jstream-desktop.4.log`, so a
  problem's log survives reopening the app; on Unix they are kept `0600` too. It is
  filtered by `RUST_LOG` (default `info`). A debug build also logs to its console; a release build has no console window. The audit log goes in the same
  folder, as the daemon's does. The token is never logged.
- **Crash reports.** A panic writes `logs\crash-<UTC time>-<pid>-<n>.txt` in the data
  folder; the newest 10 are kept. An effect pack whose shader panics the validator
  writes none (unless its load thread can't start): it is logged as a pack that failed
  to load. Nothing is uploaded
  ([R-SEC-004](../../docs/RULES.md#R-SEC-004)).
- **When it can't start** (no data folder, Media Foundation missing, the collection
  file unreadable, no UI bundle), the window shows what went wrong and the log has the
  details. An unknown command-line argument is shown the same way.
- **Agents (`--mcp`).** The app then lets outside clients in as the daemon does
  ([ADR-0006](../../docs/adr/0006-mcp-full-access.md)): it listens on
  `127.0.0.1:4455` (or `--port`), takes its token from `token` in the data folder,
  created user-only the first time and reused after
  (`jstream_server::token_file`, [jstream-server › Purpose](../../crates/jstream-server/README.md#purpose)),
  and serves MCP's streamable-HTTP transport at `http://127.0.0.1:4455/mcp`. An MCP client
  launches `jstream-cli.exe --url ws://127.0.0.1:4455 mcp` from the same folder with
  `JSTREAM_TOKEN_FILE` naming that file, or posts to `/mcp` with the token as a bearer
  token ([Getting started › Connect an agent](../../docs/GETTING-STARTED.md#agents)). The
  window uses the same token. The log names the endpoint and the token file, never the
  token. A port in use stops the start with a page that says to pass `--port`. Pairing
  stays off unless network access is on.
- **Devices on the network.** Settings › Devices › "Allow devices on my network" (off
  until turned on) saves `network.json` in the data folder and applies at once
  ([ADR-0234](../../docs/adr/0234-network-access-applies-at-once.md)). On, the app also listens on every interface on port 4456 (the daemon's
  `--lan` port), TLS only, admitting paired devices only
  ([ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)), announces itself on
  mDNS unless "Let devices find JStream on my network", just under it, is off
  ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)), and pairs devices:
  Settings › Devices then opens a pairing code and shows the addresses to open and the
  certificate's fingerprint to compare. The certificate (`token.tls`, made the
  first time) and the paired devices (`token.devices`) are kept beside the `token` file, the daemon's
  files, so the two share them. When the port is in use (a daemon with `--lan`), the
  listener doesn't open, the log says why, and Settings › Devices says devices can't
  connect. Windows may ask to let JStream through its firewall the first
  time, and on a network marked Public it blocks other devices. Turning the setting off
  closes the listener at once, ending the devices' sessions, and keeps the paired
  devices, which work again when it is turned back on: revoke them on the same page to
  end their access for good.
- **JTunnel senders.** Settings › JTunnel › "Receive from JTunnel senders" (off until
  turned on) and its list of accepted senders, each a tunnel name and the address and
  port it sends from (`192.168.1.5:9000`, a private IPv4 address), save `jtunnel.json`
  in the data folder and apply at once, with no restart. Several senders may be accepted, but one is
  live at a time ([ADR-0221](../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)): Make live switches, and a sender accepted becomes live. The
  readers that name no input (what Learn and Map make for a JTunnel source) follow
  whichever sender is live. On, the app receives the live
  sender's audio and MIDI as the daemon's `--jtunnel-accept` does
  ([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)), and the DAW state of
  each, unless its "Use this sender's state" is unticked, as `--jtunnel-no-state` does
  ([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)), lets a
  sender's MIDI run the collection's MIDI action bindings only once its "Use this
  sender's MIDI" is ticked, as `--jtunnel-midi` does (off by default,
  [ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)), and lists the
  senders that answer on the network, each not yet accepted with Accept…, which asks
  before adding it (so turning it on with no sender is how to find the first one). The page shows why a sender was refused, whether the live sender's audio is
  arriving, and the receiver's counts (concealed, late, malformed, restarts and the rest), and the log names the
  senders at start.
- **PTZ controllers.** Settings › Devices › "Accept a PTZ controller" (off until turned
  on), its endpoints (an address and port of this machine on the LAN, a transport, a
  VISCA address and what it drives: Program, Preview or one scene) and its allowed
  controller addresses save `ptz_controllers.json` in the data folder; they apply at
  the next start. On, a VISCA joystick or control app at an allowed address drives
  scene cameras as the daemon's `--ptz-controller` lets it
  ([ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md)). The page
  shows why an endpoint was refused, and the log names the endpoints at start.
- **PTZ cameras.** Settings › Devices › "Control PTZ cameras" (off until turned on) and
  its cameras (a name, a LAN address and port, a transport and a VISCA address) save
  `ptz_cameras.json` in the data folder, and apply at once: the engine drives the heads
  listed, as the daemon's `--ptz-camera` lets it
  ([ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md)), from the PTZ
  panel, scene shots, hotkeys and mappings. The page shows why a camera was refused,
  and the log names the cameras when they start.
- **Going live** works as in the daemon: create an RTMP(S) output, set its stream key
  (kept in Windows Credential Manager; on Linux in the Secret Service, else a `0600`
  file, [ADR-0071](../../docs/adr/0071-linux-secret-store.md); on macOS in the login
  keychain) and start it.
- **The virtual camera.** Add a "Virtual camera" output in the outputs panel and start
  it: other apps then see the program as the webcam *JStream Virtual Camera*. The
  camera must be registered once, with `jstream-daemon --register-vcam` from the same
  folder (one administrator prompt); the panel says whether it is, as the app read it
  at start, so restart the app after registering. `--no-vcam` turns the camera off.
- **On Linux** the data folder is `$XDG_DATA_HOME/jstream` (else
  `~/.local/share/jstream`), the daemon's too. The virtual camera writes to a
  v4l2loopback device, which the user installs and loads once
  ([ADR-0156](../../docs/adr/0156-linux-virtual-camera-through-v4l2loopback.md)); the app
  never runs anything as root, and a start without a device is refused with the
  commands to run. Browser sources need the `cef` feature, which the `.deb`
  and the AppImage are built with, and the helper's `browser` folder beside the app
  ([ADR-0158](../../docs/adr/0158-browser-sources-in-the-linux-app.md)). Browse opens the desktop's own
  dialog through the FileChooser portal, so `xdg-desktop-portal` and a backend for the
  desktop must run, as screen capture needs anyway.
- **On macOS** the data folder is `~/Library/Application Support/JStream`, the daemon's
  too. There is no virtual camera. Browser sources work in a bundle built with them
  (ADR-0157): their pages run in the helper inside `JStream.app`, CEF's cache is the data
  folder's `cef` folder and its log `logs/cef.log`. Browse opens AppKit's open
  and save panels. Global hotkeys' keys need no permission; a wheel chord, bound while a
  follow camera is live, asks for the Accessibility permission the first time, and until
  it is granted in System Settings › Privacy & Security › Accessibility wheel chords are
  heard only while JStream has the focus. The log says so, and so does each wheel
  chord's chip in the Inspector, from the page global's `wheelFocusOnly`, which the app
  sets at start when `jstream_platform_macos::wheel_needs_accessibility` (a check that
  doesn't ask) finds the permission missing.
- **Elsewhere**, and on Linux without `webkitgtk`, the binary prints that it has no
  window there, how to build one on Linux, and to use the daemon, and exits 1.

<a id="design"></a>
## Design
<!-- @section
covers = ["apps/jstream-desktop/src/**", "apps/jstream-desktop/build.rs", "apps/jstream-desktop/media_foundation.rs", "apps/jstream-desktop/tests/delay_load.rs", "apps/jstream-desktop/tauri.conf.json", "apps/jstream-desktop/Info.plist", "apps/jstream-desktop/entitlements.plist", "scripts/mac/bundle-app.sh"]
depends_on = ["docs/adr/0045-leptos-web-ui.md", "docs/adr/0066-portable-windows-distribution-v2.md", "docs/adr/0144-the-desktop-app-on-macos.md", "docs/RULES.md#R-SEC-001", "docs/RULES.md#R-SEC-002"]
-->

- **The engine behind the API.** The engine is served on `127.0.0.1`, on a port the OS
  picks, behind a 32-byte random token made at each start and kept only in memory: no
  token file, and no other client can connect. MCP is off. With `--mcp`
  (`host::Agents`) the server binds `127.0.0.1` on a fixed port (`--port`, 4455 by
  default), takes the token from
  the data folder's token file through `jstream_server::token_file`, the daemon's
  code, so it has the same checks (user-only, refused otherwise), and turns MCP on
  (`ServerConfig::mcp`), so agents and the CLI connect with that file. The window does
  not use that file's token: it gets a second token, made at each start and kept only in
  memory (`ServerConfig::ui_token`), so the server can tell the person's window from an
  agent. The server asks before a new agent connects (`ServerConfig::ask_agents`, the
  General page's "Ask before connecting" toggle, on unless turned off): an agent's
  first hello waits until the window's prompt is answered, and the agents the person
  always allows are kept in a user-only file beside the token file
  (`jstream_server::token_file::approvals_file`), listed and removed on the Settings
  dialog's Devices page. It is a notice with a veto, not a control: anything that can
  read the token file can still act as the person
  ([ADR-0131](../../docs/adr/0131-ask-before-a-new-agent-connects.md)). The server accepts the
  webview's origin besides its own (R-SEC-002); every connection still presents the
  token. The window needs no pairing, so unless "Allow devices on my network" is on the
  server pairs no device (`ServerConfig::pairing` off): `pairing.start`, `device.list`
  and `device.revoke` answer `unsupported`, `jstream-ui`'s pairing panel says no device
  can pair, and there is no pairing page or device cookie
  ([ADR-0047](../../docs/adr/0047-browser-pairing-page-and-device-cookie.md)). The
  server still answers `ui_settings.get` and `ui_settings.set`, keeping them in the data
  folder's `ui-settings.json` (`Host::start`'s `ui_settings`,
  [ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)). On Windows the engine is live with the same wiring as the daemon (OS backends,
  keys in Credential Manager, an RTMP(S) publish opener), and on 64-bit Linux too
  (`LinuxBackends`, keys in the Secret Service or its `0600` file, the ScreenCast
  portal's restore tokens in the data folder's `capture-tokens`, and
  `LinuxProcessCpu` and `LinuxThreadCpu` for the readouts below), and on macOS too
  (the daemon's `macos_backends`: no virtual camera, the engine's device on Metal through
  `MetalGpu`, keys in the Keychain, `MacosProcessCpu` and `MacosThreadCpu`);
  elsewhere it has no backends.
  Everywhere it watches the data folder's `effects` for effect packs
  (`Engine::watch_effect_packs`) and starts the engine's stats heartbeat, so the header's readout shows the
  engine's load while nothing is live, and on Windows it hands the engine
  `WindowsProcessCpu` for that readout's CPU share, `WindowsProcessGpu` (when the
  GPU Engine counters open) for its GPU share, `WindowsThreadCpu` for
  `profile.get`'s threads and `WindowsThreadPriority` for the render and mixer threads'
  MMCSS tasks ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §8).
  On Windows it also scans the CLAP audio plugins on a worker thread, as the daemon
  does ([ADR-0035](../../docs/adr/0035-clap-plugins-out-of-process.md)), each file in a
  `jstream-plugin-host.exe` started from beside the app, so they show in Settings ›
  Audio plugins and Add filter; elsewhere the engine says "CLAP audio plugins are available on Windows."
  When the app exits, the server closes its connections and the engine stops, each
  step against a deadline (`Host::stop`): the server gets 3 s, its runtime's last tasks
  1 s, and the engine 5 s, let go of on a thread of its own so the wait can end. A step
  past its deadline is logged and left behind, and the app exits anyway; on Windows the
  browser helper's job ends its processes with the app's. Every step logs a `shutdown:`
  line with how long it took (as do the window's close and the PTZ endpoints), the
  browser helper logs when it is asked to exit and when it has, and a pipeline thread
  that takes 250 ms or more to stop is logged by name, so the log's last lines name what
  an exit waited on (#1564).
- **Network access** (`network.rs`, [ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)
  decision 1). The setting is `{"allow": true}` in the data folder's `network.json`,
  written user-only and replaced whole; a missing, unreadable or malformed file is off.
  Only the person changes it: the page calls `allowNetwork`, which invokes the Tauri
  command `set_network`, granted to the main window by the `network` capability and to
  nothing else. It is not a UI setting (`ui_settings.set`), because any engine client
  (an agent with `--mcp`, a paired device) can write those, and widening who can reach the
  engine is the person's choice. It is read at start, and the command applies a change
  at once: it saves it, then opens or closes the listener through the host's
  `NetworkSwitch` (`network::Setting`), answering why the listener couldn't open, if it
  couldn't ([ADR-0234](../../docs/adr/0234-network-access-applies-at-once.md)).
  `{"announce": false}` in the same file turns off announcing the listener
  on mDNS ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)):
  on unless that, saved the same way by `setAnnounce` and the command
  `set_network_announce`, which the same capability grants. Each save keeps the other
  key. `Host::start` always gets a `Network` with `device_file` beside the token file,
  and pairing off; the server pairs while the network listener is open, so the loopback
  listener (which the window uses) then opens codes and `pairing.start` names the
  network listener's addresses and fingerprint (protocol 0.97). With the setting on, the
  `Network` also carries the listener to open at start: `0.0.0.0:4456`, announced
  unless turned off, with the certificate from `jstream_server::identity` (made the
  first time, kept when its names are out of date, with a warning in the log, never
  renewed silently). The host opens it through the server's `NetworkSwitch` after
  binding, and keeps the switch, which `network::Setting` uses to switch it later. A
  certificate that can't be used, or a listener that can't open (most likely its port
  in use), is logged and the app runs without network access. The page is told whether
  the listener opened (`networkOpen`), so Settings › Devices says when the setting is on
  but devices can't connect, and `allowNetwork` answers the same when switched on.
- **JTunnel** (`jtunnel.rs`, [ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)
  decisions 1 and 3). The setting is `{"on": true, "accepted": [{"name": "Bitwig",
  "address": "192.168.1.5:9000", "state": true, "midi": false}], "live": "Bitwig"}` in the data folder's `jtunnel.json`
  (`live` names the one sender received from, [ADR-0221](../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md); left out, or naming a sender no
  longer accepted, the first accepted is live)
  (`state` is "Use this sender's state",
  [ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md) decision 1, on
  when left out, as for a newly accepted sender, so a file from before it reads as on;
  `midi` is "Use this sender's MIDI", ADR-0123 decision 3, off when left out), per machine
  and never in the collection, so opening a collection never turns it on. It is written
  user-only (a leftover temporary file is removed first, so it never keeps another
  mode) and replaced whole, and only once the engine would take it
  (`AcceptedSender::new`, `JtunnelSetup::new`), so a refused sender is never saved; a
  missing, unreadable or malformed file is off. As with network access, only the person
  changes it: the page calls `setJtunnel`, which invokes the Tauri command
  `set_jtunnel`, granted to the main window by the `jtunnel` capability and to nothing
  else, never a protocol call an engine client could make. It is read at start, after
  the engine's backends, whose media clock stamps the arrivals, and applied again each
  time `set_jtunnel` saves it, so no change needs a restart (`apply`): on, the app calls
  `Engine::start_jtunnel` with the live sender alone, every accepted one still checked
  (none is fine: the receiver then
  only finds senders, `jtunnel.senders`, protocol 0.114), which replaces a receiver
  already running, so a sender accepted, removed, or with its state turned off takes
  effect at once; off, `Engine::stop_jtunnel`. A refused setting or a socket that can't
  be bound is logged and the app runs without the receiver. Off, no JTunnel socket is
  open. The command holds only a weak handle on the engine, so the host still lets it
  go last at exit.
- **PTZ controllers** (`ptz.rs`,
  [ADR-0153](../../docs/adr/0153-ptz-controller-idle-stop-counters-and-setting.md) §3,
  ADR-0123 §5). The setting is `{"on": true, "endpoints": [{"address":
  "192.168.1.20:52381", "transport": "visca_ip", "visca": 1, "target": "program"}],
  "allow": ["192.168.1.50"]}` in the data folder's `ptz_controllers.json`, kept as the
  JTunnel setting is: per machine, user-only, replaced whole, and saved only once the
  engine would take it (`PtzController::new`, `PtzControllerSetup::new`), even while
  off; a missing, unreadable or malformed file is off. Only the page's `setPtz` saves
  it, through the Tauri command `set_ptz_controllers`, which the `ptz` capability grants
  to the main window and nothing else. At start, on with at least one endpoint, the app
  calls `Engine::start_ptz_controllers` and keeps the handle until it exits, closing the
  endpoints first so their drives stop; a refused setting or a port that can't be bound
  is logged and the app runs without them. Off, no endpoint socket is open.
- **PTZ cameras** (`ptz_cameras.rs`,
  [ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md) decision 1,
  [ADR-0146](../../docs/adr/0146-ptz-cameras-shots-and-actions.md) §1). The setting is
  `{"on": true, "cameras": [{"name": "Wide", "address": "192.168.1.40:52381",
  "transport": "visca_ip", "visca": 1}]}` in the data folder's `ptz_cameras.json`, kept
  as the PTZ controller setting is: per machine, user-only, replaced whole, and saved
  only once the engine would take it (`PtzCamera::new`, `PtzSetup::new`), even while
  off; a missing, unreadable or malformed file is off. Only the page's `setPtzCameras`
  saves it, through the Tauri command `set_ptz_cameras`, which the `ptz` capability
  grants to the main window and nothing else. At start, and again on each save, the app
  gives the engine the list (`Engine::start_ptz`, an empty one while off), which
  replaces the running heads at once; a socket that can't be opened is logged at start,
  and on a save the page is told the list was saved but didn't apply. The command holds
  only a weak handle on the engine, as `set_jtunnel` does.
- **Hotkeys while another app has the focus.** On Windows, macOS and Linux the host hears the
  collection's bound chords while another application has the focus
  ([ADR-0112](../../docs/adr/0112-assignable-camera-zoom-bindings.md) §5 and §6, #1188).
  `hotkeys.rs` opens its own session on the engine (`jstream-desktop hotkeys` in the
  audit log, `jstream_protocol::HOTKEYS_CLIENT_NAME`, which the Agent activity panel
  leaves out as the user's own), reads the bindings from `state.get` and reads them again after each
  `state.changed`, so a chord bound or cleared from any client is heard or let go at
  once. `jstream_platform_windows::GlobalHotkeys` registers exactly those chords with
  `RegisterHotKey` on its own thread (a wheel chord with a low-level mouse hook,
  `WH_MOUSE_LL`, installed on that thread only while one is set), and on Linux `jstream_platform_linux::GlobalHotkeys`
  grabs them on the X root window with `xcb_grab_key` (a wheel chord with
  `xcb_grab_button` on button 4 or 5). On macOS `jstream_platform_macos::GlobalHotkeys`
  registers keys with Carbon's `RegisterEventHotKey` on the main thread (it needs no
  permission; `set` waits for the main thread, so it runs off it, as `hotkeys.rs` calls
  it) and hears a wheel chord with a Quartz event tap on scroll events, on a thread of
  its own, installed only while one is set. The tap needs the Accessibility permission,
  asked for the first time a wheel chord is set; without it `set` returns the wheel
  chords with that reason, which is logged, and they are heard only while JStream has
  the focus. So the app never sees any other key; each chord is registered once, and a
  press runs every action bound to it, in bind order, as `action` calls from that
  session, carrying on past one that fails
  ([ADR-0208](../../docs/adr/0208-several-actions-per-key-or-trigger.md)), and nothing it
  hears is kept or sent anywhere else. A registered chord goes to JStream even while
  its window has the focus, so the page doesn't run it twice. A chord another
  application holds already is logged and heard only while JStream has the focus. The
  UI setting `hotkeys.global` turns it off (`false`; on otherwise), read through
  `Server::ui_settings`; the UI's Settings dialog shows it in the app. Every chord is
  let go when it is turned off and when the app stops. Wheel chords (ADR-0112 §3) are
  registered only with a listener that hears the wheel, which today is Windows', macOS'
  and X11's, and only
  while a follow camera is live: while the scene on program or on preview, or the scene
  it is a keyframe scene of, has one, as `state.get` and `studio.get` say, kept up from
  `state.changed` and `studio.changed` (§5). A grabbed wheel chord is consumed, so the
  application under the pointer doesn't zoom too; the rest of the time it isn't grabbed
  and the wheel passes through untouched. On Windows the hook, and on macOS the tap,
  swallows a turn only when its modifiers are exactly a registered chord's, in its
  direction, and counts one press per notch of 120 (`WHEEL_DELTA`; a Mac mouse's line is
  a notch, a trackpad's points count 120 a notch), adding up a high-resolution wheel's
  parts; any other turn passes on. Wayland has no grab, so on a Wayland
  session the host asks the compositor through the GlobalShortcuts portal instead
  (`jstream_platform_linux::PortalHotkeys`): each set of chords opens a new portal
  session and binds one shortcut per chord, its id the chord and its preferred trigger
  the same chord in the shortcuts format (`CTRL+SHIFT+a`). The desktop shows its own
  confirmation and may let the person pick other keys; whatever they pick, an
  activation names the chord, which runs its binding. Only the portal's own bus
  connection is heard. Declined, or on a desktop without the interface, the hotkeys
  are heard only while JStream has the focus, and the log says so. Wheel chords can't
  be shortcuts, so on Wayland they are heard only while the page has the focus
  (`Host::global_wheel` is false). The page is told when wheel chords are focus-only
  (`wheelFocusOnly`: macOS without Accessibility, or no listener that hears the wheel,
  Wayland's included), and the Hotkeys list marks each wheel chord "focus only". The
  listeners run in the Linux window (`webkitgtk`), and the log says when one started.
- **The UI is read at run time.** The app registers its own URL scheme, `jstream`, and
  serves the bundle's files from a folder on each request, so the binary embeds nothing
  and the build doesn't need the bundle. WebView2 gives the scheme the origin
  `http://jstream.localhost` (other webviews `jstream://localhost`). Paths are checked
  segment by segment: percent-decoded, no `..`, `\`, `:` or
  NUL, and the canonical file must be inside the canonical folder, so no path or link
  reaches outside it. `GET /jstream-update-check` is not a file: the app answers it
  itself, on another thread, with GitHub's public releases list or an error
  (`updates.rs`). Each response has a `Content-Security-Policy`: the bundle's own
  files, WASM compiled from them, inline scripts and styles only with the response's
  nonce (trunk's placeholder, as `jstream-server` fills it), and connections only to
  the bundle and the engine's `ws://127.0.0.1:<port>`. The update check is that same
  origin, so the page never connects to GitHub itself.
- **Handing the page the engine.** Before the page's own scripts, a bootstrap script
  defines `window.__JSTREAM_DESKTOP__` as a frozen object that can't be reassigned,
  and only when the page's origin is the app's. `jstream-ui` checks for it
  at start (its `host.rs`) and connects at once; the browser client offers the token as
  its subprotocol, as in a browser ([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)).
  The strings are written as escaped JavaScript literals. The global carries
  `url`, `token` and `vcam`, the virtual camera's status as the app read it at start:
  `registered`, `not_registered`, `outdated`, `off` (`--no-vcam`) or `unavailable`
  (not Windows: on Linux the camera finds its device only when it starts). The UI uses `vcam` only to say whether the camera can start (its
  outputs panel); the engine still decides. It also carries `collection`, the default
  project's folder (ADR-0163), `network`, whether "Allow devices on my network" was on at start,
  `networkOpen`, whether its listener then opened, `announce`, whether "Let devices find
  JStream on my network" was on, `wheelFocusOnly`, whether wheel
  chords were heard only while the window had the focus (macOS without Accessibility,
  Wayland, or no listener that hears the wheel),
  and two functions. `browse` calls the app's command `pick_path` and resolves to the
  filesystem path the person picked, or null if they cancelled or the dialog failed.
  `allowNetwork(allow)` calls `set_network` and resolves to whether the setting was
  saved, false when the command fails too (see *Network access*), and
  `setAnnounce(on)` does the same through `set_network_announce`. `jtunnel` is the
  JTunnel setting as the app read it at start, and `setJtunnel(setting)` calls
  `set_jtunnel` and resolves to null when it was saved, or why not (see *JTunnel*).
  `saveScreenshot(png, name)` sends the PNG's bytes as the raw body of
  `save_screenshot`, with the name percent-encoded in its `x-jstream-name` header, and
  resolves to the path saved in Downloads, or rejects with why not; `openSaved(path)` and
  `showSaved(path)` call `open_saved` and `show_saved`, which act only on a path
  `save_screenshot` answered in this run (`folders::Saved`): Open hands it to Explorer,
  `open` or `xdg-open` as one argument, and Show in folder runs Explorer's `/select`,
  `open -R`, or `xdg-open` on its folder. `setZoom(factor)` calls `set_zoom` and
  returns at once (see *UI scale*).
- **Files dragged onto the window.** Tauri handles a drag of files from the desktop
  natively, so the page gets no HTML drop with paths. `shell.rs` hears the main
  window's drag events and runs `bootstrap::drop_script` in its webview for each step:
  it dispatches `jstream-desktop-drop` on `window` with `{ kind, paths, x, y }`, `kind`
  `over` (the drag entered or moved), `drop` or `leave`, `paths` the dragged files'
  UTF-8 paths (Tauri names them as the drag enters and at the drop; the app keeps them
  between), and `x`, `y` the pointer in the page's CSS pixels. Only WebView2 reports
  physical pixels, so on Windows the position is divided by the window's scale factor;
  WKWebView and WebKitGTK already report logical points. The detail is a JSON string
  the page parses, so no file name can end the script. The app reads no dropped file
  and grants no command for it: the page decides what to do with the paths, over the
  WebSocket API as with a picked one (`jstream-ui`'s `host::on_file_drop`). A projector
  window isn't told.
- **UI scale** (`zoom.rs`). View › UI scale and Ctrl with `=`, `-` or `0` scale the UI
  from 50 % to 150 % (`jstream-ui`'s `ui_scale.rs`). In the app, the UI asks `set_zoom`
  to zoom the main window's webview, as a browser's own zoom does, so the device pixel
  ratio follows and the preview stays sharp; the command keeps the factor between 0.5
  and 1.5. The UI keeps the scale in the webview's storage and asks again at each
  start; the app keeps nothing. Projectors aren't zoomed.
- **The virtual camera.** On Windows the engine's backends carry `WindowsVcam` unless
  the app was started with `--no-vcam`; creating it opens nothing, and its `start`
  refuses an unregistered camera. `vcam_status` reads the registration with no
  elevation (`vcam_registration`, which compares the registered administrators-only
  copy with the `jstream_vcam_windows.dll` beside the exe by content) and logs a
  warning when it is outdated; it never registers or prompts
  ([ADR-0066](../../docs/adr/0066-portable-windows-distribution-v2.md)). Registering,
  which is optional, stays the daemon's `--register-vcam` for now, and so does the
  hardware check. The build script also
  delay-loads `mfsensorgroup.dll`, which `WindowsVcam` imports `MFCreateVirtualCamera`
  from, as the daemon's does, so a Windows without it still starts the app; on a
  Windows without that export (Windows 10), `WindowsVcam::start` probes for it first,
  so `output.start` fails with a reason rather than a delay-load exception.
- **The window stays on the app.** Navigation to anything but the app's scheme is
  refused, so no other page loads in a webview that runs the bootstrap script. A new
  window opens only for one of the UI's projector pages (`?projector=`, the UI's
  `projector.rs`): another window of the app with the same rules and script, starting
  on `about:blank` as a window handed back to `window.open` must, placed and sized as
  the page asked, and full screen when it asked for that (`&full=1`), keeping its
  profile where the main window does (a portable app's own, [Usage](#usage)). A projector's
  page closes its window by navigating to `/close-projector` (`ui::CLOSE_PROJECTOR`):
  the window's navigation handler refuses that page and closes the native window,
  since a page's own `window.close()` ends only the page on WebView2 and leaves the
  window open and blank (#2044). Closing the main
  window quits the app and closes every projector with it, so a projector left open
  can't keep the app running with no way back to its controls. While the open project
  has unsaved changes, the close is held and the page asks Save, Don't save or Cancel
  (`closing.rs`, `bootstrap::close_script`, the `answer_close` command,
  [ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)); Don't
  save drops the engine's recovery file so the next start doesn't bring the changes
  back, and a second close while the page is asked goes ahead, keeping them for the
  next start. A link to one of
  the project's own pages on GitHub (`links.rs`: the repository's URL from the
  workspace's `repository`, or a path, query or fragment under it written only with
  ASCII letters, digits and `/ # ? . _ = & -`, as the UI's Help menu, Check for updates
  and About dialog link to), or to Cisco's OpenH264 licence at exactly
  `https://www.openh264.org/BINARY_LICENSE.txt` (the link in About and in Outputs ›
  Encoders, #1165), opens in the system browser, through Explorer (on macOS `/usr/bin/open`, on Linux
  `xdg-open`, found on `PATH`) with the URL as one argument, and never in the window. So a
  page can make the app start one OS process, Explorer, `open` or `xdg-open`, for those
  URLs only; the Cisco URL is that one string, and no comma,
  backslash, quote, space or percent escape can reach its command line. Every
  other new window is refused, and a
  projector can open none. The page gets the Tauri commands `pick_path` (`pick.rs`),
  `set_network` and `set_network_announce` (`network.rs`), `set_jtunnel`, `set_ptz_controllers`, `set_ptz_cameras`,
  `save_screenshot`, `open_saved` and `show_saved` (`screenshots.rs`), `set_zoom`
  (`zoom.rs`) and `answer_close` (`closing.rs`), and no other.
  `build.rs` declares them to `tauri-build`, which writes an `allow-` permission for
  each under `permissions/autogenerated/` (gitignored, as `gen/` is). The capabilities
  `browse`, `network`, `jtunnel`, `ptz`, `screenshots`, `zoom` and `closing` grant those
  permissions to the main window only, and do not grant `core:default`; a test
  (`bootstrap::tests::every_invoked_command_is_granted_to_the_page`) fails when a command
  the page invokes is missing from `build.rs` or from a capability `tauri.conf.json`
  lists, since the page's catch would hide the refusal. A projector has no path fields,
  settings or screenshot menus, so it is granted none.
  On Windows the command opens a
  common-item dialog owned by the calling window and returns the path the person
  picked. On Linux it asks the FileChooser portal (`jstream_platform_linux::portal_pick_path`)
  for the desktop's own dialog, unowned for now, on a thread of Tauri's pool so the window
  keeps painting; only the portal's own bus connection may answer, and only a local
  `file://` path that is UTF-8 comes back. On macOS it shows an app-modal `NSOpenPanel`
  or `NSSavePanel` (a synchronous command runs on the main thread, where AppKit needs
  it). It does not read the file. The UI calls it only through `browse` on the
  global. A browser of the daemon has no global, so it has no button and no command.
  The engine is still reached only over the WebSocket API. The one other request the
  scheme answers is the update check, which ignores whatever the page sends and always
  reads the same releases list.
- **Failures are a page, not a crash.** Media Foundation missing (an N edition), no
  data folder, a broken collection file or a missing bundle: the scheme serves a page
  with the reason (HTML-escaped, with a policy that allows nothing) and no bootstrap
  script. A missing bundle is found after the engine started, so the engine is stopped
  first. As in the daemon, the build script delay-loads the Media Foundation DLLs with
  MSVC, so the app starts on a Windows without them and can say so. The list
  (`mfplat.dll`, `mf.dll`, `mfreadwrite.dll`, `mfsensorgroup.dll`) is in
  `media_foundation.rs`, which `build.rs` and `tests/delay_load.rs` both include. That
  test reads the built `jstream.exe`'s import tables, as the daemon's does: each listed
  DLL must be in the delay-import table and none in the import table. So CI's Windows
  test job fails when `/DELAYLOAD` stops applying, or when a listed DLL is no longer
  imported (the linker only warns, LNK4199, which doesn't fail CI). A new Media
  Foundation import listed nowhere still gets past it.
- **Linux behind a feature.** Tauri is a Windows and macOS dependency, and on Linux an optional
  one that the `webkitgtk` feature turns on with `tauri-build`
  ([ADR-0141](../../docs/adr/0141-desktop-app-on-linux.md)). `build.rs` sets the
  `webview` cfg where there is a window, and the window's code (`shell.rs`, `pick.rs`,
  `set_network`, the windowed `main`) is gated on it. So the Linux CI jobs build and
  test everything but the window without GTK or WebKitGTK, and the `desktop-linux` job
  installs them, lints and tests the app with the feature, and opens the window on
  Xvfb. Tauri's other platforms still appear in `cargo metadata`, so `deny.toml` and
  the lint-deps allowlist list their duplicates and native crates, each marked as never
  built for Windows, or built only with `webkitgtk`, where that holds. `tauri.conf.json` names the
  app and its icon; the bundler is off (the portable folder is ADR-0066's, and the macOS
  app is `scripts/mac/bundle-app.sh`'s), and so are Tauri's CSP injection and global
  API. `tauri-build` writes ACL schemas to `gen/`, which is not committed. It runs on a
  native build only: a check of the app for macOS or Windows from another OS stops at
  `generate_context!`.
- **The macOS app** ([ADR-0144](../../docs/adr/0144-the-desktop-app-on-macos.md)).
  `Info.plist` holds the camera, microphone and system audio recording usage strings
  macOS requires before its prompts; Tauri's context macro embeds it, with the product
  name, in the binary's `__TEXT,__info_plist` section, so a bare `jstream` from
  `cargo run` has them as the daemon's binary does. `scripts/mac/bundle-app.sh` builds
  `JStream.app`: the binary in `Contents/MacOS`, the UI in `Contents/Resources/ui`
  (`app::bundled_ui_dir`, so nothing but code sits beside the binary and the bundle can
  be signed whole), the licence files in `Contents/Resources`, an icon made from `icons/icon.png`, and `Info.plist` with the bundle
  keys added (macOS 14 as the floor, ADR-0063). It signs the bundle ad hoc, or with
  `--sign` a Developer ID with the hardened runtime and `entitlements.plist` (camera and
  microphone; not sandboxed), and packs it in a UDZO disk image with a link to
  `/Applications`; `--notarize` submits that image and staples it. The after-review
  `macos-app` job lints the app natively, bundles it, and starts it from the bundle with
  a fresh home folder until the log shows a WebSocket handshake, which only the window's
  page makes. With `--browser-helper` and `--cef` the script also bundles browser sources
  ([ADR-0157](../../docs/adr/0157-browser-sources-on-macos.md)): the helper in
  `Contents/MacOS`, CEF's framework and five helper apps (each a copy of the helper, an
  agent app with no Dock icon) in `Contents/Frameworks`, and CEF's credits and version in
  `Contents/Resources`, each signed ad hoc from the inside out before the app; it refuses
  `--sign` with them, as the helpers would need hardened-runtime entitlements. The
  `macos-app` job bundles them and opens a page through the bundled helper.
- **Browser sources, behind a feature.** With `cef`, the engine gets a CEF backend
  (`jstream-browser`) on the backends' media clock, so pages' audio is stamped on the
  clock the mixer runs on. Its pages paint on the engine's one GPU context, on the media
  adapter, which the engine hands the backend when the app gives it the backend
  (`Engine::with_browser`), and which every program stage, the preview and snapshots draw
  on too ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §5). Pages move
  only when a lost context is replaced. The backend is added after the OS backends, so
  sources open on the media clock and the engine has its context. CEF runs only in the sandboxed browser helper, which the backend starts on the
  first page ([ADR-0048](../../docs/adr/0048-sandboxed-browser-helper.md)); the app
  doesn't link CEF, so a missing helper or missing CEF files fail that source, not the
  app. With no device, pages play audio but show no frames. On macOS pages paint in
  software and hand the engine CPU frames, which need no device (ADR-0157).
- **Logs and the token.** The token reaches only the bootstrap script. It is never
  logged, written to disk, or put in a URL (R-SEC-001).
- **Crash reports** ([`jstream-crash`](../../crates/jstream-crash/README.md#purpose),
  [R-SEC-004](../../docs/RULES.md#R-SEC-004)), as the daemon writes them
  ([jstream-daemon › Design](../jstream-daemon/README.md#design)): both apps use the one
  crate ([ADR-0067](../../docs/adr/0067-shared-crash-reports.md)). `main.rs` makes the
  `Secrets` list, passes it on through `app::start` to the host, and installs the panic hook as soon as it has the data folder, before the
  log file, into the `logs` folder (created if missing). A report holds the app and
  protocol versions, OS and architecture, the UTC time, the process ID, the thread
  name, the panic's location and message (cut at 16 KiB) and a backtrace; never the
  environment, the command line or settings. The control token (registered by
  `Host::start`) and every stream key the live engine stores or reads (its Credential
  Manager, Secret Service or Keychain store is behind `jstream_crash::Redacting`) are replaced by `***` in the report and
  in its stderr line (R-SEC-001). Only their length and BLAKE3 digest are kept. The
  hook replaces the default one, whose stderr line would quote the message
  unredacted; `main.rs`'s `crash_line` prints the hook's redacted line instead. Each report is user-only: mode `0600` on Unix, and on Windows a protected DACL for
  SYSTEM and the user (`jstream_platform_windows::create_private_file`, passed to
  `jstream_crash::install_creating`, #656). Before each report the oldest beyond 10 are deleted; the log file and
  the audit log in the same folder are left alone. On Windows a native crash also
  writes `logs\crash-<pid>-<n>.dmp` there, thread stacks and the module list, and the
  newest three are kept
  ([ADR-0258](../../docs/adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md)).
  Each dump gets the report's protected DACL for SYSTEM and the user, built once at
  install, outside the filter
  ([ADR-0261](../../docs/adr/0261-a-native-crash-dump-is-user-only-on-windows.md)).
  Linux and macOS still write nothing for a native crash.
