# JStream

[![CI](https://github.com/jeffmhopkins/JStream/actions/workflows/ci.yml/badge.svg)](.github/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/jeffmhopkins/JStream?include_prereleases&label=release)](https://github.com/jeffmhopkins/JStream/releases)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584)](rust-toolchain.toml)
[![Agent control: MCP](https://img.shields.io/badge/agent%20control-MCP-8a2be2)](#agents)
[![Licence: MIT OR Apache-2.0](https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-blue)](#license)

> Composite live in 2D or 3D, native motion graphics, and sequence scenes on a timeline.
> Streams to YouTube or any RTMP target, and provides a virtual camera and MCP access.

> [!NOTE]
> JStream is in **beta**. Expect rough edges, and keep a second way to stream for a show
> that matters. A beta may change the control protocol, and may not open a project saved
> by an earlier build.

![The JStream desktop app on Linux, editing a talk-show scene: the scene list, the sources, the canvas with the screen share selected, and its settings in the inspector](docs/media/desktop-editing.jpg)

<sub>The desktop app on Linux with a talk-show scene an agent built over MCP: a screen share,
two guest frames, a lower third, a ticker and a clock, all built-in sources.</sub>

<a id="what"></a>
## What JStream is

JStream is a live video studio for Windows, macOS and Linux. It composites cameras,
screens, media, web pages, graphics and 3D models on the GPU, mixes their audio, and sends
the result to a stream, a recording, a virtual camera or a TV. Everything it does is an
API, so an AI agent can do whatever a person can do in the window.

- **Live compositing in 2D or 3D.** Scenes of cameras, PTZ cameras, screen and window
  capture, media files, images, text, timers, audio visualisers, browser pages and 3D
  models, with crop, blend modes and effects. A scene can have its own camera that moves
  through its items in depth, with depth of field.
- **Native motion graphics.** Keyframe scenes that animate between layouts, motion on
  items and cameras (continuous, one-shot or driven by audio), and transitions from a
  studio preview, all drawn by the engine each frame.
- **Sequencing on a timeline.** A scene's timelines play timed cues, and a show is a
  running order on tracks that you step through live, pausing at bookmarks.
- **Output.** Stream over RTMP or RTMPS to YouTube or any service that takes a stream key,
  record to a file at the same time, feed a virtual camera (Windows and Linux), or play
  on a Google Cast device. Outputs take video mixes and audio buses rather than scenes,
  so each can carry its own picture and sound.
- **Audio.** A bus mixer with meters, filters and CLAP plugins hosted out of process.
- **Control your way.** Hotkeys, MIDI controllers and live data from a DAW share one
  binding system, a Stream Deck plugin drives JStream over the network, and pop-out
  projectors put any scene on another monitor.
- **Effects you can write.** Built-in filters on sources, items, scenes and outputs, plus
  WGSL shader packs that a person or an agent can write and use straight away.
- **Agents over MCP.** A built-in MCP server gives an agent the same control a person has:
  it builds and restyles scenes, takes snapshots and frame sheets to check its work, runs
  shows, and undoes its own edits without touching yours. Steps that can't be undone,
  such as going live, are marked so the agent asks first.
- **Desktop or headless.** The same engine runs inside the desktop app, or as a daemon
  that serves the web UI to any paired browser.

<a id="different"></a>
## How it is built

- **One protocol.** The engine is a library behind one versioned, token-authenticated
  WebSocket protocol. The desktop app, the web UI, the CLI and the MCP server are all
  clients of it, so nothing is UI-only.
- **Rust core.** `unsafe` code is allowed only in the crates that declare it, and the
  real-time audio thread never allocates, locks or blocks.
- **Headless first.** The whole engine runs with no window on a software GPU, a fake clock
  and fake devices. That is how its tests run.
- **Undo per client.** An agent's undo never takes back yours, and the **Agent activity**
  panel lists what an agent changed.
- **Nothing phones home.** No telemetry; nothing leaves the machine without an action of
  yours.

<a id="demos"></a>
## Demos

The stills are from the app's own program output.

| | |
|---|---|
| [![A talk-show scene: a slide, two guests, a lower third and a scrolling ticker](docs/media/scene-talk-show.jpg)](docs/media/desktop-filters.jpg) | **A talk-show scene, built by an agent.** A screen share and two guest frames with rounded corners and drop shadows, a lower third, a live clock and a scrolling ticker, all from built-in sources and effects. The link opens the app with the screen share's effects shown. |
| ![A starting-soon scene with a live countdown](docs/media/scene-starting-soon.jpg) | **A starting-soon screen.** A painted backdrop, a title and a countdown timer that ends on a word of your choosing. |

More examples, with the code behind them, are in
[StreamingScenes](https://github.com/jeffmhopkins/StreamingScenes).

<a id="platforms"></a>
## Platforms

| Platform | Requirements | Download |
|---|---|---|
| **Windows** | Windows 11 build 22000<!--fact:min-windows-build--> or later, 64-bit, with a Direct3D 12 GPU | A portable zip: no installer, no administrator rights |
| **macOS** | macOS 14 or later on Apple Silicon (Intel best effort) | An unsigned disk image (`.dmg`) |
| **Linux** | 64-bit, GNOME or KDE Plasma on Wayland, current Ubuntu LTS and Fedora | A `.deb` and an AppImage |

Every build is on the [releases page](https://github.com/jeffmhopkins/JStream/releases),
with a Stream Deck plugin beside them. The builds are unsigned, so Windows and macOS ask
you to confirm the first time you open one; [Getting started](docs/GETTING-STARTED.md)
says how.

<a id="install"></a>
## Get started

1. **Download** the build for your platform from the
   [releases page](https://github.com/jeffmhopkins/JStream/releases) and open it.
2. **Follow [Getting started](docs/GETTING-STARTED.md)**: a first scene, going live,
   recording, running a show, the virtual camera and connecting an agent.
3. **Testing the beta?** [docs/TESTING.md](docs/TESTING.md) says what to try and how to
   report it. Bugs and ideas go in [issues](https://github.com/jeffmhopkins/JStream/issues/new/choose),
   questions as [SUPPORT.md](SUPPORT.md) says, and security problems privately, as
   [SECURITY.md](SECURITY.md) says.

<a id="agents"></a>
## For agents

**Driving JStream.** Start JStream with `--mcp`, or run the daemon, then point your MCP
client at it: through `jstream-cli mcp`, a stdio proxy, or straight at the streamable HTTP
endpoint with the token as a bearer token. The desktop app asks you before a new agent
connects; the daemon doesn't.
[Getting started › Connect an agent](docs/GETTING-STARTED.md#agents) has the steps, and
[jstream-mcp](crates/jstream-mcp/README.md) describes the tools.

**Building JStream.** JStream is built by AI builder agents and gated by a reviewer agent.
Builders start at [CLAUDE.md](CLAUDE.md); [REVIEW.md](REVIEW.md) is the reviewer's brief.

<a id="build"></a>
## Build from source

You need Rust through `rustup`; `rust-toolchain.toml` pins the version and adds the
Windows and `wasm32` targets. Everything builds on every OS and the tests run on fakes.

```sh
cargo build --release -p jstream-daemon -p jstream-cli
cargo test --workspace        # on Linux, wgpu tests need Vulkan (mesa-vulkan-drivers)
```

Start the daemon, then drive it with the CLI, or point an MCP client at the `mcp
endpoint` line it prints:

```sh
target/release/jstream-daemon --token-file ~/.config/jstream/token --port 4460 \
    --collection ~/.config/jstream/collection.json
JSTREAM_TOKEN_FILE=~/.config/jstream/token \
    target/release/jstream-cli --url ws://127.0.0.1:4460 scene list
```

Every daemon option is in [jstream-daemon](apps/jstream-daemon/README.md), every CLI
command in [jstream-cli](apps/jstream-cli/README.md), and building the web UI and the
desktop app in [jstream-ui](crates/jstream-ui/README.md) and
[jstream-desktop](apps/jstream-desktop/README.md).

<a id="documentation"></a>
## Documentation

- **Using it:** [Getting started](docs/GETTING-STARTED.md) and
  [Testing the beta](docs/TESTING.md).
- **How it works:** [ARCHITECTURE.md](docs/ARCHITECTURE.md),
  [DECISIONS.md](docs/DECISIONS.md) and the [security model](docs/SECURITY-MODEL.md).
- **Working on it:** [CLAUDE.md](CLAUDE.md), [REVIEW.md](REVIEW.md),
  [RULES.md](docs/RULES.md), [CONTRIBUTING.md](CONTRIBUTING.md) and the README in each
  crate.
- **What's next:** [ROADMAP.md](ROADMAP.md).

<a id="license"></a>
## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in this project, as defined in the
Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
