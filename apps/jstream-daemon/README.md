<!-- @doc
id = "CRATE-jstream-daemon"
title = "jstream-daemon"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-daemon

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["apps/jstream-daemon/src/**", "apps/jstream-daemon/tests/**", "apps/jstream-daemon/Info.plist", "apps/jstream-daemon/build.rs"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/apps/*"]
-->

The headless engine host ([ARCH › Shape](../../docs/ARCHITECTURE.md#shape)): it runs a
`jstream-core` `Engine` and serves it through `jstream-server`'s authenticated WebSocket
API on `127.0.0.1`, so `jstream-cli --url …` and the stdio MCP proxy `jstream-cli mcp`
can drive it, with `--lan` also on a TLS-only network listener for paired devices
([ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)) and with
`--jtunnel-accept` receiving JTunnel senders' audio
([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)), and turns on the server's MCP transport over streamable HTTP at `/mcp`, so
an agent can connect without the proxy. Like every host it only wires the engine to its interfaces
([ADR-0001](../../docs/adr/0001-library-first-engine.md)): each connection and each MCP
session gets its own `InProcessControl` session through the server's `Connector`. Layer 6, an app that links
core and server ([ARCH › Crate map](../../docs/ARCHITECTURE.md#crate-map)).

Contents (a first cut, the M1a host of [ROADMAP › M1](../../ROADMAP.md#m1)):
- **Startup** (`main.rs`): parses the command line, creates the log directory, installs
  the crash-report hook and the log subscriber (stderr and the log files, filtered by
  `--log-level` or `RUST_LOG`), opens the audit log, loads or creates the token, runs
  the tokio runtime,
  prints where it listens, and maps failures to exit codes.
- **Command line** (`args.rs`): a hand-rolled, pure parser ([Usage](#usage)).
- **YouTube** (`youtube.rs`): gives the engine YouTube with JStream's built-in OAuth
  client ([ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md)), or with a developer's client from `--youtube-client` or the
  environment ([Design](#design)).
- **Token file** (`token.rs`): reuses the token in an existing user-only file, or
  creates the file with a new random token, through `jstream_server::token_file`, which
  the desktop app's `--mcp` shares, and registers it with the crash reports' redaction;
  the device file beside it is `jstream_server::token_file::device_file`
  ([Design](#design)).
- **Serving** (`serve.rs`): builds the engine (with the audit log, the `--collection`
  file, the plugin folder, the effect packs folder and the placeholder outputs; on Windows a live one, through `live.rs`, that scans
  the CLAP plugins, and with the `cef` feature also opens browser sources, on
  macOS a live one on the macOS backends built so far, and on 64-bit Linux a live one
  on the Linux backends, which with the `cef` feature also opens browser sources,
  [Design](#design)), installs the signal handlers that stop it, then binds the server
  with MCP on, the UI settings file in the data directory and, with `--ui-dir`, the web
  UI's files.
- **Media Foundation check** (`main.rs`, `components.rs`, Windows only): exits with
  advice when Windows lacks Media Foundation or its AAC encoder, as N editions do
  ([Design](#design)).
- **Virtual camera registration** (`register.rs`, Windows only): the optional
  `--register-vcam` registers an administrators-only copy of the media source DLL
  shipped beside the daemon, `--unregister-vcam` removes it, and startup only logs the
  registration's state ([Design](#design)).
- **Live engine wiring** (`live.rs`, in the crate's library target `lib.rs`): the
  backends, the stream key store and the publish opener that make an engine live
  ([Design](#design)). It is a library so the integration tests build the daemon's own
  wiring on the platform fakes; nothing else depends on it.
- **Build script** (`build.rs`): delay-loads the Media Foundation DLLs on Windows
  (MSVC), so that check can run at all. On macOS it embeds `Info.plist`, the camera,
  microphone and system audio recording usage strings, in the binary's
  `__TEXT,__info_plist` section (ADR-0063 §11), so macOS can show those permission
  prompts without an app bundle. Its bundle identifier is
  io.github.jeffmhopkins.jstream.daemon<!--fact:macos-daemon-bundle-id-->, under the
  app ID io.github.jeffmhopkins.jstream<!--fact:macos-app-id-->. A daemon started from
  a terminal is attributed to the terminal app, which then needs the grant.
- **Log files** (`logs.rs`): the data directory, and the size-capped rotating log files
  ([Design](#design)).
- **Heap counters** (`heap.rs`, feature `heap-stats`, for perf runs only): counts the
  heap's allocations and writes the totals to a file ([Design](#design)).
- **Crash reports**: `jstream-crash`'s panic hook, which writes a redacted report into
  the log directory, and on Windows a minidump for a native crash
  ([ADR-0258](../../docs/adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md),
  [Design](#design)).
- **Tests** (`serve.rs`, `token.rs`, `args.rs` and `logs.rs` unit tests, the token
  registered for redaction, and the stream key registered through the live engine's
  `Redacting` store; `set_up` registering the stored YouTube token through the setup's
  secret hook, in `youtube.rs`; the real `connect_rtmp` failing against loopback servers without
  naming the key, through `serve::live_redacting`, in `serve.rs`; the publish opener and
  the live engine on the platform fakes, in `live.rs`; `tests/daemon.rs`, the built binary driven by
  `jstream-control`'s WebSocket client, a raw HTTP MCP client and raw HTTP UI
  requests, and stopped with
  SIGINT; `tests/e2e.rs`, the headless end to end on every OS: the engine as the
  daemon makes it live, on the platform fakes with the CPU compositor, behind the
  server with MCP on, where MCP sets the canvas to the fake display's size, builds a
  scene and creates an RTMP output to a local
  loopback sink and a recording, the WebSocket client sets the key and starts the
  stream, MCP starts the recording, and the test checks `stats.tick`, what the sink
  received and the recorded MP4. It runs in process, on the library's `live` and
  `rtmp`, the wiring `serve.rs` uses, so it runs the same on every OS;
  `tests/receiver/`, on Linux and macOS, the same wiring streaming to a real RTMP server
  and recording to MP4 and decoding what it got, and the built binary on its own
  backends streaming to one and recording, ignored by `cargo test` ([Real-receiver end to end](#receiver-e2e));
  `tests/delay_load.rs`, Windows MSVC only, which reads the built binary's PE headers to check that the
  backends' Media Foundation DLLs are delay-loaded and none is a load-time import;
  `tests/info_plist.rs`, which checks on every OS that `Info.plist` has each usage
  string and the bundle identifier `docs/facts.toml` names, and on macOS that the built
  binary carries it).

Not here yet: YouTube sign-in for users (it waits on JStream's own OAuth client,
[ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md)), YouTube outside Windows (the daemon sets up its OAuth token store
only there), and on Linux the UI's warning while
stream keys are in ADR-0071's fallback file, a default collection file, a
default port and a default token file
location ([Design › Open questions](#open-questions)).

Why a crate: it is a host binary of its own (ADR-0066 ships `jstream-daemon.exe` next
to the desktop app), and only an app may link both `jstream-core` and `jstream-server`
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)).

<a id="receiver-e2e"></a>
## Real-receiver end to end
<!-- @section
covers = ["apps/jstream-daemon/tests/receiver/**", "xtask/src/e2e_stream.rs"]
-->

`tests/receiver/` streams to a real RTMP server, records to MP4 and casts to a fake
Cast device, and checks what arrives, so going live and recording are tested end to end without a YouTube account.
`tests/e2e.rs` already drives the daemon's wiring, but on fake codecs and a
hand-written sink, so nothing it sends can be decoded. Here the engine is the one
`live.rs` builds, and only capture and the microphone are fakes. Their fake clock is
kept level with real time. Everything after them is real: the GPU compositor, the
platform's AAC and H.264 encoders, the RTMP publisher with its reconnects, `ffmpeg
-listen 1` as the server, which writes the stream to FLV, and the MP4 recorder.
`ffprobe` and `ffmpeg` then read the files back. One more test runs the built daemon
binary on its own backends, with nothing faked, against the same receiver.

It runs on Linux and macOS. On Linux the compositor runs on a software Vulkan adapter
(lavapipe) and the AAC encoder is JStream's own. On macOS the harness takes the codecs
and GPU interop the daemon builds there (`serve.rs`): VideoToolbox's H.264 encoder,
AudioToolbox's AAC-LC encoder, and the Metal GPU interop (`MetalGpu`), whose device the
engine composites on and whose encode targets the VideoToolbox encoder reads with no
copy, as the daemon does. CI runs it on
Linux in `e2e-stream` and on macOS in `e2e-stream-macos`
([R-GIT-003](../../docs/RULES.md#R-GIT-003)). On macOS the two tests that hold the
stream to a live pace (the stream on an encoder profile, and 60 fps) run in a step of
their own that reports without failing the job: the runner's paravirtual GPU reads
frames back slower than real time on some hosts, so the engine skips render ticks, and
each failure says how many. Anything after `--` on `cargo xtask e2e-stream` goes to the
test binary, which is how the job picks the tests.

On Linux the H.264 encoder is Cisco's OpenH264, Linux's software encoder
([ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)), when
`JSTREAM_E2E_OPENH264` asks for it. `cargo xtask e2e-stream --openh264-download`, which
CI runs, sets it to `download`: the harness installs the pinned release from Cisco's
server through `OpenH264Store::install`, as the app does, into one store the run's tests
share. `--openh264 <library>` names a copy of that release already on disk, which the
harness stores. Either way the store checks the library against the pin's SHA-256, and
`VaapiCodecs` loads it the way it loads a download. Otherwise the encoder is
`tests/receiver/x264.rs`, a test stand-in that pipes frames to `ffmpeg`'s libx264 in a
child process. Product code never encodes through FFmpeg
([R-DEP-002](../../docs/RULES.md#R-DEP-002)). The stand-in is for machines with no
route to Cisco.

The tests need `ffmpeg`, `ffprobe` and a GPU adapter (lavapipe will do on Linux), which
[R-TEST-004](../../docs/RULES.md#R-TEST-004) keeps out of `cargo test`, so they are
`#[ignore]`d. `cargo xtask e2e-stream` checks for the tools, on Linux points Vulkan at
lavapipe when it is installed, and runs them one at a time, in about a minute. On
macOS it refuses the OpenH264 options. They check:

- **A stream on an encoder profile.** H.264 at the canvas size and 30 fps, a keyframe
  every 30 frames, which from the second keyframe on is a second apart within 0.1 s,
  stretched by at most the render ticks the run skipped (#1012), and AAC stereo at 48 kHz with the microphone in it. The
  decoded pixels match the scene, and the file holds the frames the stats counted and
  lasts as long as their timestamps span. That span, in ticks, is those frames plus the
  render ticks the engine skipped over the run (`stats.tick` drops), within a second, so
  a runner stall, which stretches the wall-clock pts and counts skipped ticks rather
  than frames, doesn't fail it (#1007, #1010). Each `stats.tick` entry for the output has a rising uptime, growing totals,
  a bitrate that matches the bytes sent between ticks and stays at most a little above
  the profile's, no drops, and health `good`. The uptime counts from `output.start` and starts again at
  the next one.
- **60 fps is opt-in.** `canvas.set_frame_rate` 60 makes the program stream run at 60,
  with a one-second keyframe every 60 frames. The measured rate allows a few fps,
  because FLV stamps are whole milliseconds.
- **A vertical mix with an output filter.** A wide stream and a 180x320, half-rate
  stream run together. The vertical stream has a hue shift on its own video chain
  (FL-07), which gives it a dedicated session. Its receiver gets the canvas fitted in
  the middle, with black above and below, turned from red to green.
- **An output on another bus.** A stream on the master hears the microphone. A stream
  on a bus with no sends is silent, until a send into that bus.
- **A reconnect.** The server goes away mid-stream. The output reports `reconnecting`
  with health `poor`, and its uptime keeps counting. Once the server is back, the output
  reconnects by itself and goes `active`. It stays `poor` while the video lost in the
  outage is inside the health's ten-second window (#994). The new connection opens on a
  keyframe, with audio, and the test stops the output only once the receiver's file
  holds 2.5 s of video after the reconnect, not on the output's own frame count (#1141).
- **A recording.** An MP4 recording on an encoder profile is written as `<path>.part`
  while it runs, and `output.stop` renames it to its path. The file holds H.264 at the
  canvas size and 30 fps with a keyframe every 30 frames, AAC stereo at 48 kHz with the
  microphone in it, the scene's pixels, and the frames the output's stats counted.
- **The daemon binary on its own backends** (`binary.rs`). The built `jstream-daemon`
  runs as a user runs it, on the backends `serve.rs` builds, with no fakes and nothing
  in process. Its data, config and log folders are in the test's scratch folder. A
  client drives it over the WebSocket API: a red colour source, an RTMP output with its
  key and an MP4 recording, `output.start` on both. With an H.264 encoder the receiver
  and the recording must each get H.264 at the canvas size and AAC, with red pixels.
  - On Linux it has no session bus, so the stream key goes to ADR-0071's fallback
    file, which the test checks. Its encoder is VA-API, or OpenH264 in the daemon's
    store. Without one, as on a machine running the stand-in, the start must fail with
    a reason that names OpenH264 and VA-API. When `JSTREAM_E2E_OPENH264` is set, as on
    CI, the test copies the same library the other tests use (downloaded once, or the
    named file) into the daemon's store, where the daemon checks it against the pin, so
    the stream branch runs.
  - On macOS VideoToolbox is always there, so it must stream. The key goes to the
    Keychain, into a login keychain the test makes in its scratch home (macOS keeps the
    keychain list under `HOME`), so it never reaches the developer's own. The test
    first checks that `security` reads the list from that home, and stops if it
    doesn't. The item's output ID is one no real collection uses, and the test clears
    it at the end, pass or fail.

- **A cast to a fake Cast device** (`cast.rs`). The fake stands in for a TV, so the
  cast output is tested on every real part but the TV: it answers the engine's mDNS
  query for `_googlecast._tcp.local` on port 5353 (shared with the system's own
  responder, if any), takes the Cast v2 channel over TLS on a self-signed certificate,
  plays the Default Media Receiver (`LAUNCH`, `LOAD`, `MEDIA_STATUS`, pings both
  ways), and its player reads the playlist about once a second and fetches every
  segment from the engine's media server, as the receiver app does. Like a TV, it
  repeats its receiver and media status to every sender each second. The tests:
  - A healthy cast is found by `cast.devices`, launches, loads the stream and plays,
    and the device keeps fetching new segments with no failed fetch. Over 12 s of
    play the output says `starting` and `active` once and nothing more, and no
    `cast.devices_changed` goes out (#1943). `output.stop` stops the app on the
    device.
  - Someone else casting to the device fails the output, saying so.
  - A device that goes silent, as one losing power does, fails the output with "the
    device stopped answering" about 15 s later.

They don't cover what needs hardware: VA-API, NVENC, QSV, AMF, Media Foundation,
VideoToolbox's hardware encoders (the in-process tests ask for software, and CI's Mac runners have none), the virtual camera,
real capture devices, or the platform GPU paths.

<a id="usage"></a>
## Usage
<!-- @section
covers = ["apps/jstream-daemon/src/args.rs", "apps/jstream-daemon/src/main.rs", "apps/jstream-daemon/src/token.rs"]
-->

```sh
jstream-daemon --token-file ~/.config/jstream/token --port 4460 --output out_1
# token file: /home/me/.config/jstream/token (created, new token)
# mcp endpoint: (the same port, path /mcp)
# listening on ws://127.0.0.1:4460/api/v1/ws
JSTREAM_TOKEN_FILE=~/.config/jstream/token jstream-cli --url ws://127.0.0.1:4460 scene list
```

| Option | Meaning |
|---|---|
| `--token-file <path>` | The control token file. Default: the `JSTREAM_TOKEN_FILE` environment variable, which `jstream-cli` reads too. One of them is required. |
| `--port <port>` | The port on `127.0.0.1`. Default `0`: the OS picks a free one, and the URL line says which. |
| `--collection <path>` | Loads the collection from this JSON file. `collection.save` (`jstream-cli collection save`) writes the changes to it, so the next run starts where the last save left it ([ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)). Until then they are kept in `recovery` in the platform data directory, and the next run restores them unsaved, so a crash or a stop without a save loses nothing. Created, holding an empty collection with the four sample labels (Intro / outro, Gameplay, Overlay, Sponsor), if it doesn't exist. Default: none, the collection starts empty and is lost on exit. |
| `--effects-dir <dir>` | The folder of WGSL effect packs, one pack folder each, that the engine loads at startup and reloads when they change (`Engine::watch_effect_packs`, [jstream-core › Design](../../crates/jstream-core/README.md#design)). Each effect is a video filter kind, `<pack>/<effect>`, and each `[[source]]` a source kind, `<pack>/<source>` (ADR-0093). A missing folder holds no packs, and is watched for packs to appear. Default: `effects` in the platform data directory; without a data directory, no packs load. |
| `--plugin-dir <dir>` | Where installed WASM plugins and their grants are saved (`plugins.json`) and loaded from at startup, created if missing ([ADR-0076](../../docs/adr/0076-saved-wasm-plugins-and-manifest-requests.md)). A file there that can't be read, or that a newer version wrote, is logged at `error` and left as it is, and plugins aren't loaded or saved that run. Default: `plugins` in the platform data directory; without a data directory, plugins aren't saved. |
| `--ui-dir <dir>` | Serves the web UI's built files (`trunk build`'s `dist`) from this directory at `http://127.0.0.1:<port>/`. The browser asks for a user name and password: the password is the token (see **Web UI** below). A path that isn't a directory fails with exit code 1, before the token or collection file is written. Default: no UI. |
| `--lan` | Also listens for devices on the network ([ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)): a second listener, TLS only, that admits paired devices and never the control token. Its certificate is made on first use (see **Network access** below). Default: off. |
| `--lan-port <port>` | With `--lan`: the network listener's port, 1 to 65535. Default `4456`. |
| `--lan-bind <addr>` | With `--lan`: listen on this one address (not a loopback one) instead of every interface. Default: every interface. |
| `--jtunnel-accept <name@address:port>` | Receives from this JTunnel sender ([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)): a DAW plugin's tunnel name (1 to 31 bytes, no white space at either end) and the IPv4 LAN address and port it sends from, loopback, private or link-local. Repeatable, each name and each address and port once. A `network_audio` source naming the sender records its audio. One with an empty `sender` records the first one given, and a binding or reader that names no input reads every sender given, so give one sender when a collection binds with no names ([ADR-0221](../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)). Default: off, no JTunnel socket open. |
| `--jtunnel-no-state <name>` | Ignores the DAW state the sender `<name>`, accepted with `--jtunnel-accept`, sends ([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md) decision 1): its state packets are counted and dropped. Repeatable, each name once; a name no `--jtunnel-accept` accepts is a usage error. Default: an accepted sender's state is used, its transport, tracks, clips and so on becoming live data, read with `data.list` and `data.get`. |
| `--jtunnel-midi <name>` | Lets the MIDI the sender `<name>`, accepted with `--jtunnel-accept`, sends run the collection's MIDI action bindings ("Use this sender's MIDI", [ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md) decision 3, [ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)). Repeatable, each name once; a name no `--jtunnel-accept` accepts is a usage error. Default: off, its MIDI is drawn by the MIDI sources and runs no action binding. |
| `--lan-renew` | With `--lan`: make a new key and certificate before serving, for when the machine's names or addresses changed. Every paired device then checks the new fingerprint, and a native client that pinned the old one pairs again. |
| `--lan-quiet` | With `--lan`: don't announce the network listener on mDNS ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)). Default: announced as `_jstream._tcp.local`, so a device such as the Stream Deck plugin finds it without its address. |
| `--ptz-camera <spec>` | Lets this machine control a PTZ camera over VISCA ([ADR-0146](../../docs/adr/0146-ptz-cameras-shots-and-actions.md)), repeatable: `name@address:port`, then optionally `/visca_ip` (the default), `/udp` or `/tcp`, and `#n` for the camera's VISCA address (1 to 7, default 1), as in `wide@192.168.1.40:52381`. The address must be on the LAN ([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)), and names and addresses must not repeat. Default: none, so no PTZ socket is open. |
| `--ptz-controller <spec>` | Lets a PTZ controller drive a scene camera over VISCA ([ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md)), repeatable: `address:port`, then optionally `/visca_ip` (the default), `/udp` or `/tcp`, and `#n` for the VISCA address it answers as (1 to 7, default 1), then `=program`, `=preview` or `=scene:<scene id>` for what it drives, as in `192.168.1.10:52381=program`. The address is the one LAN interface it listens on, never every interface (ADR-0123 §5). Needs `--ptz-controller-allow`. Default: none, so no controller socket is open. |
| `--ptz-controller-allow <ip>` | A controller address the `--ptz-controller` endpoints answer, on the LAN, repeatable. Every other address is dropped and counted. |
| `--output <id>` | Adds a stopped placeholder output (repeatable), so `output start`, `output stop` and `output status` have something to act on. Where the daemon is live (Windows, macOS and 64-bit Linux) it has no target, so starting it fails: create outputs with `output.create` instead. |
| `--log-dir <dir>` | Where the log files, crash reports, Windows native minidumps and the audit log go, created (with its parents) if missing. Default: `logs` in the platform data directory (see **Log files** below). |
| `--log-level <spec>` | The log filter, in `RUST_LOG`'s syntax, which it overrides. |
| `--youtube-client <path>` | Windows, for developers: a Google OAuth client to use for YouTube sign-in instead of JStream's built-in one, the JSON Google Cloud gives for a "Desktop app" client (see **YouTube** below). Default: the `JSTREAM_YOUTUBE_CLIENT_ID` and `JSTREAM_YOUTUBE_CLIENT_SECRET` environment variables, else the built-in client. |
| `--register-vcam` | Windows, optional: registers the virtual camera for this machine from an administrators-only copy, then exits (see **Virtual camera** below). Takes no other options. |
| `--unregister-vcam` | Windows: removes the virtual camera's registration and its copy, then exits (see **Virtual camera** below). Takes no other options. |
| `-V`, `--version` | Prints the daemon and protocol versions. |
| `-h`, `--help` | Prints the help. |

A daemon built with the `heap-stats` feature, for perf runs only, also reads
`JSTREAM_HEAP_STATS`: the file it keeps its heap counters in ([Design](#design)).

- **The token file.** If it exists, its token (the file's text without surrounding
  whitespace) is reused, so clients keep working across restarts. If it doesn't, it is
  created with a new random token and a newline. An existing file that is empty, holds
  no valid token (visible ASCII, no spaces), is not a regular file, or that other users
  may access (on Unix, any group or other permission, mode bits `077`; on Windows, an
  owner other than you, SYSTEM or Administrators, or a DACL letting anyone else in), is
  refused with exit code 1, and left as it is. A new file is user-only on both.
  The parent directory must exist. The token itself is never printed.
- **Paired devices.** Devices paired with `jstream-cli pair`
  ([ADR-0044](../../docs/adr/0044-pairing-remote-browsers.md)) are kept in
  `<token file>.devices` beside the token file (for example `token.devices`): their
  names and token digests, never a token, user-only (mode `0600` on Unix, a protected
  DACL for SYSTEM and the user on Windows). It is created at the first pairing, so
  devices stay paired across restarts; deleting it unpairs them all. A device file that
  can't be read or parsed, or that other users may access (on Unix, any group or other
  permission; on Windows, another owner or a DACL entry letting anyone but the user,
  SYSTEM or Administrators in), is a startup failure (exit 1). A device token works on the
  daemon's own listener on `127.0.0.1`, and on the network listener with `--lan`.
- **Network access** (`--lan`, [ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)).
  A second listener on every interface (or `--lan-bind`'s address), port 4456 (or
  `--lan-port`), speaking TLS only and admitting paired devices only, never the control
  token ([jstream-server › The network listener](../../crates/jstream-server/README.md#design)).
  Every interface includes public Wi-Fi and any VPN the machine joins; `--lan-bind`
  keeps it to one network. Its key and self-signed certificate are made on first use
  and kept in `<token file>.tls` beside the token file, user-only and checked like the
  token file; the key never leaves it. The certificate names the host name, its
  `.local` name and the machine's address. It is never renewed silently: when those
  changed, the daemon says which names the certificate lacks at startup, and logs it
  at `warn`; `--lan-renew` makes a new one. Unless `--lan-quiet`, the listener is
  announced on mDNS as `_jstream._tcp.local` with the host name and port, so a device
  can find it; that admits no one
  ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)). To pair a device: start pairing with
  `jstream-cli pair`, open one of the `network:` addresses on the device, compare the
  certificate's fingerprint with the one the daemon printed, then enter the code (a
  browser pairs on `/pair`). Once paired, a new certificate warning on that device means
  continue only if the fingerprint matches the one the daemon shows
  ([ADR-0130](../../docs/adr/0130-browsers-keep-no-certificate-pin-v2.md)). On Windows
  and macOS the first start can raise the firewall's prompt. A certificate file that
  can't be read or made, or that other users may access, is a startup failure (exit 1),
  and so is a network port that can't be bound.
- **JTunnel** (`--jtunnel-accept`, [ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)).
  Off unless a sender is accepted. With one or more, the daemon starts the engine's
  JTunnel receiver after the backends (arrivals are stamped on the media clock), on one
  UDP socket on any interface and a port the system picks, and logs that port and the
  senders at `info`. A sender's address can't be outside loopback, private IPv4 and
  link-local, and the receiver drops everything not from an accepted sender, but for
  the answers to its mDNS query, which only list senders in `jtunnel.senders`
  ([jstream-core › JTunnel receiver](../../crates/jstream-core/README.md#contents-sources)).
  A sender is accepted per machine, on the command line, never from the collection.
  Its state is used unless `--jtunnel-no-state` names it (ADR-0171), and its MIDI runs
  action bindings only if `--jtunnel-midi` names it (ADR-0123 §3).
- **PTZ cameras** (`--ptz-camera`, [ADR-0146](../../docs/adr/0146-ptz-cameras-shots-and-actions.md)).
  Off unless a camera is listed. With one or more, the daemon starts the engine's PTZ
  control after the backends, one thread and socket per camera, and logs how many at
  `info`. A camera's address can't be outside the LAN ranges, two cameras can't share a
  name or an address and VISCA address, and replies from anywhere else are dropped
  ([jstream-core › PTZ cameras](../../crates/jstream-core/README.md#contents-media)).
  The cameras are listed per machine, on the command line, never from the collection,
  which names them only by name. A camera a drive left moving is sent a stop when its
  client disconnects and, best effort, when the engine shuts down; a daemon that is
  killed outright sends none.
- **PTZ controllers** (`--ptz-controller`, `--ptz-controller-allow`,
  [ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md)). Off unless
  an endpoint is listed, and an endpoint needs at least one allowed controller address.
  With one or more, the daemon opens them once the engine is built, each a thread and
  a socket on its one LAN address and a session of its own, logs how many at `info`, and
  keeps them until it stops serving. An endpoint answers only allowed addresses, and
  turns a controller's VISCA into `scene.drive_camera` and `scene.aim_camera` for its
  target ([jstream-core › PTZ controllers](../../crates/jstream-core/README.md#contents-media)).
- **UI settings.** What the web UI keeps on the engine, its dock and saved layouts, is
  in `ui-settings.json` in the platform data directory, the desktop app's file too, so a
  browser and the desktop app show the same workspace
  ([ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)). It is created at
  the first change; one that can't be read is logged and replaced on the next change,
  never a startup failure. Deleting it resets the layout to Editing.
- **Output.** On stdout: `token file: <path> (created, new token)` or
  `… (existing token)`, then `mcp endpoint: http://127.0.0.1:<port>/mcp` (point an MCP
  client there, with the token as `Authorization: Bearer <token>`), then
  `ui: http://127.0.0.1:<port>/` with `--ui-dir`, then with `--lan` one
  `network: https://<name>:<port>/ (TLS, paired devices only)` line for each name and
  address the certificate carries, `network certificate fingerprint (SHA-256): AB:CD:…`,
  ADR-0130's line that a new certificate warning means continue only if it matches,
  and a line when the certificate was just made, renewed or lacks today's names, then
  `listening on ws://127.0.0.1:<port>/api/v1/ws` once it
  serves (a script waits for this line), and `stopped` after a graceful stop. Errors go
  to stderr as `error: <message>`.
- **Web UI.** With `--ui-dir`, open the `ui:` address in a browser on the same
  machine. It asks for a user name and password: enter anything as the user name and
  the token file's contents as the password. The browser keeps them for the session
  and sends them on the UI's WebSocket connection too
  ([jstream-server › Design](../../crates/jstream-server/README.md#design)).
- **Logs.** The libraries' log lines go to stderr, never stdout, and to log files:
  connections accepted and refused (with the reason, never the token), handshakes,
  output actions, and how connections end. `--log-level`, else `RUST_LOG`, filters
  both with `target=level` directives and an optional bare default level, for example
  `--log-level jstream_core=debug,info`; unset or empty means `info`. A value that
  doesn't parse is a usage error (exit 2), reported before anything is created.
- **Log files.** Each run writes `jstream-daemon-<UTC time>-<pid>-<n>.log` in the log
  directory, and starts a new file when one would pass 10 MiB; the newest 10 log files
  are kept and older ones deleted, so the logs stay under about 100 MiB. The default
  directory is `logs` in the data directory: `%APPDATA%\JStream` on Windows,
  `~/Library/Application Support/JStream` on macOS, `$XDG_DATA_HOME/jstream` (else
  `~/.local/share/jstream`) elsewhere, or a `data` folder beside the exe when a file
  named `portable` sits there (ADR-0066). At `info` and above, the first line logged
  names the file. A log directory that can't be created, or a data directory that can't
  be found (no portable marker, and no `HOME` or `APPDATA`) without `--log-dir`, is a startup failure (exit 1), before the token
  file is touched. On Unix the directories it creates are mode `0700` and the files
  `0600`; on Windows the files (logs and crash reports, which `jstream-crash` makes through
  `logs::create_new`, #656) are created with a protected DACL for SYSTEM and the user,
  and the directories keep what they inherit.
- **Crash reports.** A panic writes `crash-<UTC time>-<pid>-<n>.txt` into the log
  directory and prints `crash report: <path>` to stderr; the newest 10 are kept. An
  effect pack whose shader panics the validator writes none (unless its load thread
  can't start): it is logged as a pack that failed to load.
  Nothing is uploaded ([R-SEC-004](../../docs/RULES.md#R-SEC-004)): attach the report
  to a bug report yourself. What it holds is in [Design](#design). On Windows a native
  crash (an access violation, not a panic) also writes `crash-<pid>-<n>.dmp` there
  ([ADR-0258](../../docs/adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md));
  the newest three are kept.
- **Stopping.** Ctrl-C (SIGINT) or SIGTERM on Unix, Ctrl-C or Ctrl-Break on Windows:
  it stops accepting connections, closes the open ones (their clients see
  `Disconnected`, and event streams end) and exits 0. Without `--collection` the
  engine's state is lost.
- **YouTube (Windows).** Streaming to YouTube needs no sign-in: use **Going live**
  below with YouTube Studio's RTMPS URL and stream key. Signing in, for the
  `youtube.*` calls, uses JStream's own OAuth client
  ([ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md)). This build's built-in client is still
  empty, so `youtube.status` answers `unavailable` and the startup log says so. With a
  client (the built-in one, or a developer's below), `youtube.status` answers
  `signed_out` and `youtube.sign_in` returns Google's consent URL; once approved, the
  account's refresh token is kept in Credential Manager, so a restart stays signed in. The `youtube.*` calls
  are a person's tools, over the WebSocket API: MCP has no `youtube` tool ([ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md) §3).
  A developer can test with their own Google Cloud OAuth client of type "Desktop
  app", with the YouTube Data API v3 enabled: pass its downloaded JSON with
  `--youtube-client`, or set `JSTREAM_YOUTUBE_CLIENT_ID` (and
  `JSTREAM_YOUTUBE_CLIENT_SECRET`, if it has one). Never commit it. Off Windows,
  YouTube is `unavailable`. A client file that can't be read or holds no `client_id`,
  or a secret set without an ID, is a startup failure (exit 1); the message names the
  file but never its contents or the secret
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).
- **Going live (Windows, macOS and 64-bit Linux).** `output.create` with an RTMP(S)
  server URL, then `output.set_key` (stored in Windows Credential Manager, the login
  keychain on macOS, or on Linux the Secret Service, else the `0600` file
  `~/.config/jstream/secrets`, [ADR-0071](../../docs/adr/0071-linux-secret-store.md)),
  then `output.start` connects and streams. The publish opener reads the key under the
  name the engine gives it (`Engine::stream_key_name`, scoped to the open collection
  file, [ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md)). The daemon
  keeps no recent-projects list. A start fails with `action_failed` and a
  reason that says what to fix when the output has no target (a `--output`
  placeholder), no stream key, or the key can't be read. On Linux it also fails, naming
  both ways to get one, when the machine has no H.264 encoder: neither VA-API nor
  Cisco's OpenH264, which is downloaded on the user's request
  ([ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)). Elsewhere
  (32-bit Linux and other Unixes), `output.start` only steps the placeholder state
  machine and `output.set_key` fails: there is no key store.
- **Media Foundation (Windows).** On a Windows without Media Foundation (an N or KN
  edition without the Media Feature Pack, or Windows Server without its "Server Media
  Foundation" feature), the daemon logs the problem, prints `error: Media Foundation
  is not installed: <what to install>` and exits 3, after creating the log directory
  and before touching the token file. If Media Foundation is there but has no AAC
  encoder, it does the same with `error: Media Foundation's AAC encoder is not
  installed: …`. Listing the codecs fails with exit 1.
- **Virtual camera (Windows).** Registering the camera is optional, and only these
  two flags do it or ask for elevation
  ([ADR-0066](../../docs/adr/0066-portable-windows-distribution-v2.md)).
  `jstream-daemon --register-vcam` copies the `jstream_vcam_windows.dll` beside the
  daemon to `%ProgramFiles%\JStream\vcam\`, a folder only administrators can write to,
  and registers that copy machine-wide, as the Windows camera Frame Server requires. The
  DLL in the daemon's own folder is never registered. From a normal prompt it shows one
  UAC prompt and runs itself elevated, without a window. It prints `virtual camera:
  registered <copy>, a copy of <dll>`, adding the old path when something else was
  registered, or `virtual camera: already registered (<copy>)` without asking for
  elevation when the copy already has this DLL's content. After an update whose DLL
  changed, running it again replaces the copy: a new opt-in, with its own prompt.
  `jstream-daemon --unregister-vcam` removes the registration and the copy's folder,
  with one prompt, or prints `virtual camera: not registered` without one. A copy the
  camera still has loaded can't be deleted: the registration is removed, it exits 1
  and says to close the camera's apps and run it again. A missing DLL, a declined
  prompt or a failed step exits 1; from an administrator prompt the error says what
  failed. At startup the daemon only reports: a warning when the registration names a
  DLL outside that folder or a copy whose content differs from this DLL's, saying
  registering again is optional, and an `info` line when there is none. Elsewhere both
  flags fail with exit 1.
- **Collection file.** With `--collection`, the engine loads the file at startup
  (upgrading an older version) and writes it only when a client saves
  (`collection.save`, `jstream collection save`), atomically, before the call returns
  ([ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)). Until
  then each change that leaves the collection unsaved is kept in a recovery file in
  `recovery` in the data directory, and a start after a crash or a stop without saving
  restores it, marked unsaved and recovered. A file that can't be read, holds no
  collection the engine can load, or can't be created is a startup failure (exit 1)
  naming the file and what is wrong, and the file is left as it is. A recovery file
  that can't be written is logged at `error` and tried again with the next change; the
  call still succeeds. Undo history is not saved. Nothing stops two daemons from using
  the same file: each saves over the other's changes, so give each its own.
- **Plugin folder.** Installed WASM plugins are saved in `plugins.json` in
  `--plugin-dir`, by default `plugins` in the platform data directory, and each that was
  enabled is loaded again at startup, once the engine is built. A plugin that no longer
  loads stays disabled, and the log says why. Unlike the collection file, a plugins file
  the engine can't read doesn't stop the start: it is logged and left as it is. As with
  the collection file, nothing stops two daemons from using the same folder, which the
  default makes likely: both run the saved plugins and each saves over the other's
  changes, so give each its own `--plugin-dir`. No command removes an installed plugin
  yet.
- **Audit log.** Every batch, undo, redo and action, by any client, is one JSON line
  in `audit.jsonl` in the log directory: the time, the client's ID and `hello` name
  (`device:<name>` for a paired device),
  the call and its edits by name, the output an action names, the `rev` before and
  after, and the result code. Never a call's arguments, so never a stream key
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). The engine also keeps the last 100
  entries in memory, each with a sentence saying what it did, for `activity.list`
  ([ADR-0083](../../docs/adr/0083-activity-log-over-the-protocol.md)); those sentences
  are not written to the file. When it would pass 8 MiB it becomes
  `audit.1.jsonl`, replacing the one before. Both files are created user-only (mode
  `0600` on Unix, a protected DACL for SYSTEM and the user on Windows), and so is each
  save of the collection file. A log that can't be opened is a startup failure (exit 1),
  and so, on Windows, is an existing `audit.jsonl` whose owner or DACL lets anyone but
  you, SYSTEM or Administrators in; the error says why.

| Exit code | Meaning |
|---|---|
| 0 | Stopped by a signal, printed the help or version, or registered or unregistered the virtual camera (`--register-vcam`, `--unregister-vcam`) |
| 1 | Failed: `--register-vcam` or `--unregister-vcam` could not finish (or isn't on Windows), the log directory, a log file or the audit log can't be created, the collection file can't be read, loaded or created, the YouTube client file can't be read or holds no client, the token file is unusable or can't be created, the device file is unusable, the network certificate file can't be read, made or written (`--lan`), the media clock can't be opened, or on macOS a backend refuses to open (a release below the floor), the port or the network port can't be bound, the `--ui-dir` directory isn't one, the signal handlers or runtime can't be set up, or the server failed while serving |
| 2 | Usage: the command line could not be parsed, names no token file, or `--log-level` or `RUST_LOG` doesn't parse |
| 3 | Windows only: Media Foundation or its AAC encoder is not installed (see **Media Foundation** above) |

<a id="design"></a>
## Design
<!-- @section
covers = ["apps/jstream-daemon/src/**", "apps/jstream-daemon/Cargo.toml", "apps/jstream-daemon/build.rs"]
depends_on = ["crates/jstream-server/README.md#design", "crates/jstream-core/README.md#design", "crates/jstream-core/README.md#snapshots", "crates/jstream-core/README.md#outputs", "crates/jstream-core/README.md#wasm-plugins", "crates/jstream-core/README.md#logging", "crates/jstream-core/README.md#audit-log", "docs/ARCHITECTURE.md#persistence"]
-->

- **One engine, a session per connection.** `serve.rs` builds one `Engine` and hands
  the server a `Connector` that calls `Engine::connect()`, so every WebSocket client
  gets its own `InProcessControl` (its own `client_id`) on the shared engine, and sees
  every other client's events ([jstream-core › Design](../../crates/jstream-core/README.md#design)).
  The daemon never touches the protocol itself. The connector holds the engine in an
  `Arc`; the server, and through it every session, keep it alive.
- **Live on Windows** (`serve.rs`). Under `cfg(windows)` the engine gets the
  `jstream-platform-windows` backends (`QpcClock`, `WgcCapture`, `MfVideoDevices`,
  `WasapiAudio`, `MfCodecs`, `WindowsGpu`, `MfMediaDecoders`, and `WindowsVcam` as the
  virtual camera, so a `virtual_cam` output's `output.start` publishes the program as a
  webcam; that start fails with the sink's reason on a Windows without
  `MFCreateVirtualCamera` (before Windows 11) or before `--register-vcam`),
  `WindowsCredentials` as its
  stream key store (`with_key_store`; `serve.rs`'s `live_redacting` puts it behind
  `jstream_crash::Redacting` before calling `live`, so each key is registered with the crash reports' redaction, [Crash reports](#design)), and a
  publish opener (`with_publish_opener`).
  Creating the backends opens no device; each opens what it needs when a pipeline
  starts, or for the capture and video-device backends, when a preview shows a display,
  window or webcam (a webcam's one open is shared with the output's). The GPU context
  is the exception: given its backends, the engine opens it on its snapshot thread to
  compile the collection's scenes ahead of their first frame
  ([jstream-core › Snapshots](../../crates/jstream-core/README.md#snapshots), *Priming*). A `jstream-clap-scan` thread then scans the CLAP plugins with
  `WindowsPluginHosts` (`Engine::scan_clap_plugins`), so they appear in `kind.list` as
  audio-filter kinds once found, and the engine logs each file it couldn't scan; the
  daemon serves meanwhile. The engine keeps the hosts, rescans with them on
  `plugin.clap_rescan`, and from then on starts a
  `jstream-plugin-host.exe` for each CLAP filter in an audio chain (a source's, the
  master's or an output's). Without
  `jstream-plugin-host.exe` beside the daemon every file fails to scan, and is logged.
  When the hosts can't be set up, the daemon tells the engine why
  (`Engine::set_clap_unavailable`), and `plugin.clap_scan` reports it. On macOS and
  Linux the daemon tells the engine "CLAP audio plugins are available on Windows."
- **Live on macOS** (`serve.rs`). Under `cfg(target_os = "macos")` the engine gets
  the `jstream-platform-macos` backends built so far (`macos_backends`):
  - `MachClock`, `ScreenCaptureKitCapture`, `AvFoundationVideoDevices`, `CoreAudioIo`,
    `VideoToolboxCodecs` and `AvMediaDecoders`;
  - `MetalGpu`, the engine's device on Metal, which ScreenCaptureKit and the webcams
    deliver GPU frames to and whose encode targets VideoToolbox encodes with no copy;
  - no virtual camera, no CLAP scan and no YouTube sign-in;
  - `MacosKeychain` as its stream key store, behind `jstream_crash::Redacting` with
    the daemon's `Secrets` through `live_redacting` as on Windows, and the same
    publish opener.

  Capture, webcams and Core Audio refuse a release below the floor when created, which fails
  startup. Creating them asks for no permission: that happens when a pipeline first
  uses them.
- **Live on Linux** (`serve.rs`, 64-bit, as `LinuxBackends` is). Under
  `cfg(all(target_os = "linux", target_pointer_width = "64"))` the engine gets the
  `jstream-platform-linux` backends
  (`linux_backends`, [ADR-0060](../../docs/adr/0060-linux-platform-support.md)):
  - `LinuxBackends` for the session `Session::from_env` reports: `MonotonicClock`,
    `PortalCapture` (its restore tokens in the data directory's `capture-tokens`
    folder, so a portal grant survives restarts), `V4l2Devices`, PipeWire audio, else
    ALSA, and `VaapiCodecs`. The audio choice is logged, and so is why PipeWire wasn't
    used, since desktop and application audio need it;
  - `LinuxGpu` as the GPU interop. On a machine without a Vulkan hardware adapter its
    `open_device` fails, and the engine composites on its own software device with CPU
    frames, as core logs. That software device is a Vulkan driver, Mesa's lavapipe
    (`mesa-vulkan-drivers` on Debian, Ubuntu and Fedora), so a machine without a GPU
    needs it installed. Without any adapter the daemon logs a warning at startup naming
    that package (`jstream_core::no_adapter_warning`), and `video.snapshot` and
    `output.start` fail with `action_failed`, naming it too (#1073);
  - `LinuxMediaDecoders` for media files, as far as
    [ADR-0072](../../docs/adr/0072-linux-media-file-decoding.md)'s decoders are built
    (the crate's README lists what plays); any other file fails with its reason. No CLAP
    scan and no YouTube sign-in;
  - `LoopbackVcam` as the virtual camera
    ([ADR-0156](../../docs/adr/0156-linux-virtual-camera-through-v4l2loopback.md)): a
    `virtual_cam` output writes I420 frames to a v4l2loopback device the user has
    loaded. The daemon never loads the module or runs anything as root; a start without
    a device fails, naming the package and the `modprobe` command;
  - `LinuxSecrets` as its stream key store
    ([ADR-0071](../../docs/adr/0071-linux-secret-store.md)): the Secret Service, else
    the `0600` file `secrets` in the config folder. At startup the daemon logs
    ADR-0071 §4's warning once while that file holds a secret; it names the file, never
    a key. A machine with neither an absolute `XDG_CONFIG_HOME` nor `HOME` fails startup.
    The store sits behind `jstream_crash::Redacting` through `live_redacting`, with the
    same publish opener as on Windows.

  H.264 comes from VA-API, else from Cisco's OpenH264 in the data directory's
  `codecs/openh264` once the user has downloaded it
  ([ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)). Until one of
  them is there, `output.start` fails with the platform's reason, which names both. AAC
  is JStream's own encoder. Creating the backends lists the audio devices and probes
  the VA-API render nodes, and opens nothing else: the portal is asked when a pipeline
  first captures. A headless machine has no screen capture, but streams every other
  source. Startup fails when neither PipeWire nor ALSA can be used (the error names both
  reasons and how to fix them), when there is no config folder for the key store, or
  when the media clock can't be read.
- **Elsewhere** (32-bit Linux and other Unixes) there are no backends yet, so outputs
  stay the placeholder state machine
  ([jstream-core › Design](../../crates/jstream-core/README.md#design)).
- **The publish opener.** On each `output.start` it reads the output's server URL with
  `Engine::output_kind` and its key from the store, then calls `connect_rtmp`, so each
  start connects anew. It fails the start with its own reason (`PublishError::new`)
  when the output is not in the collection, is a kind it can't publish, has no key, or
  the store fails; no reason carries the key
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)), and `connect_rtmp`'s errors don't
  either. The engine stores the opener, so the opener holds only a `Weak` to the
  engine's `Arc`, set once the engine is built: a strong handle would be a cycle that
  keeps the engine and its running pipeline alive after the server lets go. The
  opener upgrades it only to read the target. `live` (`live.rs`, in the library
  target) is that wiring over any backends, key store and connect function, and `rtmp`
  the `connect_rtmp` connect function: `serve.rs` passes them the platform's backends
  and key store (behind `jstream_crash::Redacting`, which the binary adds, so the
  library never sees it), and the tests (`live.rs`'s and `tests/e2e.rs`) the platform
  fakes, so the end-to-end test runs the daemon's wiring, not a copy of it.
- **Engine load.** `serve.rs` starts the engine's stats heartbeat, so a client gets a
  `stats.tick` about once a second while no output runs, and hands the engine the
  process CPU reader on Windows (`WindowsProcessCpu`), macOS (`MacosProcessCpu`) and
  Linux (`LinuxProcessCpu`), for the ticks' `load` (protocol 0.48). Elsewhere the ticks
  leave `cpu_ms` out. On Windows it also hands it `WindowsProcessGpu`, the GPU Engine
  counters' reader, for the load's `gpu_permille` (protocol 0.216), when those counters
  open; elsewhere, or where they don't, the ticks leave it out. On Windows (`WindowsThreadCpu`), macOS (`MacosThreadCpu`) and
  Linux (`LinuxThreadCpu`) it also hands it the thread CPU reader, for `profile.get`'s
  threads ([ADR-0103](../../docs/adr/0103-per-item-performance-profile.md)). On
  Windows it hands it `WindowsThreadPriority` too, so the program stage's render and
  mixer threads run in their MMCSS tasks
  ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §8).
- **Media Foundation check and delay-load.** The `windows` crate imports Media
  Foundation's DLLs as load-time imports, so on a Windows without Media Foundation
  the loader would refuse to start the binary, naming a DLL, before `main` runs.
  `build.rs` links the binary (and its unit-test harness, which `link-arg-bins` also
  reaches, but not the integration tests) with `/DELAYLOAD` for each DLL
  the daemon's backends import from (`mfplat.dll` for `MfCodecs`, `MfVideoDevices`
  and `MfMediaDecoders`, `mf.dll` for `MfVideoDevices`, `mfreadwrite.dll` for
  `MfVideoDevices` and `MfMediaDecoders`, `mfsensorgroup.dll` for `WindowsVcam`) and
  `delayimp.lib` when the target is MSVC, so each loads on the first call into it.
  `main.rs` runs `jstream_platform_windows::check_media_foundation` right after
  logging starts, before the engine is built or anything else calls Media Foundation,
  then lists `MfCodecs`' codecs and requires an AAC encoder (`components.rs`, plain
  data in and out, tested everywhere), since every stream's audio needs one. Either
  failure is a `MissingComponent`, mapped to exit code 3 with its advice.
  Only DLLs the binary imports from are listed. The linker ignores one it doesn't with
  warning LNK4199, which doesn't fail CI: rustc reports it through the `linker_messages`
  lint, which ignores `-D warnings`. `tests/delay_load.rs` is what catches a stale entry
  (below). The startup check
  doesn't cover `mfsensorgroup.dll`, since the daemon serves without a camera:
  `WindowsVcam::start` checks that it exports `MFCreateVirtualCamera` before calling
  it, so a Windows 10 gets an `output.start` error, not a delay-load
  exception.
  `tests/delay_load.rs` checks the built binary's import tables: each DLL in its own
  copy of the list must be in the delay-import table and none in the import table. So
  CI's Windows job proves `/DELAYLOAD` applies to the `windows` crate's raw-dylib
  imports, and fails when a listed DLL is no longer imported. It checks only the DLLs
  it lists, so a DLL added to `build.rs` alone, or a new Media Foundation import listed
  nowhere, gets past it.
- **Virtual camera registration** (`register.rs`). `--register-vcam` and
  `--unregister-vcam` are separate modes that exit without serving, so they create no
  logs or token. The copy, DACL and registry work is `jstream-platform-windows`'s
  (`register_vcam`, `unregister_vcam`), because the daemon has no `unsafe`. A
  non-elevated daemon doesn't write: it relaunches itself elevated with the same fixed
  argument (`run_elevated`), then reads the registration back
  (`vcam_registration`, which compares the copy with the shipped DLL by content), so
  success is judged by what the registry and the copy hold rather than by the hidden
  child's output. A registration whose copy already has this DLL's content is left
  alone, so repeating the command never prompts. The startup check (`log_status`) only
  logs, and never prompts: the daemon serves without the camera, and
  `WindowsVcam::start` refuses to start an unregistered camera on its own.
- **YouTube** (`youtube.rs`, `serve.rs`). `youtube::client` reads a developer's OAuth
  client from `--youtube-client`'s file (Google's `{"installed": {…}}` download, or the two
  fields at the top level), else from the environment, holding the secret as a
  `Secret` so it never prints. A JSON error reports only its line and column, because
  serde_json's messages can quote a value. `main` reads it after the audit log opens
  and before the token is touched. `serve.rs` then calls `Engine::with_youtube` with
  that client, else with `YoutubeSetup::built_in` (JStream's client, [ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md), `None`
  while it is empty), over `jstream_youtube::HttpsTransport` (the OS's root store) with
  `WindowsCredentials` behind `jstream_crash::Redacting` as the token store (so each refresh
  token is redacted from crash reports, [Crash reports](#design)), before the engine
  goes live; core keeps the
  token under its fixed account ID. Off Windows there is no OAuth token store, so a
  developer's client is dropped with a warning. Neither an empty built-in client nor a
  transport that can't be built stops the daemon: YouTube is optional (ADR-0058).
  `youtube::set_up` is the developer's-client call over any transport and store, which
  is how the test runs it on `jstream-youtube`'s fake.
- **Collection file and audit log** (`serve.rs`, `main.rs`). The daemon only passes
  them to the engine: `Engine::with_recovery_folder` names `recovery` in the data
  directory (`jstream_platform::paths::RECOVERY_DIR`) before
  `Engine::with_collection_file` loads the collection, which the engine then keeps
  unsaved changes for and saves on `collection.save`, and `with_audit` takes a `jstream_core::AuditFile`, whose writer thread appends
  entries off the engine's locks, so a slow disk never delays a call
  ([jstream-core › Design](../../crates/jstream-core/README.md#design)). The `--output`
  placeholders are declared outputs, which a loaded collection never removes, so they
  are added after the load only for reading order. The audit log lives in the log
  directory, which the daemon already creates (user-only on Unix) and which `--log-dir`
  moves, rather than in a directory of its own. Its entries are written as they come;
  on a graceful stop the writer finishes the queue when the engine is dropped. Without `--collection` nothing is saved, as before
  ([Open questions](#open-questions), 6).
- **Plugin folder** (`main.rs`, `serve.rs`). `main` fills in `--plugin-dir`'s default
  from `jstream_platform::paths::data_dir`, so `serve::engine` saves plugins only where
  `Options` says; the daemon's tests, which build engines from default `Options`, save
  none. `serve::engine` calls `Engine::open_plugin_dir` last, after the backends, the
  credential stores and the browser, because a saved plugin keeps a handle to the engine
  as it is then and must act through its media host; it does the rest
  ([jstream-core › Design](../../crates/jstream-core/README.md#design), *WASM plugins*).
- **Effect packs** (`main.rs`, `serve.rs`). `main` fills in `--effects-dir`'s default
  the same way (`paths::EFFECTS_DIR` in the data directory), so the daemon's tests watch
  no folder. `serve::engine` calls `Engine::watch_effect_packs` once the engine is built,
  on every platform: packs are drawn by the compositor, which needs no platform
  backend.
- **Browser sources** (`serve.rs`, feature `cef`, Windows and 64-bit Linux). Built with
  `--features cef`, the daemon gives the engine `jstream-browser`'s CEF backend
  (`Engine::with_browser`), so `browser` sources open their pages
  ([jstream-browser › Purpose](../../crates/jstream-browser/README.md#purpose)). It does
  so after `with_backends`, through a clone of the live engine (clones share its
  sources), so pages start on the media clock. The engine hands the backend its one GPU
  context, on the media adapter, with `use_device` before any page opens, so a page's
  first paint already lands on the device every compositor draws on
  ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §5). CEF
  runs only in the sandboxed browser helper, which the backend starts with the first
  page ([ADR-0048](../../docs/adr/0048-sandboxed-browser-helper.md)): the helper
  (`jstream-browser-helper.exe`, CEF's bootstrap exe renamed, and
  `jstream-browser-helper.dll`) and CEF's runtime files must be in the `browser` folder
  beside `jstream-daemon.exe`, as the portable zip has them, or next to it. CEF's cache
root is the data folder's `daemon\cef`, not the app's `cef`: CEF refuses to start on a
folder another process is using, so the daemon couldn't start pages while the app ran
(#1187). On Linux
  the helper is the `jstream-browser-helper` executable with `libcef.so` and CEF's
  runtime files beside it, in the `browser` folder `cargo xtask browser-linux` lays out,
  beside `jstream-daemon` or next to it, and no device is opened: pages paint in
  software and hand the engine CPU frames
  ([ADR-0095](../../docs/adr/0095-browser-helper-on-linux.md)); the helper needs a user
  other than root for Chromium's sandbox. Either way its cache is the data directory's `cef` folder (else the log
  directory's) and its log the log directory's `cef.log`. Nothing about the browser
  stops the daemon: a device that won't open leaves pages playing audio with their
  frames dropped, a daemon whose own path is unknown leaves browser sources empty, and
  a missing helper or missing CEF files fail the page that opens, not the daemon; the
  first two are logged at `warn`. While the program stage runs, the engine lends the
  backend the stage's own GPU context in place of that device (`Engine::use_gpu`), so
  pages paint where the compositor samples them and are drawn into the mix; it takes
  the context back when the stage stops, or when the stage leaves the GPU path mid-run
  (its pages then deliver no frames for the rest of that stage), leaving the backend
  with no device, so the device the daemon opens covers only paints before the first
  stage
  ([jstream-core › Design](../../crates/jstream-core/README.md#design), *Live sources*).
  The daemon doesn't build or link CEF (only the helper does); the
  feature is off by default
  ([jstream-browser › Open items](../../crates/jstream-browser/README.md#open-items)).
  `dox` type-checks the wiring without downloading CEF, as CI's Windows and Linux clippy
  do. Without the feature, `browser` sources show
  nothing, as on other platforms. `browse` is that wiring over any backend, which is how
  the tests run it on `jstream-browser`'s fake.
- **MCP over streamable HTTP.** `serve.rs` sets `ServerConfig::mcp`, so the server
  answers MCP at `/mcp` on the same port, with its default MCP session cap and idle
  timeout. Each MCP session is one more engine client through the same `Connector`, so
  an agent's edits form their own undo history
  ([jstream-server › Design](../../crates/jstream-server/README.md#design)). There is
  no option to turn it off: it is behind the same token as the WebSocket API, which
  already gives full control ([ADR-0006](../../docs/adr/0006-mcp-full-access.md)),
  except YouTube's account features, which MCP leaves out ([ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md) §3).
- **Listening.** The host's own listener is always `127.0.0.1` (`ServerConfig::new`,
  with only the port, MCP, the UI directory and the network listener changed): the
  server's `Host`, `Origin` and token checks apply unchanged
  ([jstream-server › Design](../../crates/jstream-server/README.md#design)), and
  `ServerConfig::tls` stays off there, so `/pair` on it is 404. Other devices reach the
  daemon only through `--lan`'s network listener
  ([ADR-0104](../../docs/adr/0104-network-listener-over-tls.md)), opt-in: TLS only, a
  paired device's token or cookie only, and the browser pairing page and device cookie
  ([ADR-0047](../../docs/adr/0047-browser-pairing-page-and-device-cookie.md)) served
  there. It binds every interface by default, so a phone on the same Wi-Fi reaches it
  with nothing more; `--lan-bind` keeps it to one address (#1129 N3). The port is fixed
  (4456 unless `--lan-port`) so a paired device's address stays the same across
  restarts. `network_config` (`main.rs`) loads or makes the certificate beside the
  token file with the machine's names (`jstream_server::machine_names`), reports names
  it lacks rather than renewing, and renews only on `--lan-renew`. It sets
  `NetworkConfig::announce` unless `--lan-quiet`, so the listener is announced on mDNS
  ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)).
- **The device file** (`token.rs`, `main.rs`). The daemon names
  `ServerConfig::device_file` as the token file's path plus `.devices`, so the devices
  live and move with the token they stand beside, and deleting the two together resets
  every credential. The server owns the file: it loads it at bind, writes it, and keeps
  only BLAKE3 digests in it
  ([jstream-server › Design](../../crates/jstream-server/README.md#design)).
- **The UI settings file** (`main.rs`, `serve.rs`). The daemon names
  `ServerConfig::ui_settings_file` as `ui-settings.json` in the data directory
  (`jstream_platform::paths::UI_SETTINGS_FILE`), the file the desktop app names too, so
  a browser of the daemon and the desktop app show the same workspace
  ([ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)). With no data
  directory the settings live in memory. The server owns the file, as it owns the device
  file.
- **The warm scenes file** (`serve.rs`). The engine keeps the warm budget
  (`studio.set_warm`, ADR-0117 §7) in `warm-scenes.json` in the data directory
  (`jstream_platform::paths::WARM_SCENES_FILE`, `Engine::with_warm_file`), the file the
  desktop app names too. With no data directory it lives in memory.
- **The 3D rendering file** (`serve.rs`). The engine keeps the 3D rendering switches
  (`studio.set_rendering`,
  [ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)) in
  `rendering.json` in the data directory (`jstream_platform::paths::RENDERING_FILE`,
  `Engine::with_rendering_file`), the file the desktop app names too. With no data
  directory they live in memory.
- **Recordings** (`serve.rs`,
  [ADR-0262](../../docs/adr/0262-a-recording-output-records-into-a-folder.md)). A folder
  recording output with no folder of its own records into `JStream` in the person's
  Videos folder (`jstream_platform::paths::RECORDINGS_DIR`; the shell's known folder on
  Windows, `Engine::with_recordings_folder`), and the engine keeps the last recording's
  encoding in `last-recording.json` in the data directory
  (`jstream_platform::paths::LAST_RECORDING_FILE`, `Engine::with_last_recording_file`),
  the file the desktop app names too. With no Videos folder such an output's start
  fails; with no data directory the encoding lives in memory. A collection the daemon
  creates (`--collection` naming no file yet) starts with the `recording` output.
- **The token** ([ARCH › Persistence](../../docs/ARCHITECTURE.md#persistence): a random
  token in a user-only file). New tokens are 32 bytes from the OS's random source
  (`getrandom`), written as 64 lowercase hex characters, so they fit an `Authorization`
  header unchanged. The file is created new (`CREATE_NEW` on Windows), so a file that
  appears meanwhile is never replaced, and user-only: mode `0600` on Unix, and on
  Windows a protected DACL for SYSTEM and the user set by the same `CreateFileW` call
  (`jstream_platform_windows::create_private_file`, #344), so it never has a shared
  folder's inherited entries. An existing file is refused, with "delete it to get a new
  token", if other users may access it: on Unix any group or other permission; on
  Windows (`check_private_file`) an owner other than the user, SYSTEM or Administrators,
  a missing or null DACL, or an allow entry giving anyone else more than reading its
  descriptor or attributes. Administrators are trusted as root is on Unix. The random bytes are drawn
  before the file is created, and a failed write removes the file, so no empty or
  partial token is left to be reused. Reusing an existing token keeps configured
  clients working; rotating it means deleting the file and restarting.
- **Signals.** The handlers are installed before the server binds, so a failure is a
  startup error (exit 1) rather than a daemon that can't be stopped gracefully. The
  signal future is `serve_with_shutdown`'s, which closes open connections with close
  code 1001.
- **Output through writers, errors with `anyhow`.** Clippy denies `print!`
  ([R-RS-005](../../docs/RULES.md#R-RS-005)), so output goes through locked stdout and
  stderr handles. Output is best effort: with stdout closed the server still runs.
  Failures are `anyhow` errors printed with their causes (apps may use `anyhow`,
  [R-RS-003](../../docs/RULES.md#R-RS-003)); only the exit code's kind matters, so no
  typed error is needed, unlike `jstream-cli`'s one code per protocol error.
- **Logging.** The libraries log through `tracing`; as the host, the daemon installs
  the one subscriber ([R-RS-005](../../docs/RULES.md#R-RS-005)): two of
  `tracing-subscriber`'s `fmt` layers writing the same text lines, one to stderr (so
  stdout keeps only the lines scripts read) and one to the log files, under one
  `Targets` filter parsed from `--log-level` or `RUST_LOG`. It is installed after the
  token file path is known and before the token is loaded, and nothing is logged before
  it, so usage errors still start with `error:`. `Targets` takes `target=level`
  directives, not `env-filter`'s span and field filters, which need `regex`; that is
  enough to turn one crate up. The spans and fields are each library's
  ([jstream-server › Design](../../crates/jstream-server/README.md#design),
  [jstream-core › Design](../../crates/jstream-core/README.md#design)); the files get
  exactly what stderr gets, so the libraries' redaction
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001): the token is never logged) holds for
  both, and the end-to-end test checks the file for the token too.
- **Log rotation by size, hand-rolled** (`logs.rs`, [ARCH › Persistence](../../docs/ARCHITECTURE.md#persistence):
  rotating logs in the data directory). A new file per run and per 10 MiB, and the
  newest 10 kept, bound the disk used however verbose the filter or long the run; a
  file per run also keeps two daemons from writing one file. `tracing-appender` was
  the alternative: it rotates by time only (a day of `debug` lines is unbounded), and
  would add `time`, `crossbeam-channel` and `symlink` for what is about 100 lines over
  a mutex-guarded `File`. The subscriber writes each event with one `write` call, so a
  file only ever switches between lines. Writes are synchronous, like stderr's; the
  libraries don't log on real-time threads ([R-RS-005](../../docs/RULES.md#R-RS-005)).
  Pruning skips the file being written but may delete another running daemon's (on
  Unix it keeps writing to the unlinked file; on Windows `std` opens files with
  `FILE_SHARE_DELETE`, so the same is expected, untested).
- **The data directory** comes from `jstream-platform`'s `paths` module, the desktop
  app's too: `%APPDATA%\JStream`, or a `data` folder beside the exe when a `portable`
  marker file sits there ([ADR-0066](../../docs/adr/0066-portable-windows-distribution-v2.md),
  [jstream-platform › Purpose](../../crates/jstream-platform/README.md#purpose)).
- **Crash reports** ([`jstream-crash`](../../crates/jstream-crash/README.md#purpose),
  [ADR-0067](../../docs/adr/0067-shared-crash-reports.md),
  [R-SEC-004](../../docs/RULES.md#R-SEC-004)). `main` makes the `Secrets` list and hands
  it to the hook, to `token.rs` and to `serve.rs`. The panic
  hook, installed as soon as the log directory exists, writes the daemon and protocol
  versions, OS and architecture, the UTC time, the process ID, the thread name, the
  panic's location and message (cut at 16 KiB), and a backtrace (`std`'s, always
  captured). It never writes the environment, the command line or settings. Secrets
  registered with it are replaced by `***` anywhere in the report and in its stderr
  line ([R-SEC-001](../../docs/RULES.md#R-SEC-001)): the control token, by `token.rs`,
  and every stream key the live engine stores or reads, since `serve::live_redacting` hands
  `live`, and through it the engine and the publish opener, its key store behind
  `Redacting`, which
  registers each secret as it is stored or loaded, and every YouTube refresh token,
  since `serve.rs` hands YouTube its Credential Manager token store behind
  `Redacting` too. The secrets that pass through neither store are registered by the
  YouTube setup's secret hook (`Secrets::hook(SecretKind::slot)`, #353): every OAuth
  access token and rotated refresh token the account's client gets, and every stream
  key YouTube sends it, such as the one a `youtube` output's `Youtube::ingest` reads for
  its connect. The client's access tokens share one slot, which keeps the newest and
  the one it superseded, so hourly refreshes don't grow the list; a sign-in's access
  token is kept, since the store may refuse it and leave the client on its own (#844).
  Only their length and BLAKE3 digest are kept, and the text is scanned for windows
  with that digest, so the hook holds no plaintext. It replaces the default hook,
  whose stderr line would quote the message unredacted; `main.rs`'s `crash_line` prints
  the hook's redacted line instead (the crate never prints). A panic in a tokio task writes
  a report too, even though the daemon carries on. A panic on a thread in
  `jstream_core::HANDLED_PANIC_THREADS` (`Program::handled`) writes none: an
  effect-pack load that panics naga is the engine's own failed load, logged as such
  (#999). The oldest reports beyond 10 are
  deleted before each new one. On Windows, `main` then installs the native-crash
  minidump in the same folder
  ([ADR-0258](../../docs/adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md)):
  thread stacks and the module list, not the process heap, and the newest three
  dumps are kept. Each dump gets the report file's protected DACL for SYSTEM and
  the user, built once at install, outside the filter
  ([ADR-0261](../../docs/adr/0261-a-native-crash-dump-is-user-only-on-windows.md)).
- **Heap counters for perf runs** (`heap.rs`, feature `heap-stats`, off by default and
  never in a build the app ships). Built with `--features jstream-daemon/heap-stats`, the
  daemon's global allocator is `stats_alloc`'s counting wrapper around the system
  allocator, and while `JSTREAM_HEAP_STATS` names a file, a `jstream-heap-stats` thread
  rewrites it five times a second (through a `.partial` file renamed over it) with one
  JSON object: the allocations, deallocations and reallocations since the start, the
  bytes allocated and freed, and the bytes still allocated (`live_bytes`). A
  reallocation's growth counts as bytes allocated and its shrinking as bytes freed.
  Allocations by C libraries (a Vulkan driver, OpenH264) don't go through it. `cargo
  xtask perf3d` builds the daemon this way and reads the file before and after each
  window ([PERF-SUITE › The 3D benchmark](../../xtask/perf/README.md#models)).
- **Argument parsing is hand-rolled**, for the reasons `jstream-cli` gives
  ([jstream-cli › Design](../jstream-cli/README.md#design)): a handful of options
  (`--token-file`, `--port`, `--output`, `--collection`, `--plugin-dir`, `--ui-dir`,
  `--lan`, `--lan-port`, `--lan-bind`, `--lan-renew`, `--lan-quiet`, `--ptz-camera`, `--ptz-controller`,
  `--ptz-controller-allow`, `--jtunnel-accept`, `--jtunnel-no-state`, `--jtunnel-midi`, `--log-dir`,
  `--log-level`, `--youtube-client`, `--register-vcam`, `--unregister-vcam`) don't pay for a
  parser crate.
- **Dependencies.** `jstream-core` and `jstream-server` with its `tls` feature (what a host links; `tls` for `--lan`),
  `jstream-platform` (`Backends`, the key store trait, the data directory),
  `jstream-browser` (the `BrowserBackend` seam, and its CEF backend with the `cef`
  feature; already in the tree through core), `jstream-platform-windows` on Windows only
  (the backends, the key store, the Media Foundation check, the user-only token
  and log files, and the native-crash minidump), `jstream-platform-macos` on macOS only (the backends built so far,
  the GPU-interop stand-in and the Keychain key store), `jstream-platform-linux` on
  Linux only (the backends, the media-file decoders, the Secret Service key store and
  the process CPU reader; the integration tests use its AAC-LC encoder and OpenH264
  loader too),
  `jstream-protocol` (`OutputId`, `OutputKind`), `jstream-media` (`Codec`, for the AAC
  check), `jstream-youtube` on Windows only (the HTTPS transport) and `serde_json` (the
  OAuth client file), `anyhow` and `tracing` (the startup line), all already in the
  tree through core and the server; `jstream-crash` (the crash reports,
  [ADR-0067](../../docs/adr/0067-shared-crash-reports.md)), a workspace crate only the
  two apps use; tokio (`rt-multi-thread` for the runtime,
  `signal` for Ctrl-C, which adds `signal-hook-registry` on Unix), `tracing-subscriber`
  (features `fmt` and `std` only: no `ansi`, `env-filter` or `tracing-log`, so it adds
  only `sharded-slab` and `thread_local`), and `getrandom`
  (OS randomness; already in the tree through tungstenite's `rand`). `std` has no
  portable source of cryptographic randomness, and the alternatives without a crate
  (`RandomState`'s hash keys, reading `/dev/urandom`) are either not documented as
  cryptographic or Unix only. Dev-dependencies: `jstream-control` (feature `ws`),
  `futures-util` and tokio's `time`, to drive the daemon as a client would;
  `jstream-platform` (feature `fake`), for the live engine and opener tests;
  `jstream-browser` (feature `fake`), for the browser wiring's test;
  `jstream-youtube` (feature `fake`), for the YouTube setup's test; `jstream-render`
  (the compositor on a software adapter), for the
  [real-receiver harness](#receiver-e2e). It is already in the tree through core, and
  doesn't ship in the daemon binary. With the `heap-stats` feature only, `stats_alloc` (MIT, no
  dependencies or build script, unmaintained since 2022 but a few dozen lines over
  `GlobalAlloc`): the counting allocator wrapper.

<a id="open-questions"></a>
### Open questions

1. **Default port.** No port is chosen yet, so the default is a free one and the URL
   line reports it. The docs' examples use 4455, which is also OBS WebSocket's default
   port, so a JStream default should avoid it. A fixed default would let `jstream-cli`
   default its `--url` ([jstream-cli › Design](../jstream-cli/README.md#design), open
   question 5).
2. **Default token file location.** The platform config directory
   ([ARCH › Persistence](../../docs/ARCHITECTURE.md#persistence); `%APPDATA%\JStream`
   or the portable folder per [ADR-0066](../../docs/adr/0066-portable-windows-distribution-v2.md)),
   once the engine's settings code locates it. Until then the path is required, and the
   same variable serves the daemon and the CLI.
3. **Windows ACL on real hardware.** The token, devices and log files are now created
   with a user-only DACL and an existing token or devices file's DACL is checked (#344),
   but that has only run in CI's `windows-latest` job, never on a machine with a token
   in a shared folder, a domain account or a synced folder.
4. **Native crash dumps on Linux and macOS.** Windows writes a local minidump from
   an unhandled-exception filter in `jstream-platform-windows`
   ([ADR-0258](../../docs/adr/0258-a-native-crash-writes-a-local-minidump-on-windows.md)).
   Linux and macOS still write nothing for an access violation or an abort.
5. **Data directory.** The log directory's default is `logs` in the data directory
   (`jstream-platform`'s `paths`, which handles ADR-0066's `portable` marker), and
   `--log-dir` overrides it. The token file (question 2) and the collection
   (question 6) don't default to it yet.
6. **Default collection file.** Without `--collection` the collection is not saved.
   A default (in the data directory, as [ARCH › Persistence](../../docs/ARCHITECTURE.md#persistence)
   places collections) would make every run persist, but needs the same settings code as
   question 2 to find that directory, and a way to start from scratch.
