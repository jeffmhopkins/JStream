# jstream-vcam-windows

<a id="purpose"></a>
## Purpose

The virtual camera's media source: a COM DLL (`jstream_vcam_windows.dll`) that the Windows
camera Frame Server loads, which serves the frames the engine publishes through the
[`jstream-vcam-proto`](../jstream-vcam-proto/README.md#purpose) contract. Layer 2, and one
of the crates allowed `unsafe` ([R-UNSAFE-001](../../docs/RULES.md#R-UNSAFE-001)). It
depends only on layer-0 crates and Microsoft's `windows` bindings, never on the engine. It
only opens the shared objects; the engine creates them in `jstream-platform-windows`. It
must never wait on a producer, serve another session's frames, or write anywhere an
interactive user could redirect. How a person turns the camera on is in
[DECISIONS](../../docs/DECISIONS.md) (the Windows virtual camera).

How it behaves (COM objects, frame choice, pacing, the trust rule, the log, registration)
is in its rustdoc:
`cargo doc -p jstream-vcam-windows --target x86_64-pc-windows-msvc --document-private-items --open`.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `win/dll.rs` | the DLL's exports and class factory, and the panic guard every COM entry point uses |
| `win/reg.rs` | the `HKLM` class registration `regsvr32` writes, for development and the hardware check |
| `win/activate.rs` | the registered `IMFActivate`, whose `ActivateObject` creates the source |
| `win/source.rs`, `win/stream.rs`, `win/attrs.rs` | the `IMFMediaSourceEx` and its one `IMFMediaStream2` (NV12 and RGB32 at the contract's size and rate), and their `IMFAttributes` |
| `win/frames.rs`, `win/shared.rs`, `win/session.rs` | finding the control block, opening and owner-checking the ring textures and fence, and copying the newest safe frame |
| `win/log.rs` | short lines to the debugger and to a capped file in the host account's own app data |
| `pace.rs` | the 30 fps sample schedule |
| `pixels.rs` | the test pattern, strided copies and BGRA to NV12 |
| `trust.rs` | which session's control block may be used: the pure decision on SID strings |
| `examples/vcam_smoke` | the stand-in producer for the [hardware check](#hardware-check) |

<a id="invariants"></a>
## Invariants

- A sample is the newest frame whose fence already completed (`choose_frame`), a repeat of
  the last one, or the DLL's colour bars: the DLL never waits on a producer that died.
- A `Session\` block is used only if its session is the console's, or the only active one,
  and its owner is that session's user, SYSTEM or Administrators; it is re-checked every
  5 s, and the textures and fence it names pass the same owner rule (`trust` tests,
  [SECURITY-MODEL › Virtual camera](../../docs/SECURITY-MODEL.md#vcam)).
- Every COM method and export runs inside a panic guard that returns `E_UNEXPECTED`
  ([R-UNSAFE-005](../../docs/RULES.md#R-UNSAFE-005)).
- Samples go out no faster than 30 fps, and a request never blocks the caller's thread
  (`pace` tests).
- The product registers an administrators-only copy under `%ProgramFiles%\JStream\vcam\`
  (through `jstream-daemon --register-vcam`); `regsvr32` on the DLL where it lies is for
  development only.

<a id="testing"></a>
## Testing

`cargo test -p jstream-vcam-windows` on any host runs the pixel helpers, the pacer and the
trust rule. The COM path and the Windows queries behind the trust rule need Frame Server,
so they are checked by hand with the `vcam_smoke` example below. CI compiles the crate and
the example on Windows.

<a id="hardware-check"></a>
### Hardware check

`examples/vcam_smoke` stands in for the engine side: it publishes the ring, the fence and
the control block as the contract describes, in this session's namespace with the
contract's DACL, creates the camera with `MFCreateVirtualCamera`, renders dark teal with
a moving white bar, and prints what the DLL recorded. On Windows 11, from the repository
root:

1. Build: `cargo build --release -p jstream-vcam-windows --example vcam_smoke`.
2. Copy `target\release\jstream_vcam_windows.dll` to a folder outside your user profile,
   such as `C:\JStreamVcamTest\`, because Frame Server runs as LOCAL SERVICE and can't
   read your profile.
3. In an elevated prompt, `net stop FrameServer`, then
   `regsvr32 C:\JStreamVcamTest\jstream_vcam_windows.dll`.
4. In a normal prompt, run `target\release\examples\vcam_smoke.exe --seconds 60`, open
   the Camera app and pick "JStream Virtual Camera". `--no-producer` shows the DLL's
   colour bars instead; `--no-camera` only publishes frames.
5. Clean up in an elevated prompt with
   `regsvr32 /u C:\JStreamVcamTest\jstream_vcam_windows.dll`.

The report's `verdict` line says whether shared frames reached the camera, and
`samples per producer frame` should stay near 1. The DLL's log is
`C:\Windows\ServiceProfiles\LocalService\AppData\Local\JStream\vcam\vcam.log`, readable
from an elevated prompt. Run from a normal, non-elevated session, it should have no
`refused` line: one means the trust rule turned the smoke test's own block away.

<a id="pitfalls"></a>
## Pitfalls

- Frame Server ignores per-user registration and runs as LOCAL SERVICE, which can't read
  your profile and can't call `WTSQueryUserToken`; the owner and session checks use
  `GetSecurityInfo` and `WTSQuerySessionInformationW` instead.
- Frame Server gives the DLL no `tracing` subscriber; log through `win/log.rs`.
