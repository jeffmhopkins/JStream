<!-- @doc
id = "GETTING-STARTED"
title = "Getting started"
kind = "guide"
status = "active"
review_every = "180d"
-->

# Getting started

How to run a JStream release on Windows, build a first scene, go live, record, and use
the virtual camera, and what to send when something goes wrong. JStream is an **alpha**:
expect rough edges, and keep a second way to stream for anything that matters.

<a id="requirements"></a>
## What you need
<!-- @section
depends_on = ["docs/ARCHITECTURE.md#packaging", "apps/jstream-desktop/README.md#usage", "README.md#platforms"]
-->

- **Windows 11, 64-bit** (build 22000<!--fact:min-windows-build--> or later), with a GPU
  that runs Direct3D 12 ([Platforms](../README.md#platforms)).
- **Media Foundation.** It is part of Windows, except on the N and KN editions, where
  you install the Media Feature Pack from Windows' optional features first. Without it,
  JStream says what is missing and stops.
- **WebView2**, which draws the app's window. Windows 11 comes with it.
- Nothing else: there is no installer, and running JStream needs no administrator rights.

**On macOS:** macOS 14 or later on an Apple Silicon Mac. **On Linux:** a 64-bit (x86_64)
PC with GNOME or KDE Plasma, PipeWire and the desktop's xdg-desktop-portal, and for
streaming either a VA-API GPU encoder (Intel or AMD) or Cisco's OpenH264, which JStream
downloads when you ask
([ADR-0060](adr/0060-linux-platform-support.md#decision)).

<a id="install"></a>
## Download and first run
<!-- @section
depends_on = ["docs/ARCHITECTURE.md#packaging", "apps/jstream-desktop/README.md#usage"]
-->

1. Download `jstream-v<version>-windows-x64.zip` from the
   [releases page](https://github.com/jeffmhopkins/JStream/releases). Each release lists
   the zip's SHA-256 beside it.
2. Unzip it anywhere, such as `Documents\JStream`, and keep the folder together: the
   `ui` and `browser` folders must stay next to `jstream.exe`.
3. Run `jstream.exe`.

**"Windows protected your PC."** Alpha builds are not code-signed, so SmartScreen warns
about an unknown publisher the first time. Choose **More info**, then **Run anyway**. Do
this only for a zip you downloaded from the releases page.

JStream saves your project in `Documents\JStream` (`My project.json` to start with), and
keeps its settings and logs in `%APPDATA%\JStream`. Screenshots go to your Downloads
folder, and a message says where. To keep everything in the JStream folder instead (to
run it from a USB stick), create an empty file named `portable`, with no extension, next
to `jstream.exe`: it all then goes in its `data` folder, including the window's own
layout, so a portable copy beside an installed JStream keeps a layout of its own.

**On macOS** (Apple Silicon, macOS 14 or later): download
`jstream-v<version>-macos-arm64.dmg` from the same page, open it and drag JStream to
Applications. The app is not signed or notarised, so macOS stops it the first time: open
it once, then choose **Open Anyway** in System Settings › Privacy & Security. macOS asks
again for Screen Recording, Camera and Microphone after each update. Settings and scenes
are in `~/Library/Application Support/JStream`. The macOS build has no virtual camera
yet.

**On Linux** (x86_64, GNOME or KDE Plasma): on Ubuntu 24.04 or later, download
`jstream-v<version>-linux-amd64.deb` and run
`sudo apt install ./jstream-v<version>-linux-amd64.deb`, then start JStream from the app
menu. On other distributions, Debian included, download
`jstream-v<version>-linux-x86_64.AppImage`, make it executable (`chmod +x`) and run it.
Settings and scenes are in `~/.local/share/jstream`. Without a VA-API GPU encoder, JStream
offers to download Cisco's OpenH264 for streaming. On Linux a media-file source plays
audio files (WAV, FLAC, Ogg Vorbis, Opus, MP3 and AAC), and H.264 video in MP4, MOV and
Matroska files, VP8 and VP9 video in WebM files and AV1 video in MP4, Matroska and WebM
files through a VA-API GPU decoder, with MP3, FLAC, Vorbis or AAC audio (and Opus in
Matroska and WebM). AAC plays as AAC-LC: HE-AAC that the file declares doesn't play, and
a movie with it plays without sound. The virtual camera needs the v4l2loopback module
([The virtual camera](#vcam)).

Your scenes, sources and outputs are one project file. Changes go into it only when you
press **File › Save project** (Ctrl+S, ⌘S on a Mac); until then the File menu says
**unsaved**, and JStream asks before closing or switching projects. If JStream stops
without saving, it brings the changes back at the next start and asks whether to keep
them. **File › Save project as…** saves them to a new file, **File › Open project…** and **Open recent** switch to another, and
**File › New project…** starts an empty one. JStream opens the last project at start.
Opening one stops any output that is running, and each project keeps its own stream keys.

<a id="scene"></a>
## Your first scene
<!-- @section
depends_on = ["docs/UI-FEATURES.md#header", "docs/UI-FEATURES.md#docking", "docs/UI-FEATURES.md#canvas", "docs/UI-FEATURES.md#menus", "docs/UI-FEATURES.md#dialogs", "docs/UI-FEATURES.md#scenes", "docs/UI-FEATURES.md#objects", "docs/UI-FEATURES.md#inspector", "docs/UI-FEATURES.md#transform", "docs/UI-FEATURES.md#mixer", "docs/UI-FEATURES.md#transitions"]
-->

A new JStream starts empty, but for four sample labels (Intro / outro, Gameplay, Overlay
and Sponsor) to rename, use or delete. What the program shows (and every output sends) is the scene
on **program**, drawn on the canvas in the middle.
On a machine whose graphics are short of time, right-click the canvas and choose
**Disable live preview**: the canvas then shows only its item boxes, and the time the
picture took goes to your outputs. **Enable live preview** brings it back.
The canvas starts at 1920×1080 and 30 fps. **File › Video settings…** opens Settings on **Video**, which changes its
resolution (a preset such as 1280×720 or 3840×2160, a vertical 1080×1920, or any size
you type) and its frame rate, 30 or 60 fps. A new resolution scales every scene with it,
so they look as they did, unless you uncheck **Scale existing scenes to fit**. **Save**
applies it, as one step that undo takes back.
Each output scales from that picture.
**Blending** there sets how semi-transparent items and blend modes mix: Browser-style,
the default, matches a web page or a design tool, and Linear light mixes light as it
adds, which makes soft glows and veils brighter.

1. In **Scenes**, click **+** under the list (or right-click and choose **New scene**),
   then type its name.
2. In **Sources**, click **+** under the list (or right-click and choose **Add source…**).
   Pick a type, or type in the search box to find one: display or window capture, a
   webcam, a Spout input (on Windows, the video another app such as TouchDesigner
   shares over Spout), a phone camera (a phone's or tablet's camera and microphone over your
   network: its properties' **Connect a phone…** shows a QR code to scan, once **Allow
   devices on my network** is on), an audio input (another microphone or interface: a new project already has a
   **Microphone** and a **Desktop audio** source on your system's default devices, which
   you can repoint, mute or delete in the **Mixer** and **Sources**), JTunnel audio (a DAW
   sending over JTunnel), a media file, an image, a 3D model (a glTF
   or GLB file, or a built-in shape such as a cube), a 3D model texture (one of a model
   file's own textures, as a picture; a model's textures are also listed under its row
   in **Sources**, where a click opens one as a scene to filter and layer, which the
   model then shows), a browser page,
   text (it starts bold with a soft shadow), a colour, a backdrop (a painted studio
   backdrop, generated), a fog card (a wisp of fog to place in a 3D scene), a shape
   (a plate, pill or circle, with an optional gradient),
   a timer (a countdown, stopwatch or clock), or an audio visualiser. Name it and press
   **Create**
   (or choose **Existing** and pick a source to reuse it); its properties open, so you can choose the
   display, window or Spout sender from the list of those open now, the device (an audio input's
   microphone or interface, desktop audio's speakers or headphones, or, for a webcam,
   the camera and
   its resolution, frame rate and video format, or Auto, and under **Camera** its
   brightness, exposure, white balance and the other controls the camera offers, each
   a slider with **Auto** where the camera can set it itself) or the file. In the
   desktop app a file field has a **Browse…** button; a browser page keeps the path as
   text. A display,
   window or webcam shows its live picture at the top of the dialog as you pick it,
   before you press **OK**. If a file can't be loaded (it was moved, it is in a format
   the source doesn't read, such as an FBX model where glTF is needed, or it is damaged
   or too large), the source's row in **Sources** shows **Failed**, and the Inspector
   and the source's Properties say which file and why. A web page that doesn't load (a
   wrong address, a site that's down, a page that isn't there) or a video that stops
   playing partway shows **Failed** the same way, and a page's badge clears once it loads.
3. Drag the source on the canvas to move it, and its handles to resize it. To crop it,
   hold Alt on a handle, or press C for crop mode (V leaves it). The **Inspector** holds
   the exact numbers, and the **Arrange** panel aligns and fits what you select.
   A 3D scene (one with a camera) starts in **Select** (Q): a click selects an item and
   nothing moves until you pick a tool. With **Move** (V) a drag slides an item on its depth plane; the
   tool bar's **Depth** (D) pushes it away or brings it closer, and **Turn** (R) turns
   and tilts it. Press K, or the camera button, for camera mode: a left drag orbits
   (or looks around, or moves, as its buttons pick), a right drag moves, the wheel zooms,
   and **◆ Save view** keeps the shot as a new keyframe scene. To reframe a keyframe's
   own shot, drag in camera mode there and press **Save** on the bar that says the
   camera moved. Moving an item in a keyframe moves it
   in that keyframe only, and every glide to and from it then carries it; the notice
   that says so has **Put back**. Beside it, the arrow and
   **−** **+** buttons pan, tilt and zoom the camera live while you hold them (or hold Space or Enter on
   one), as a camera operator would, and **⌂ Home** brings it back; nothing of that is saved.
   To look around as in a game, press F (or **Fly**): W A S D move, Space goes up and
   Shift down, Q and E roll the camera and R levels it again, a click lets the mouse
   turn the camera, the wheel zooms, and Shift+wheel sets the speed, which starts from
   the size of the scene. Enter saves the view. Esc leaves fly mode, then camera mode.
   Moving the camera only looks around: once it moves, a bar under the tool bar offers
   **Save**, which keeps the new camera for the scene, and **Revert**. Leave the scene
   without saving and its saved camera comes back.
4. Sound sources appear in the **Audio mixer**: check that their meters move, and mute or
   lower them there.
5. To show a scene, click its row in **Scenes**: it goes on program, and the red
   "program" badge marks the one that is live. With **Studio mode** on (in the header),
   the canvas becomes the preview, with the live program beside it: a click puts a
   scene on preview, where you can arrange it, and **Transition** or **Cut** between
   the two takes it live (the button on its row does too). The scene that was live
   comes back on preview, unless you untick **Swap**. The Transitions panel sets up
   the presets Transition can use, such as a fade and its length.

Ctrl+C and Ctrl+V (or **Copy** and **Paste** on a source's right-click menu) copy
sources from one scene to another, and **Duplicate scene** on a scene's right-click menu
(or **Copy** then **Paste scene**, or Ctrl+C then Ctrl+V on its row) copies the whole
scene. A
scene's **Properties** (double-click its row) also set the colour it is drawn over,
which shows wherever no item covers it.

Panels can be moved, hidden and brought back from the **View** menu; **Layout** saves
and resets arrangements. **Help** links to these docs, the release notes and the issue
tracker. In the desktop app, **Check for updates** there compares this build with the latest release,
including pre-releases, and links a newer one; nothing is downloaded. **About JStream**
shows the version you run, which an issue report should name. **File › Settings…** can
look once at start and show a notice only when a newer release exists; that check stays
off until you turn it on.

To watch a scene, a source, the program or a multiview on another screen, choose
**Pop out** on a scene's or a source's right-click menu, or a projector under **View**: each opens in a window of its
own, or full screen. Drag a window to the monitor you want and double-click it to fill
that screen; Esc closes it. A multiview tiles the scenes with **Show in multiview** checked, in their
Properties or on their right-click menu.

<a id="live"></a>
## Going live
<!-- @section
depends_on = ["apps/jstream-desktop/README.md#usage", "docs/UI-FEATURES.md#header", "docs/UI-FEATURES.md#outputs"]
-->

JStream streams to any service that takes RTMP or RTMPS (YouTube, Twitch and most
others) with the server address and stream key the service gives you.

1. In **Outputs**, press **+ Add output**, keep **Stream** picked, paste the
   **server URL** without the key (for example YouTube's `rtmps://` address), paste the
   **Stream key**, and press **Add**. The key is kept in Windows Credential Manager,
   never in JStream's files, and shows only as **Saved**. Treat it like a password: never
   paste it into a chat or an issue.
2. Each output is one row in **Outputs**, with its state and a Start button. To change
   it later, double-click the row (or choose **Settings…** in its **⋯** menu); nothing
   changes until you press **Save**.
3. Press **Go Live** at the top right. It starts every stream output whose key is set;
   **End stream** stops them. Each row shows its state, and the stream reconnects by
   itself if the connection drops. A row that fails says why under its name.

An output sends H.264 at the engine's default rate unless you pick otherwise. To change
the codec or bit rate, or to send a vertical picture (1080 × 1920 for Shorts or TikTok),
make an encoder or a video mix in **Encoders & mixes…**, under the output rows, and pick
it in the output's settings, under **Encoder** or **Video**. From there, **Edit…** beside
either and **New…** beside the encoder open the same dialog on the one you need. A running output
takes the new choice when it next starts. **Start all**, above the rows, starts every
output that can start, recordings and the virtual camera too; **Stop all** beside it
stops everything that runs.

On Linux, a machine with no hardware H.264 encoder (or an encoder set to **Software
only**) encodes with Cisco's OpenH264, which JStream doesn't ship: **Encoders & mixes…** offers
to download it from Cisco, with Cisco's licence, and nothing downloads until you press
its button. **Delete** beside it removes it again.

Signing in to YouTube (choosing a broadcast, chat, viewer counts) is not in this alpha:
create the broadcast in YouTube Studio and stream to it with its key.

To show the program on a TV, add an output and pick **Cast**: the dialog lists the
Google Cast devices (a Chromecast, or a TV with Google Cast built in) on the same network
as the engine's machine. Pick one and press **Add**, then **Start** on its row; the TV
shows the program a few seconds behind, which suits a second screen in the room rather
than a monitor to run the show from. The picture and sound cross your local network
unencrypted, as the dialog warns, so cast only on a network you trust. **Stop** returns
the TV to its idle screen. The first cast can raise the firewall's prompt, since the TV
fetches the picture from JStream: allow it on private networks. If the device isn't listed, check that it is on and on the
same network, then press **Scan again**.

<a id="record"></a>
## Recording
<!-- @section
depends_on = ["apps/jstream-desktop/README.md#usage", "docs/UI-FEATURES.md#header", "docs/UI-FEATURES.md#outputs"]
-->

Press **Record** at the top. A new project already has a recording output,
`recording`, which records into the `JStream` folder in your Videos folder (`Movies` on
a Mac). **Stop recording** finishes the file. Each time you press Record you get a new
file named for when it started, such as `JStream_2026-11-28_10-17-30.mp4`, so a take
never overwrites an earlier one. A recording runs on its own, whether or not you are
live, and uses the encoder settings you last recorded with.

To record somewhere else, open the output's settings in **Outputs** (double-click its
row) and give it another **Folder**. In the desktop app, **Browse…** beside that field
opens a folder dialog; a browser page keeps the folder as text. Leave it empty for the
`JStream` folder in Videos (Movies on macOS); the help under the field shows that folder's
full path. While a recording runs, its row in **Outputs** shows the file it is writing. **+ Add output** › **Record** adds another recording output
the same way.

<a id="show"></a>
## Run a show (optional)
<!-- @section
depends_on = ["docs/UI-FEATURES.md#show", "docs/UI-FEATURES.md#keyboard", "docs/adr/0210-shows-a-run-order-with-bookmarks.md"]
-->

A show is a running order you build once and step through live. Pick the **Show** layout
from the **Layout** menu, then press **+ New show** in the **Show** panel. In its Edit
view, drag scenes from **Scenes** onto the V1 track, end to end, and drop video, image or
audio files onto the tracks to make scenes of them. Overlay tracks put a scene over
program, the audio tracks bring a source up for a clip's span (a webcam's microphone for
the whole show, say), and the Bookmark tool (B) marks the points where the show waits for
you.

At show time switch to **Run**, press **▶ Play show**, and press **Continue** at each
bookmark. The run of show lists the bookmarks, and a click on one goes there at once.
To run it from keys or a pad controller, open **File › Settings… › Keys & MIDI**, add a
key or MIDI trigger, and give it **Continue the show**, or **Go to bookmark 1 to 8** with
a number for each of a row of pads. To follow Bitwig over JTunnel instead, add a **Data
trigger** such as "a scene launched on any track" and give it a bookmark. An agent can build and run a show too; ask it to
rehearse first, since playing a show switches program.

<a id="vcam"></a>
## The virtual camera (optional)
<!-- @section
depends_on = ["docs/adr/0066-portable-windows-distribution-v2.md", "apps/jstream-desktop/README.md#usage", "docs/adr/0156-linux-virtual-camera-through-v4l2loopback.md"]
-->

The virtual camera lets video-call apps (Teams, Zoom, Meet in a browser) use the program
as a webcam named **JStream Virtual Camera**. It needs a one-time setup that asks for
administrator rights; everything else in JStream works without it.

1. Close JStream. In the JStream folder, open a terminal and run
   `.\jstream-daemon.exe --register-vcam`, and accept the administrator prompt. It copies
   the camera into `%ProgramFiles%\JStream\vcam` and registers it there.
2. Start JStream, add a **Virtual camera** output in **Outputs** (**+ Add output**), and start it.
3. Pick "JStream Virtual Camera" in the other app.

After you update JStream, the virtual camera output's settings may say "registered, but not for this
version": run the same command again to update the registered copy.

**On Linux** the camera is a v4l2loopback device, which you install and load once
(JStream never asks for root itself):

1. Install the module: `sudo apt install v4l2loopback-dkms` on Ubuntu and Debian,
   `sudo dnf install v4l2loopback` from RPM Fusion on Fedora, or
   `sudo pacman -S v4l2loopback-dkms` on Arch.
2. Create the camera:
   `sudo modprobe v4l2loopback devices=1 card_label="JStream Camera" exclusive_caps=1`.
   To have it at every boot, put `v4l2loopback` in
   `/etc/modules-load.d/v4l2loopback.conf` and
   `options v4l2loopback devices=1 card_label="JStream Camera" exclusive_caps=1` in
   `/etc/modprobe.d/v4l2loopback.conf`.
3. Add a **Virtual camera** output in **Outputs** and start it, then pick
   "JStream Camera" in the other app. Without a device, the start is refused with these
   steps.

<a id="agents"></a>
## Connect an agent (optional)
<!-- @section
depends_on = ["apps/jstream-desktop/README.md#usage", "apps/jstream-cli/README.md#usage"]
-->

An AI agent such as Claude can build and run your scenes through MCP: it gets the same
control you have in the window, except YouTube sign-in and installing plugins, and it
can look at the program with snapshots. Agents can't connect until you turn this on.

1. **Start JStream with `--mcp`.** Right-click `jstream.exe`, choose **Show more
   options** › **Create shortcut**, open the shortcut's **Properties**, and add ` --mcp`
   at the end of **Target**. Start JStream from that shortcut. It then listens for
   agents on `127.0.0.1:4455`, on this computer only, and keeps the password agents use
   in a file named `token` in `%APPDATA%\JStream` (or `data` in portable mode), readable
   only by you. If another program uses port 4455, the window says so: add
   `--port 4460`, or any free port, after `--mcp`, and use that port below.
2. **Tell your agent how to start JStream's MCP proxy**, `jstream-cli.exe` from the same
   folder. For Claude Desktop, open **Settings** › **Developer** › **Edit Config** and add
   this to `claude_desktop_config.json`, with your own folder:

   ```json
   {
     "mcpServers": {
       "jstream": {
         "command": "C:\\Users\\you\\Documents\\JStream\\jstream-cli.exe",
         "args": ["--url", "ws://127.0.0.1:4455", "mcp"],
         "env": { "JSTREAM_TOKEN_FILE": "C:\\Users\\you\\AppData\\Roaming\\JStream\\token" }
       }
     }
   }
   ```

   For Claude Code, in Command Prompt (in PowerShell, write `$env:APPDATA` for
   `%APPDATA%`):

   ```bat
   claude mcp add jstream -e JSTREAM_TOKEN_FILE=%APPDATA%\JStream\token -- "C:\Users\you\Documents\JStream\jstream-cli.exe" --url ws://127.0.0.1:4455 mcp
   ```

   Other MCP clients that speak streamable HTTP can use `http://127.0.0.1:4455/mcp`
   with the token file's contents as a bearer token.
3. **Restart the agent's app** with JStream running. The first time it connects,
   JStream's window asks **Agent wants to connect**: choose **Always allow** (or **Allow
   once** to be asked again next time). If nobody answers within two minutes, the agent
   is turned away. **File › Settings…** lists the agents you always allow on its
   **Devices** page, and its **General** page can turn asking off. The agent then lists
   JStream's tools, such as `scene`, `source` and `batch`. Ask it to build a scene, then watch the window: what it
   changes shows there, and **Agent activity** lists each change. Your agent may ask
   before going live, changing a stream key or other steps undo can't take back. It can
   undo its own edits, and asking it to is the way back: your **Undo** steps through
   your edits only.

Treat the `token` file like a password: anyone with it controls JStream. Asking before
an agent connects lets you notice and turn away one you didn't expect, but a program
that can read the file can still get in. To change it,
close JStream, delete the file and start JStream again, then restart the agent's app.

<a id="trouble"></a>
## When something goes wrong
<!-- @section
depends_on = ["apps/jstream-desktop/README.md#usage", "docs/RULES.md#R-SEC-004"]
-->

- **Logs.** `%APPDATA%\JStream\logs` (or `data\logs` in portable mode) holds
  `jstream-desktop.log`, the log of JStream's current or last run, and `cef.log`, the
  browser sources' log. The four runs before it are kept as `jstream-desktop.1.log`
  (the newest) to `jstream-desktop.4.log`, so starting JStream again doesn't lose the
  log of a run that went wrong.
- **Crash reports.** If JStream crashes, it writes `crash-<time>-….txt` in the same
  folder. Stream keys and tokens are removed from it, and nothing is ever uploaded: you
  choose whether to send it.
- **A browser source stays empty.** Check that the `browser` folder is next to
  `jstream.exe`, that the page's address is complete (with `https://`), and look in
  `cef.log` for errors.
- **No video from a webcam or capture.** Another app may hold the device, or Windows'
  camera privacy settings may block desktop apps.
- **Reporting a bug.** Open an
  [issue](https://github.com/jeffmhopkins/JStream/issues/new) with the release version
  (in the zip's name), your Windows version and GPU, what you did, what you expected, and
  the logs. Check them for anything private first. Security problems go to a
  [private report](https://github.com/jeffmhopkins/JStream/security/advisories/new)
  instead ([SECURITY.md](../SECURITY.md)).
