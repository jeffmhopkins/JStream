# JStream

[![CI](https://github.com/jeffmhopkins/JStream/actions/workflows/ci.yml/badge.svg)](.github/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/jeffmhopkins/JStream?include_prereleases&label=release)](https://github.com/jeffmhopkins/JStream/releases)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584)](rust-toolchain.toml)
[![Agent control: MCP](https://img.shields.io/badge/agent%20control-MCP-8a2be2)](#agents)
[![Licence: MIT OR Apache-2.0](https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-blue)](#license)

> Composite live in 2D or 3D, native motion graphics, sequenceable scenes on a timeline.
> Streams to YouTube or any RTMP target, and provides a virtual camera and MCP access.

JStream is a live video studio for Windows, macOS and Linux. It composites cameras,
screens, media, graphics and 3D models on the GPU, mixes their audio, and sends the result
to a stream, a recording, a virtual camera or a TV. Everything it does is an API, so an AI
agent can do whatever a person can do in the window.

> [!NOTE]
> JStream is in **beta**. Expect rough edges and keep a second way to stream for a show
> that matters. A new beta may change the control protocol, and may not open a project
> saved by an earlier one.

![The JStream editor with a 2D scene on program: the scene and source lists, the canvas with a feature image selected, its transform in the inspector, and the audio mixer and outputs below](docs/media/readme-editor.jpg)

<sub>Every screenshot here is the web UI, the same page the desktop app shows, drawn by the
engine on a software GPU.</sub>

<a id="features"></a>
## What it does

<a id="compositing"></a>
### Composite in 2D or 3D

Cameras, PTZ cameras, screen and window capture, media files, images, text, timers, audio
visualisers, browser pages and glTF or built-in 3D models, with crop, blend modes and
filters. Give a scene a camera and it becomes a 3D scene: cards and models stand in depth,
lit by the scene's lights over a sky and a reflective floor, with depth of field. Move,
push and turn items with gizmos, orbit the camera or fly through the set.

![A 3D virtual set in the editor: a big screen showing another scene, two angled guest frames and three glossy spheres on pedestals, reflected in a studio floor under a starry sky, with one sphere selected and the turn gizmo showing](docs/media/readme-3d.jpg)

<a id="keyframes"></a>
### Keyframes and sequences

A **keyframe** is a saved state of a scene: where every item is, how it looks, and where
the camera stands. Switching between keyframes glides everything there, item by item and
along a camera path, drawn by the engine every frame. A **sequence** under the scene plays
timed cues (switch keyframes, show and hide items, start other sequences) and lanes that
move channels over time. A key or a MIDI pad plays one, or it starts by itself when a
scene or keyframe goes live, a channel moves, or another sequence ends.
Items can also carry their own motion: continuous, one-shot, or driven by audio.

| | |
|---|---|
| ![The camera gliding between three keyframes of the virtual set: wide, the screen, and low across the spheres](docs/media/readme-keyframes.gif) | ![A scene in the scene list with its keyframes and sequences under it, and the Sequence panel showing cues that switch between the keyframes](docs/media/readme-sequence.jpg) |

<a id="shows"></a>
### Run a show

A show is a running order on tracks: scenes on the program track, graphics on overlay
tracks, keyframe and sequence cues, audio beds, and bookmarks where it pauses until you
continue, with notes for the operator. Rehearse it on preview, then step through it live.

![The Show panel: a running order of scenes on the program track, lower-third clips on an overlay track and pausing bookmarks](docs/media/readme-show.jpg)

<a id="jtunnel"></a>
### Music and live data from your DAW

[JTunnel](https://github.com/jeffmhopkins/Jclap/tree/main/plugins/jtunnel), a CLAP plugin
from [JClap](https://github.com/jeffmhopkins/Jclap), sends a DAW track's audio and MIDI
over the network, and JStream receives it with no plugin of its own. In Bitwig it also
carries the clip grid, the transport and the selected device. JStream draws that live:
data grids, MIDI pads, piano rolls, spectrums and particles, and any MIDI control or data
field can drive a channel, an item or a keyframe switch.

| | |
|---|---|
| ![A 3D starship cockpit rendered in JStream, its desk showing a Bitwig clip grid and level meters live](docs/media/readme-cockpit-desk.jpg) | ![The same cockpit at warp, the star field streaking past its windshield](docs/media/readme-cockpit-warp.jpg) |

<sub>An example built with JStream, not part of it: the
[3D cockpit](https://github.com/jeffmhopkins/StreamingScenes/tree/main/cockpit-3d) in
StreamingScenes, a glTF model whose screens and lights follow a Bitwig session.</sub>

<a id="output"></a>
### Stream, record, cast and control

Stream over RTMP or RTMPS to YouTube (with a stream key) or any service that takes one,
record at the same time, feed a virtual camera (Windows and Linux), or play on a Google
Cast device. Each output takes its own video mix and audio buses. A bus mixer with meters,
filters and CLAP plugins hosted out of process handles the sound. Hotkeys, MIDI
controllers, live data and audio levels share one binding system, a Stream Deck plugin
drives JStream over the network, and projectors put any scene on another monitor. Effects
are built-in filters or WGSL shader packs you can write.

<a id="mcp"></a>
### Agents over MCP

A built-in MCP server gives an agent the control a person has: it builds and restyles
scenes, checks its work with snapshots and frame sheets, runs shows, and undoes its own
edits without touching yours. Steps that can't be undone, such as going live, are marked
so the agent asks first. The JStream UI scenes on this page were built by an agent, and the **Agent
activity** panel lists what it changed.

![The Agent activity panel listing changes an agent made over MCP, beside the scene it built](docs/media/readme-agents.jpg)

<a id="install"></a>
## Get started

| Platform | Requirements | Download | Install |
|---|---|---|---|
| **Windows** | Windows 11 build 22000<!--fact:min-windows-build--> or later, 64-bit, Direct3D 12 GPU | Portable zip, no installer | [Windows](docs/guide/install-windows.md) |
| **macOS** | macOS 14 or later on Apple Silicon (Intel best effort) | Unsigned `.dmg` | [macOS](docs/guide/install-macos.md) |
| **Linux** | 64-bit, GNOME or KDE Plasma on Wayland | `.deb` or AppImage | [Linux](docs/guide/install-linux.md) |

1. **Download** the build for your platform from the
   [releases page](https://github.com/jeffmhopkins/JStream/releases). A Stream Deck plugin
   is there too. The builds are unsigned, so the install page says how to open one the
   first time.
2. **Follow [Getting started](docs/GETTING-STARTED.md)**: a first scene, 3D scenes, going
   live, recording, running a show and the virtual camera.
3. **Testing the beta?** [Testing JStream](docs/TESTING.md) says what to try and how to
   report it. Bugs and ideas go in
   [issues](https://github.com/jeffmhopkins/JStream/issues/new/choose), questions as
   [SUPPORT.md](SUPPORT.md) says, and security problems privately, as
   [SECURITY.md](SECURITY.md) says. If something breaks, see
   [Troubleshooting](docs/guide/troubleshooting.md).

<a id="agents"></a>
## Connect an agent

Start JStream with `--mcp` and point your MCP client at it, either through `jstream-cli mcp`
(a stdio proxy) or straight at its streamable HTTP endpoint with the token as a bearer
token. JStream asks you before a new agent connects. [Connect an agent](docs/guide/agents.md)
has the steps for Claude Desktop and Claude Code, and [MCP tools](docs/reference/mcp-tools.md)
lists every tool.

<a id="different"></a>
## How it is built

- **One protocol.** The engine is a library behind one versioned, token-authenticated
  WebSocket protocol. The desktop app, the web UI, the CLI and the MCP server are all
  clients of it, so nothing is UI-only.
- **Rust core.** `unsafe` code is allowed only in the crates that declare it, and the
  real-time audio thread never allocates, locks or blocks.
- **Headless first.** The whole engine runs with no window on a software GPU, a fake clock
  and fake devices. That is how its tests run, and the [daemon](docs/guide/headless.md)
  serves the same web UI to any paired browser.
- **Undo per client.** An agent's undo never takes back yours, and the **Agent activity**
  panel lists what an agent changed.
- **Nothing phones home.** No telemetry; nothing leaves the machine without an action of
  yours. The [security model](docs/SECURITY-MODEL.md) says what each part trusts.

<a id="build"></a>
## Build from source

You need Rust through `rustup`; `rust-toolchain.toml` pins the version. Everything builds on
every OS and the tests run on fakes.

```sh
cargo build --release -p jstream-daemon -p jstream-cli
cargo test --workspace        # on Linux, the GPU tests need Vulkan (mesa-vulkan-drivers)
```

[Build from source](docs/guide/build-from-source.md) covers the web UI, the desktop app and
the packages, and [Headless](docs/guide/headless.md) runs the daemon and the CLI.

<a id="documentation"></a>
## Documentation

| For | Read |
|---|---|
| Using JStream | [Getting started](docs/GETTING-STARTED.md), the [guides](docs/guide/) (install, agents, headless, troubleshooting) and [Testing JStream](docs/TESTING.md) |
| Looking something up | The [reference](docs/reference/): CLI, MCP tools, protocol and crates |
| How it works | [Architecture](docs/ARCHITECTURE.md), [decisions](docs/DECISIONS.md) and the [security model](docs/SECURITY-MODEL.md) |
| Working on it | [CONTRIBUTING.md](CONTRIBUTING.md), the [process](docs/process/) docs, [RULES.md](docs/RULES.md) and the README in each crate |
| What's next | [ROADMAP.md](ROADMAP.md) |

JStream is built by AI builder agents and gated by a reviewer agent. Builders start at
[CLAUDE.md](CLAUDE.md); [REVIEW.md](REVIEW.md) is the reviewer's brief.

<a id="license"></a>
## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in this project, as defined in the
Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
