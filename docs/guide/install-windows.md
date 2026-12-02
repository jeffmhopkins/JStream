# Install on Windows

<a id="requirements"></a>
## What you need

- **Windows 11, 64-bit**, build 22000<!--fact:min-windows-build--> or later, with a GPU that
  runs Direct3D 12.
- **Media Foundation**, which is part of Windows except on the N and KN editions: there,
  install the Media Feature Pack from Windows' optional features first. Without it
  JStream says what is missing and stops.
- **WebView2**, which draws the window. Windows 11 comes with it.

There is no installer, and JStream needs no administrator rights.

<a id="install"></a>
## Install and first run

1. Download `jstream-v<version>-windows-x64.zip` from the
   [releases page](https://github.com/jeffmhopkins/JStream/releases). Each release lists
   the zip's SHA-256 beside it.
2. Unzip it anywhere, such as `Documents\JStream`. Keep the folder together: the `ui` and
   `browser` folders must stay next to `jstream.exe`.
3. Run `jstream.exe`.

**"Windows protected your PC."** The builds are not code-signed, so SmartScreen warns
about an unknown publisher the first time. Choose **More info**, then **Run anyway**. Do
this only for a zip from the releases page.

The zip also holds `jstream-daemon.exe`, the engine without a window
([Headless](headless.md)), and `jstream-cli.exe`, its command line, which agents use too
([Connect an agent](agents.md)).

<a id="files"></a>
## Where things are

| What | Where |
|---|---|
| Your project | `Documents\JStream\My project.json` |
| Settings, the agent token, effect packs | `%APPDATA%\JStream` |
| Logs and crash reports | `%APPDATA%\JStream\logs` |
| Recordings | `Videos\JStream` |
| Screenshots | Downloads |
| Stream keys | Windows Credential Manager |

**Portable mode.** To keep everything in the JStream folder (to run it from a USB stick),
create an empty file named `portable`, with no extension, next to `jstream.exe`. Settings,
logs, the project and the window's layout then go in a `data` folder beside it, so a
portable copy doesn't share anything with an installed one.

<a id="vcam"></a>
## The virtual camera

The virtual camera shows the program to video-call apps (Teams, Zoom, Meet in a browser)
as a webcam named **JStream Virtual Camera**. It needs a one-time setup with
administrator rights; nothing else in JStream does.

1. Close JStream. In the JStream folder, open a terminal and run
   `.\jstream-daemon.exe --register-vcam`, and accept the administrator prompt. It copies
   the camera into `%ProgramFiles%\JStream\vcam`, a folder only administrators can change,
   and registers that copy.
2. Start JStream, add a **Virtual camera** output in **Outputs** and start it.
3. Pick "JStream Virtual Camera" in the other app.

After an update, the output's settings may say "registered, but not for this version":
run the same command again. `.\jstream-daemon.exe --unregister-vcam` removes the camera.

<a id="update"></a>
## Update and remove

**Help › Check for updates** compares your build with the latest release and links a
newer one; nothing downloads by itself. **File › Settings…** can check once at each start.
To update, unzip the new release over the old folder, or into a new one: your project and
settings are elsewhere and carry over.

To remove JStream, unregister the virtual camera if you set it up, then delete the folder.
Delete `%APPDATA%\JStream` and `Documents\JStream` too to remove your settings and
projects. Stream keys stay in Credential Manager under `JStream/` until you delete them
there.
