# jstream-browser

<a id="purpose"></a>
## Purpose

The engine side of browser sources: web pages rendered off screen by CEF in a sandboxed
helper process, each page's frames delivered as textures on a GPU device the host hands
it (Windows) or as CPU frames (Linux and macOS), and its audio as a stream the engine
records like a device's. `BrowserBackend` is the seam `jstream-sources` opens pages
through. It is layer 3 and its own crate so that only the helper's build downloads and
builds CEF. It must never let a page reach the engine: data flows to a page, nothing
from a page comes back but frames, audio and fixed-vocabulary load and refusal reports.
How each part behaves is in its module's rustdoc:
`cargo doc -p jstream-browser --features fake --document-private-items --open`.

<a id="map"></a>
## Map

| File | Built | What it holds |
|---|---|---|
| `src/lib.rs` | everywhere | `BrowserBackend`, `BrowserPage`, and the re-exports |
| `src/page.rs` | everywhere | `PageLocation`, `PageSpec` and `css_script`: where a page loads from, its size, rate, custom CSS and built-in script |
| `src/audio.rs` | everywhere | `PageAudio`: 48 kHz stereo `f32` stamped on the media clock |
| `src/request.rs` | everywhere | `RequestPolicy`: what a page may request, and the refused-request log |
| `src/permission.rs` | everywhere | What a page gets when it asks for a permission |
| `src/load.rs` | everywhere | `load_outcome`: why a page's last load failed, from CEF's numbers |
| `src/page_api.rs`, `src/page_api.js` | everywhere | The page API: what a page is granted, the data it gets, and `window.jstream` |
| `src/wire.rs`, `src/link.rs` | everywhere | The messages between the engine and the helper, and the engine's end |
| `src/cpu_frames.rs` | Linux, macOS, tests | Slot files and the premultiplied-to-straight conversion |
| `src/fake.rs` | feature `fake` | `FakeBrowser`, an in-memory backend for tests |
| `src/cef/` | feature `cef` | `CefBackend`: starts and drives the helper over pipes or a socket pair, with a job object so no helper outlives the engine |
| `src/helper/` | feature `helper` | `run_helper`: the helper's CEF code, its handlers, frame copies, and on macOS the framework loader and sandbox |
| `src/reload_hold.rs` | feature `helper` | No paints from a reload until the new document paints for real |
| `examples/page_check.rs` | Windows, `cef` and `helper` | The hardware check |
| `tests/linux_page.rs` | `cef`, ignored by default | The real helper end to end on Linux and macOS |

Only `jstream-browser-helper` turns on `helper`. The `dox` feature compile-checks the CEF
code without building CEF.

<a id="invariants"></a>
## Invariants

- Every request a page makes goes through its `RequestPolicy`: web URLs are allowed, a
  page from the internet reaches this computer or the local network only if its source
  opted in, and `file:` only inside a local file page's own folder.
- Every permission a page asks for is refused, except the Local Network Access prompt,
  which the policy decides. What Chromium grants without asking is blocked where CEF
  allows it, and the rest is pinned by a test. Pop-ups are blocked.
- A refused request is reported by kind, scheme and reason, never by URL, and the engine
  keeps only the helper's fixed texts ([R-SEC-005](../../docs/RULES.md#R-SEC-005)).
- The helper runs sandboxed on every platform, and the engine's process never loads
  CEF.
- A page never hands out a frame copied onto an earlier device.
- `unsafe` is allowed here and in the helper app only
  ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)).

<a id="testing"></a>
## Testing

- `cargo test -p jstream-browser --features fake`: the policy, permissions, wire, page
  API and fake backend. Nothing needs CEF.
- `tests/linux_page.rs` needs the helper laid out by `cargo xtask browser-linux` and
  named by `JSTREAM_BROWSER_HELPER`; its rustdoc has the command. CI's `browser-linux` job
  runs it sandboxed, headless and without a GPU. On macOS the after-review `macos-app`
  job runs its page-load tests against the app it bundles.
- `examples/page_check.rs` is the Windows hardware check; its rustdoc has the commands.
- Building the helper and CEF's runtime, and packaging them with the apps, is in
  [build from source](../../docs/guide/build-from-source.md#installers). A browser source
  on real hardware, including macOS's quarantine and sandbox, is part of what testers
  try ([TESTING.md](../../docs/TESTING.md)).

<a id="pitfalls"></a>
## Pitfalls

- Without a GPU device from the host, a page renders and plays but delivers no frames,
  unless it paints on the CPU (Linux and macOS).
- While the program stage runs, the engine lends the backend the stage's own device. The
  host's device is not given back when the stage stops.
- Audio packets are stamped when they reach the engine, not with CEF's own timestamps.
- On Linux the sandbox needs a user other than root, with unprivileged user namespaces
  allowed or `chrome-sandbox` set up.
