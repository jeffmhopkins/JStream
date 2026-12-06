# Getting started

From install to a first scene, going live and recording. JStream is a **beta**: expect
rough edges, keep a second way to stream for anything that matters, and know that a new
beta may not open a project saved by an older one.

<a id="install"></a>
## Install

Download the build for your platform from the
[releases page](https://github.com/jeffmhopkins/JStream/releases). None of them is
code-signed yet, so each platform warns the first time; the install page says what to do.

| Platform | Download | Steps |
|---|---|---|
| Windows 11, 64-bit | `jstream-v<version>-windows-x64.zip` | [Install on Windows](guide/install-windows.md) |
| macOS 14 or later, Apple Silicon | `jstream-v<version>-macos-arm64.dmg` | [Install on macOS](guide/install-macos.md) |
| 64-bit Linux, GNOME or KDE Plasma | `.deb` (Ubuntu 24.04 or later) or `.AppImage` | [Install on Linux](guide/install-linux.md) |

To build it yourself instead, see [Build from source](guide/build-from-source.md). To run
JStream without a window, on a server or from scripts, see [Headless](guide/headless.md).

<a id="project"></a>
## Your project

Your scenes, sources and outputs are one project file, `My project.json` in
`Documents/JStream` to start with. Changes go into it only when you press
**File › Save project** (Ctrl+S, ⌘S on a Mac). Until then the File menu says **unsaved**,
and JStream asks before closing or switching projects. If JStream stops without saving,
it offers the changes back at the next start. **Save project as…**, **Open project…**,
**Open recent** and **New project…** are in the same menu. Opening a project stops any
output that is running, and each project keeps its own stream keys.

<a id="scene"></a>
## Your first scene

The scene on **program**, drawn on the canvas in the middle, is what every output sends.
The canvas starts at 1920×1080 and 30 fps; **File › Video settings…** changes the size
(including vertical 1080×1920) and the frame rate, and scales your scenes to match.

1. In **Scenes**, click **+** under the list (or right-click › **New scene**) and name it.
2. In **Sources**, click **+** (or right-click › **Add source…**), pick a type or search
   for one, name it and press **Create**. Its properties open, where you pick the
   display, window, camera, device or file. A capture shows its live picture as you pick.
   A new project already has a **Microphone** and a **Desktop audio** source.
3. Drag the source on the canvas to move it, and its handles to resize it. Hold Alt on a
   handle, or press C, to crop (V leaves crop mode). The **Inspector** has the exact
   numbers, and **Arrange** aligns and fits the selection.
4. Check the meters move in the **Audio mixer**, and mute or lower sources there.
5. Click a scene's row to put it on program. With **Studio mode** on (in the header), a
   click puts it on preview instead, and **Transition** or **Cut** takes it live. The
   **Transitions** panel sets up the fades and wipes Transition can use.

Source types include display, window and webcam capture, audio inputs, media files,
images, browser pages, text, colours, shapes, timers, audio visualisers, 3D models, phone
cameras over your network, Spout (Windows) and JTunnel (audio from a DAW). A source whose
file or page fails to load shows **Failed** in **Sources**, and the Inspector says why.

Copy and paste sources between scenes with Ctrl+C and Ctrl+V. **Duplicate scene** is on a
scene's right-click menu. Panels move, hide and come back from the **View** menu, and
**Layout** saves and resets arrangements. If the machine is short of graphics time,
right-click the canvas and choose **Disable live preview**.

<a id="3d"></a>
### 3D scenes

A scene with a camera is a 3D scene. It opens in **Select** (Q). **Move** (V) slides an
item on its depth plane, **Depth** (D) pushes it away or brings it closer, and **Turn** (R)
turns it. Press K for camera mode: a left drag orbits, a right drag moves, the wheel zooms,
and **◆ Save view** keeps the shot as a new keyframe scene; switching between keyframe
scenes glides the camera. Press F to fly: W A S D move, Space and Shift go up and down, a
click lets the mouse steer, Enter saves the view and Esc leaves. Moving the camera only
looks around until you press **Save** on the bar that appears; **Revert** puts it back.

**Pilot** on the canvas toolbar walks the scene in the first person, on every output that
shows it: click the canvas, then W A S D walk, Shift runs, Space jumps and the mouse looks.
The walker stands on the ground and on models, climbs low steps and can't walk through a
model's surface, so it can walk across terrain or inside a room or a hangar. F switches to flying,
which passes through everything: Space rises and C sinks. Esc
frees the mouse, and Esc again (or **Pilot**) stops piloting, which glides the camera back to the
scene's own. Switching to a keyframe with its own camera while piloting flies the camera
there over the transition, and you walk on from that shot; a keyframe that only moves items
leaves you where you are. A hotkey, a trigger or a Stream Deck **Pilot** key can turn it on
and off with `pilot.set_enabled`.

A binding with a `pilot` trigger makes an item interactive. With `on: use`, looking at the
item from within two and a half metres and pressing E runs the binding's actions, so a
lever or a button in the scene can switch a scene or start a cue. With `on: enter` or
`on: exit`, walking into or out of the item's box runs them; a flat item standing across a
path fires both as you walk through it, like a doorway.

Pilot mode can also drive a vehicle: `pilot.set_enabled` with a `vehicle` naming an item
placed by a geometry (usually a model, or a 3D group holding one) moves that item instead of
the camera, in free flight or on the ground. Anchor the scene's camera to the vehicle's group
to ride in it or chase it. Driving from the canvas in free flight, W A S D thrust and strafe,
Space and C go up and down, the mouse turns and pitches it, Q and E roll it and Shift boosts.
On the ground, W and S drive, and A and D or the mouse steer. Nothing is stored: turning
pilot mode off glides the vehicle back to where it was placed.

<a id="live"></a>
## Going live

JStream streams to any service that takes RTMP or RTMPS (YouTube, Twitch and most others)
with the server address and stream key the service gives you.

1. In **Outputs**, press **+ Add output**, keep **Stream**, paste the **server URL**
   without the key, paste the **Stream key** and press **Add**. The key goes to your
   system's secure store (Credential Manager, the macOS keychain or the Linux Secret
   Service), never into the project file, and shows only as **Saved**. Treat it like a
   password.
2. Press **Go Live** at the top right. It starts every stream output whose key is set,
   and **End stream** stops them. Each output's row shows its state and why it failed, if
   it did. A dropped connection reconnects by itself.

For YouTube, use the RTMPS server URL and stream key from YouTube Studio, and turn on
auto-start and auto-stop for the stream there.

Each output sends H.264 at a default rate. To change the codec or bit rate, or to send a
different picture (a vertical one for Shorts, say), make an encoder or a video mix in
**Encoders & mixes…** under the output rows, then pick it in the output's settings
(double-click its row). **Start all** and **Stop all** above the rows start and stop every
output, recordings and the virtual camera included.

<a id="record"></a>
## Recording

Press **Record** at the top. A new project already has a recording output that records
into `JStream` in your Videos folder (Movies on a Mac), one file per take named for when
it started. **Stop recording** finishes the file. A recording runs whether or not you are
live. To record elsewhere, give the output another **Folder** in its settings, or add
another with **+ Add output** › **Record**.

<a id="screens"></a>
## Other screens

- **Projectors.** **Pop out** on a scene's or a source's right-click menu, or a projector
  under **View**, opens it in its own window. Double-click to fill a screen; Esc closes.
  In the desktop app on Windows or macOS with more than one monitor, the full-screen
  entries name each monitor, so you pick the one it fills. On Linux the desktop decides
  which monitor a window opens on, so there is no choice.
  A multiview tiles the scenes with **Show in multiview** checked.
- **Cast to a TV.** **+ Add output** › **Cast** lists the Google Cast devices on your
  network. The picture arrives a few seconds late and crosses the network unencrypted,
  so use it for a screen in the room, on a network you trust.
- **The virtual camera** lets video-call apps use the program as a webcam. Add a
  **Virtual camera** output and start it. It needs a one-time setup on
  [Windows](guide/install-windows.md#vcam) and [Linux](guide/install-linux.md#vcam), and
  isn't on macOS yet.

<a id="show"></a>
## Run a show

A show is a running order you build once and step through live. Pick the **Show** layout
from **Layout**, then **+ New show** in the **Show** panel. In **Edit**, drag scenes onto
the V1 track end to end, drop media files onto the tracks, and mark the points where the
show waits for you with the Bookmark tool (B). At show time switch to **Run**, press
**▶ Play show**, and press **Continue** at each bookmark.

To run a show, or anything else, from keys, a MIDI controller, a DAW's live data or the
sound crossing a level, add a trigger in **File › Settings… › Keys & MIDI**, or use a
Stream Deck. The Stream Deck plugin is on the releases page; its
[README](../integrations/streamdeck/README.md) says how to pair it.

<a id="agents"></a>
## Connect an agent

An AI agent such as Claude can build and run your scenes over MCP, with the same control
you have in the window, and can look at the program with snapshots. It is off until you
start JStream with `--mcp`, and JStream asks you before each new agent connects.
[Connect an agent](guide/agents.md) has the steps.

<a id="trouble"></a>
## When something goes wrong

[Troubleshooting](guide/troubleshooting.md) has where the logs and crash reports are and
fixes for common problems. Nothing is ever uploaded: you choose what to send. To report a
bug, use **Help › Report an issue** or the
[issue forms](https://github.com/jeffmhopkins/JStream/issues/new/choose), as
[Testing JStream](TESTING.md) describes. Security problems go to a
[private report](https://github.com/jeffmhopkins/JStream/security/advisories/new) instead.
