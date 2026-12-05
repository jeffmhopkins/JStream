# Install on Linux

<a id="requirements"></a>
## What you need

- A 64-bit (x86_64) PC with GNOME or KDE Plasma in a Wayland session, PipeWire, and the
  desktop's xdg-desktop-portal. Current Ubuntu LTS releases and maintained Fedora releases
  are tested; other desktops and distributions often work.
- A Vulkan driver (Mesa's, on Intel and AMD).
- For streaming and recording, an H.264 encoder: a VA-API GPU encoder (Intel or AMD), or
  Cisco's OpenH264, which JStream downloads when you ask ([below](#encoders)).

<a id="install"></a>
## Install and first run

Download one from the [releases page](https://github.com/jeffmhopkins/JStream/releases):

- **Ubuntu 24.04 or later:** `jstream-v<version>-linux-amd64.deb`, then
  `sudo apt install ./jstream-v<version>-linux-amd64.deb`, and start JStream from the app
  menu or with `jstream`.
- **Anything else**, Debian and Fedora included: `jstream-v<version>-linux-x86_64.AppImage`.
  Make it executable (`chmod +x`) and run it.

The `.deb` also installs `jstream-daemon` ([Headless](headless.md)) and `jstream-cli`,
which agents use ([Connect an agent](agents.md)). Browser sources in the AppImage need
unprivileged user namespaces, which Ubuntu 24.04 and later restrict, so use the `.deb`
there.

The first time you add a screen or window capture, your desktop shows its own picker.
JStream remembers the choice.

<a id="encoders"></a>
## Encoding and decoding

Streaming and recording use your GPU's H.264 encoder through VA-API on Intel and AMD. If
it's missing, install the VA-API driver for your GPU (on Fedora, the full Mesa from RPM
Fusion). Without one, as on NVIDIA or in a virtual machine, **Encoders & mixes…** offers
to download Cisco's OpenH264, with Cisco's licence; nothing downloads until you press its
button, and **Delete** removes it again.

A media-file source plays WAV, FLAC, Ogg Vorbis, Opus, MP3 and AAC audio. Video plays
through a VA-API GPU decoder: H.264 in MP4, MOV and Matroska, VP8 and VP9 in WebM, and AV1
in MP4, Matroska and WebM. AAC plays as AAC-LC, so a file with HE-AAC plays without sound.

<a id="files"></a>
## Where things are

| What | Where |
|---|---|
| Your project | `~/Documents/JStream/My project.json` |
| Settings, the agent token, effect packs | `~/.local/share/jstream` (or `$XDG_DATA_HOME/jstream`) |
| Logs and crash reports | `~/.local/share/jstream/logs` |
| Recordings | `~/Videos/JStream` |
| Stream keys | The Secret Service (GNOME Keyring, KWallet), else the user-only file `~/.config/jstream/secrets` |

While a stream key sits in that file, unencrypted, the output shows a warning naming it.
Start a keyring and JStream moves the key into it.

To never have stream keys written to that file, put `{"keyring_only": true}` in
`secrets.json` in the settings folder (`--keyring-only` for the daemon): setting a key
then fails until a keyring runs.

<a id="vcam"></a>
## The virtual camera

On Linux the virtual camera is a v4l2loopback device, which you install and load once.
JStream never asks for root itself.

1. Install the module: `sudo apt install v4l2loopback-dkms` on Ubuntu and Debian,
   `sudo dnf install v4l2loopback` from RPM Fusion on Fedora, or
   `sudo pacman -S v4l2loopback-dkms` on Arch.
2. Create the camera:
   `sudo modprobe v4l2loopback devices=1 card_label="JStream Camera" exclusive_caps=1`.
   To have it at every boot, put `v4l2loopback` in
   `/etc/modules-load.d/v4l2loopback.conf`, and
   `options v4l2loopback devices=1 card_label="JStream Camera" exclusive_caps=1` in
   `/etc/modprobe.d/v4l2loopback.conf`.
3. Add a **Virtual camera** output in **Outputs** and start it, then pick "JStream Camera"
   in the other app. Without a device, the start is refused with these steps.

<a id="update"></a>
## Update and remove

**Help › Check for updates** links a newer release; nothing downloads by itself. To
update, install the new `.deb` the same way, or replace the AppImage. To remove the
package, `sudo apt remove jstream`. Delete `~/.local/share/jstream` and
`~/Documents/JStream` too to remove your settings and projects.
