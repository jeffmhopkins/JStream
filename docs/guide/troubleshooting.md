# Troubleshooting

<a id="logs"></a>
## Logs and crash reports

Everything is in the `logs` folder of JStream's data folder:

| Platform | Folder |
|---|---|
| Windows | `%APPDATA%\JStream\logs` (or `data\logs` in portable mode) |
| macOS | `~/Library/Application Support/JStream/logs` |
| Linux | `~/.local/share/jstream/logs` |

- `jstream-desktop.log` is the app's current or last run. The four runs before it are
  kept as `jstream-desktop.1.log` (the newest) to `jstream-desktop.4.log`, so starting
  again doesn't lose the log of a run that went wrong. The headless daemon writes
  `jstream-daemon-<time>-….log` instead.
- `cef.log` is the browser sources' log.
- `crash-<time>-….txt` is written when JStream crashes, and on Windows a native crash also
  writes `crash-….dmp`.

Stream keys and tokens are removed from logs and crash reports, but read them for anything
else private before you attach them. Nothing is ever uploaded: you choose what to send.

<a id="problems"></a>
## Common problems

- **JStream stops at start saying Media Foundation is missing** (Windows N and KN
  editions): install the Media Feature Pack from Windows' optional features.
- **macOS won't open it**: allow it in System Settings › Privacy & Security
  ([Install on macOS](install-macos.md)). After each update, macOS asks for each
  permission again.
- **A source shows Failed**: the Inspector and the source's properties say which file and
  why. It may have moved, be damaged, or be in a format the source doesn't read (a 3D
  model must be glTF or GLB, for example).
- **A browser source stays empty**: check the address is complete, with `https://`, and
  look in `cef.log`. On Windows, check the `browser` folder is still next to
  `jstream.exe`. The Linux AppImage needs unprivileged user namespaces for browser
  sources; on Ubuntu, use the `.deb`.
- **No picture from a webcam or capture**: another app may hold the device, or the
  system's camera or screen-recording privacy settings may block JStream. On macOS,
  screen recording works only after JStream restarts.
- **An output fails**: its row in **Outputs** says why. Check the server URL has no key
  in it and the key is saved. On Linux, a machine with no VA-API encoder needs OpenH264
  first ([Install on Linux](install-linux.md#encoders)).
- **Agents can't connect, or the window says the port is in use**: start JStream with
  `--mcp --port <another port>` ([Connect an agent](agents.md)).
- **The canvas stutters**: right-click it and choose **Disable live preview**, so the
  graphics time goes to your outputs.

<a id="report"></a>
## Reporting a problem

Use **Help › Report an issue** or the
[issue forms](https://github.com/jeffmhopkins/JStream/issues/new/choose), and include the
version from **Help › About JStream**, your system and GPU, what you did and what you
expected, and the logs. [Testing JStream](../TESTING.md) has more. Security problems go to
a [private report](https://github.com/jeffmhopkins/JStream/security/advisories/new)
instead.
