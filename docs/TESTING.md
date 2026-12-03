# Testing JStream

Thank you for testing. This page says what to download, what to try, and how to tell us
what happened. Everything goes through GitHub issues, so you need a GitHub account.

<a id="beta"></a>
## What a beta means

- A beta can break things that worked before: a new one may not open a project saved by
  an older one, and agents or scripts written for an older one may need changes. Keep a
  copy of a project you care about, and keep a second way to stream for anything that
  matters.
- Security fixes go into the latest beta only. Update when a new one comes out.
- Before a beta is released, we may post **candidate** builds of it as pre-releases named
  `candidate-beta.N-M`. The app's update check never offers a candidate; download one on
  purpose when you are asked to test it. **Help › About JStream** shows the build's
  version and commit.

<a id="download"></a>
## Download and install

Get the build from the [releases page](https://github.com/jeffmhopkins/JStream/releases):

| Platform | File | Install |
|---|---|---|
| Windows 11, 64-bit | `…-windows-x64.zip` | [Install on Windows](guide/install-windows.md) |
| macOS 14 or later, Apple Silicon | `…-macos-arm64.dmg` | [Install on macOS](guide/install-macos.md) |
| Linux, Ubuntu 24.04 or later | `…-linux-amd64.deb` | [Install on Linux](guide/install-linux.md) |
| Linux, other distributions | `…-linux-x86_64.AppImage` | [Install on Linux](guide/install-linux.md) |

None of the builds is code-signed yet. That means Windows SmartScreen warns about an
unknown publisher (choose **More info › Run anyway**), and macOS blocks the app until you
choose **Open Anyway** in Privacy & Security and asks for each permission again after
every update. Only do this for a file from the releases
page. Each release lists every file's SHA-256 if you want to check a download.

<a id="try"></a>
## What to try

[Getting started](GETTING-STARTED.md) walks through the basics. A full pass covers:

1. Install and first run, and opening, saving and reopening a project.
2. Screen and window capture.
3. A webcam, a microphone and desktop audio, with their meters moving.
4. Going live to a streaming service, for a few minutes, then ending the stream.
5. Recording, and playing the file back.
6. A browser source and a media file (a video with sound).
7. The virtual camera, in a video-call app (Windows and Linux).
8. Quitting JStream while it is live or recording, and checking it stopped cleanly.

Anything beyond that, such as 3D scenes, shows, agents, phones, controllers and capture
cards, is welcome too, especially on hardware we don't have.

<a id="logs"></a>
## Logs and crash reports

JStream keeps its logs and any crash reports in the `logs` folder of its data folder:
`%APPDATA%\JStream\logs` on Windows, `~/Library/Application Support/JStream/logs` on macOS,
`~/.local/share/jstream/logs` on Linux. [Troubleshooting](guide/troubleshooting.md#logs)
says what each file is. Nothing is uploaded automatically: you choose what to attach.
Stream keys and tokens are removed from them, but read them for anything else private
first. Never attach the `token` file, and never paste a stream key anywhere.

<a id="report"></a>
## How to report

Open [a new issue](https://github.com/jeffmhopkins/JStream/issues/new/choose) and pick the
form that fits. **Help › Report an issue** in the app opens the same place.

- **Bug report:** something went wrong. Give the version from **Help › About JStream**,
  your system, GPU and how you installed, the steps, what happened and what you expected,
  and attach the logs and any crash report.
- **Test pass** (one for each platform): you went through the list above. Mark each line
  worked, failed or couldn't try. Each line that failed also gets its own bug report.
- **Device report:** a camera, capture card, controller or encoder works, or doesn't.
- **Feature request:** something you'd like JStream to do.

Before filing, look at the pinned **Known issues** issue for the current beta, and search
for an existing report: a comment on it with your details helps as much as a new one.
Questions and "is this expected?" go to
[Discussions](https://github.com/jeffmhopkins/JStream/discussions) when they are open.
Security problems go to a
[private report](https://github.com/jeffmhopkins/JStream/security/advisories/new), never
an issue ([SECURITY.md](../SECURITY.md)).
