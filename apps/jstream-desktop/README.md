# jstream-desktop

<a id="purpose"></a>
<a id="usage"></a>
## Purpose

The desktop app: a [Tauri](https://v2.tauri.app/) window that shows the web UI
(`jstream-ui`), with a `jstream-core` `Engine` running in the same process. The window
talks to the engine over `jstream-server`'s authenticated WebSocket API on `127.0.0.1`,
the same one a browser or the CLI uses, so the UI has one code path. The window runs on
WebView2 on Windows, WKWebView on macOS, and WebKitGTK on Linux with the `webkitgtk`
feature. It ships as `jstream.exe` in the portable folder on Windows, `JStream.app` in a
disk image on macOS, and a `.deb` or AppImage on Linux. It must never give the page more
than the engine's API and the few Tauri commands it declares. Installing it is in the guides for
[Windows](../../docs/guide/install-windows.md), [macOS](../../docs/guide/install-macos.md)
and [Linux](../../docs/guide/install-linux.md), and building it in
[build from source](../../docs/guide/build-from-source.md).

<a id="design"></a>
<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/main.rs`, `src/app.rs` | Startup: the command line, the log file, the engine, its server and the UI folder; a failure becomes the page the window shows |
| `src/host.rs` | The engine (live on Windows, macOS and 64-bit Linux, wired as the daemon's) and its server; `--mcp`; shutdown against deadlines |
| `src/shell.rs` | The Tauri window: navigation guard, projector windows, system-browser links, file drags, the commands the page may call |
| `src/ui.rs` | The app's `jstream` scheme: the UI bundle read from disk per request, or the failure page; its CSP |
| `src/bootstrap.rs` | The script that hands the page the engine's URL and token and the app's settings and commands |
| `src/network.rs` | "Allow devices on my network" and "Let devices find JStream on my network" |
| `src/jtunnel.rs` | "Receive from JTunnel senders" and the accepted senders |
| `src/ptz.rs`, `src/ptz_cameras.rs` | "Accept a PTZ controller" and "Control PTZ cameras" |
| `src/hotkeys.rs` | Hotkeys heard while another application has the focus |
| `src/closing.rs` | Holding the main window's close over unsaved changes |
| `src/folders.rs`, `src/screenshots.rs` | The default project in `Documents\JStream`, and screenshots in Downloads |
| `src/pick.rs` | The native file, save and folder dialogs |
| `src/browser.rs` | The CEF backend for browser sources (feature `cef`) |
| `src/updates.rs` | The update check against GitHub's public releases list |
| `src/links.rs` | Which links open in the system browser |
| `src/zoom.rs` | Zooming the window for the UI scale |
| `src/monitors.rs` | The monitors a projector can open on, and which one a projector page asks for |
| `src/logs.rs` | The log file, user-only, with the last starts' logs kept |
| `build.rs`, `media_foundation.rs` | The Tauri context, the `webview` cfg, and the Media Foundation delay-load list |
| `tauri.conf.json`, `capabilities/` | The window's config and the permissions granted to the main window |
| `Info.plist`, `entitlements.plist` | macOS usage strings, and the hardened runtime's entitlements |

<a id="invariants"></a>
## Invariants

- The window's token is made at each start and kept only in memory; it reaches only the
  bootstrap script, never a log, a file or a URL
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). Without `--mcp` no other client can
  connect, and MCP is off.
- With `--mcp`, agents use the data folder's token file and the window keeps a token of
  its own, so the server can ask the person before a new agent connects.
- Navigation is allowed only to the app's own scheme, so no other page runs the
  bootstrap script. The page gets only the declared Tauri commands, and a test fails if
  the page invokes one that isn't granted.
- Only the project's own GitHub pages and Cisco's OpenH264 licence open in the system
  browser, with the URL as one argument.
- The UI folder is read with every path checked segment by segment and kept inside the
  canonical folder.
- A failure at startup is a page with the reason, not a crash. On Windows the app starts
  without Media Foundation: `tests/delay_load.rs` checks the delay-load list.
- The update check sends no body, token or version, and the page can't choose its
  address.

<a id="testing"></a>
## Testing

- `cargo test -p jstream-desktop`: unit tests in each module, on every platform; the
  window's code needs a platform with a webview.
- On Linux, `cargo test -p jstream-desktop --features webkitgtk` also runs
  `tests/webkitgtk.rs`, which opens the window and reads the log to check that the UI
  loaded and connected; it is ignored without a display and the UI bundle. CI's
  `desktop-linux` job runs it on Xvfb.
- On Windows with MSVC, `tests/delay_load.rs` reads the built `jstream.exe`'s import
  tables.
- On macOS the after-review `macos-app` job bundles the app and starts it until the log
  shows the window's WebSocket handshake.
- The virtual camera, capture devices and hardware encoders are in
  [the hardware pass](../../docs/process/hardware-pass.md).

<a id="pitfalls"></a>
## Pitfalls

- On Linux the window is behind the `webkitgtk` feature; without it the binary says to
  use the daemon. `tauri-build` runs only on a native build, so checking the app for
  another OS stops at `generate_context!`.
- Registering the Windows virtual camera is the daemon's `--register-vcam`; the app only
  reads the registration.
- A page's own `window.close()` ends only the page on WebView2, so a projector closes its
  window by navigating to `/close-projector`.
- The `cef` feature is off by default; the packaging commands turn it on and carry the
  browser helper.
- `bundle-app.sh --sign` refuses to bundle browser sources, as the CEF helpers would
  need hardened-runtime entitlements.
