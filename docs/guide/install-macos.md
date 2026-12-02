# Install on macOS

<a id="requirements"></a>
## What you need

macOS 14 (Sonoma) or later on an Apple Silicon Mac. Intel Macs aren't built for.

<a id="install"></a>
## Install and first run

1. Download `jstream-v<version>-macos-arm64.dmg` from the
   [releases page](https://github.com/jeffmhopkins/JStream/releases). Each release lists
   its SHA-256 beside it.
2. Open it and drag **JStream** to **Applications**.
3. Open JStream. The app is not signed or notarised yet, so macOS stops it the first time:
   open **System Settings › Privacy & Security**, choose **Open Anyway** beside JStream's
   name, and confirm.

<a id="permissions"></a>
## Permissions

macOS asks the first time you add a screen or window capture, a camera, a microphone or
desktop audio. Screen recording takes effect once you quit and reopen JStream. Because
the app isn't signed with a fixed identity, macOS asks again after each update, and saving
a stream key may ask for your login keychain password again.

A mouse-wheel chord bound to an action asks for **Accessibility** the first time. Until
you allow it in **System Settings › Privacy & Security › Accessibility**, wheel chords work
only while JStream has the focus. Keyboard hotkeys need no permission.

<a id="files"></a>
## Where things are

| What | Where |
|---|---|
| Your project | `~/Documents/JStream/My project.json` |
| Settings, the agent token, effect packs | `~/Library/Application Support/JStream` |
| Logs and crash reports | `~/Library/Application Support/JStream/logs` |
| Recordings | `~/Movies/JStream` |
| Screenshots | Downloads |
| Stream keys | Your login keychain |

<a id="missing"></a>
## Not on macOS yet

The virtual camera. The disk image holds only the app, so to drive JStream from an agent
you use its HTTP endpoint rather than `jstream-cli` ([Connect an agent](agents.md)).

<a id="update"></a>
## Update and remove

**Help › Check for updates** links a newer release; nothing downloads by itself. To
update, drag the new JStream over the old one in Applications, then allow it again in
Privacy & Security. To remove it, drag it to the Bin, and delete
`~/Library/Application Support/JStream` and `~/Documents/JStream` to remove your settings
and projects.
