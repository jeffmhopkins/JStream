# Roadmap

JStream's feature set is built. The betas make it dependable on Windows, macOS and Linux;
new features come after. Work for each release is tracked as
[issues](https://github.com/jeffmhopkins/JStream/issues) with that release's label, such
as `beta.1` or `after-beta.1`, and the maintainer orders it when a release is gathered.

<a id="beta"></a>
## The first beta

`0.1.0-beta.1` adds no features. It is what the alphas ship, made dependable:

- **Three platforms.** Each release attaches a portable Windows zip (x64), an unsigned
  macOS disk image (Apple Silicon, macOS 14 and later; Intel best effort), and a `.deb`
  and an AppImage for 64-bit Linux.
- **Unsigned** on every platform. macOS stays unsigned for good, with no Apple Developer
  membership.
- **No compatibility promise.** Through the beta series a build may change the control
  protocol and may not open a project saved by an earlier one.

It ships when all of these hold on the candidate build.

**Every platform**
- The release workflow builds each package from the tagged commit, and CI has opened each
  app and loaded its UI.
- The security basics hold: the security model's open follow-ups, a permission policy
  for browser pages, recovery from a GPU hang in a shader pack, and asking before a new
  agent connects.

**Windows**
- `jstream bench` passes on the Windows pass machine.
- Every merged feature that needs a Windows run passes it, in one acceptance pass on the
  candidate.
- No known bug breaks a core flow: going live, recording, the virtual camera, browser
  pages, media files, snapshots and a graceful stop.

**macOS**
- One pass on the downloaded `.dmg` on Apple Silicon: it opens once allowed in Privacy &
  Security, and screen and window capture, a webcam, a microphone and desktop audio,
  going live, recording, browser pages, media files, snapshots and a graceful stop work.
- No known bug breaks one of those flows.

**Linux**
- The packages say that JStream holds no AAC patent licence, and name the licensing body.
- One pass on the downloaded `.deb` and AppImage, on Ubuntu LTS with GNOME on Wayland and
  on KDE Plasma: screen capture through the portal, a webcam, PipeWire audio, going live
  on VA-API or on OpenH264 downloaded from the app, recording, browser pages, snapshots
  and a graceful stop.
- No known bug breaks one of those flows.

**Wanted, not waited for.** Each ships in beta.1 if it is done and passes its platform's
pass, and otherwise in the release after:
- A virtual camera on macOS, fed into OBS Studio's signed camera extension, since an
  unsigned app can't install a camera extension of its own.
- Video files in media-file sources on Linux. Decoding through VA-API is built and audio
  files play; video has not yet decoded on a real GPU, so the Linux pass is its first run.

<a id="macos-unsigned"></a>
## macOS without signing

JStream on macOS stays unsigned: no Developer ID and no notarisation. Capture, cameras,
audio, encoding, streaming, recording, the Keychain and browser sources all work unsigned.
The costs are a Gatekeeper step the first time the app opens, permissions asked again
after each update (they are tied to the signature), and no camera extension of its own,
which is why the virtual camera goes through another app's signed extension.

<a id="betas"></a>
## Each beta after it

A beta gathers on a wave branch, is tested from candidate builds of that branch, and
lands on `main` when a tester pass on the candidate is clean
([docs/process/branches.md](docs/process/branches.md)). Fixes that can't wait ship as a
hotfix of the latest beta. Tester reports through the
[issue forms](https://github.com/jeffmhopkins/JStream/issues/new/choose) decide most of
what each beta fixes.

<a id="next"></a>
## After the first beta

Planned, in no fixed order:

- **Direct NVENC and AMF encoders**, where measurements show they beat the OS encoders.
- **WASM automation plugins**, sandboxed, with access only to what the user grants.
- **macOS follow-ups**: a Syphon receiver, and the rest of the platform crate.
- **Linux follow-ups**: the rest of the platform crate on top of what beta.1 ships.

<a id="one-oh"></a>
## 1.0

1.0 is the maintainer's call, made once the betas run clean. It removes the deprecated
protocol forms and makes the first public compatibility promise for projects and the
protocol.

<a id="later"></a>
## Later

- A replay buffer.
- A virtual microphone, which needs a kernel driver.
- SRT and WHIP outputs.
- Importing an OBS scene collection.
