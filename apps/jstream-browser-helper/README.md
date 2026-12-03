# jstream-browser-helper

<a id="purpose"></a>
## Purpose

The sandboxed browser helper: the process CEF runs the engine's browser pages in, so the
engine's own process never loads CEF. The CEF backend in
[`jstream-browser`](../../crates/jstream-browser/README.md) starts it, and all it does is
hand the process to `jstream_browser::run_helper`. It must stay that thin: the CEF code
lives in `jstream-browser`'s `helper` feature, which only this app turns on.

How it ships differs by platform:

- **Windows:** a DLL, `jstream-browser-helper.dll`, beside CEF's `bootstrap.exe` renamed
  `jstream-browser-helper.exe`. The bootstrap sets up Chromium's sandbox and calls the
  DLL's `RunWinMain` export. If releases are signed, the exe and the DLL must be signed
  with the same certificate.
- **Linux:** the crate's executable, with `libcef.so`, CEF's runtime files and
  `chrome-sandbox` beside it, found through its `$ORIGIN` run path. Chromium sandboxes
  the subprocesses itself. `cargo xtask browser-linux` builds it and lays out the folder.
- **macOS:** the same executable in `JStream.app/Contents/MacOS`, with CEF's framework
  and copies of itself as the helper apps in `Contents/Frameworks`.
  `scripts/mac/build-browser-helper.sh` builds it and `scripts/mac/bundle-app.sh` lays
  it out.

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `src/lib.rs` | The Windows DLL's `RunWinMain` export |
| `src/main.rs` | The Linux and macOS executable (a no-op on Windows) |
| `build.rs` | The Linux run path, and the macOS link to the C++ standard library |

<a id="invariants"></a>
## Invariants

- The export is the DLL's only code; it is unmangled, so the crate declares
  `unsafe_allowed` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)).
- It builds CEF only with its `cef` feature. Without it the DLL exports nothing and there
  is no executable; `dox` compile-checks it without building CEF.

<a id="testing"></a>
## Testing

It has no tests of its own: `jstream-browser`'s `tests/linux_page.rs` and its Windows
`page_check` example start the real helper. How to build it with CEF is in
[build from source](../../docs/guide/build-from-source.md).

<a id="pitfalls"></a>
## Pitfalls

- On Windows the zip builds the DLL alone (`--lib`), as the DLL and the executable would
  share a PDB name.
