# The agent's pre-pass on a test machine

Before the maintainer runs a [hardware checklist](hardware-pass.md#checklists) by hand,
an agent signs in to the test machine and runs every check that needs no one: it fetches
the candidate or release, checks the install, and runs the release pass's automatic
checks, the bench, a stream, a recording and the hardware tests. It then writes one
report that marks each checklist line **AUTO-PASS**, **AUTO-FAIL** or **NEEDS PERSON**.

<a id="session"></a>
## The session

The agent works in a Claude Code Remote Control session on the test machine, started by
the maintainer, in a JStream checkout on `main`. The session runs as the maintainer's own
user, with their desktop session, so it can do anything they could do in a terminal there,
and nothing that asks for a password.

<a id="rules"></a>
## Rules for the agent

- **No elevation.** Never run `sudo`, an elevated shell or anything that raises a UAC
  prompt: nobody is there to answer it, and a step that needs it is a NEEDS PERSON line.
  Missing tools (ffmpeg, vainfo, the Vulkan validation layer) are named in the report,
  not installed.
- **Nothing of the maintainer's.** The scripts give every daemon its own port, token,
  logs and data folder, so the maintainer's settings, projects, keys and keyring are
  never read or changed. Don't run the maintainer's own JStream, don't read a stream key,
  and never stream anywhere but the scripts' receiver on `127.0.0.1`.
- **Say what will appear on screen.** Some checks open windows or capture the screen
  (the bench's display scenario, the AppImage launch). Tell the maintainer before they
  run, since they may be at the machine.
- **Screenshots are private.** Check the run's files before anything leaves the machine.
  The Windows pass's zip holds `snapshot-display.png`, a capture of the whole desktop, and
  the Linux pass keeps its desktop captures out of its zip unless `--zip-screenshots` is
  given. Say which files show the screen, and share the zip only once the maintainer
  agrees, or without those files.
- **Leave nothing running.** Each script stops its daemons and the receiver. The Linux
  pass also removes what it unpacked and ends with a `Left on this machine:` line. The
  Windows pass leaves the unzipped release under
  `%LOCALAPPDATA%\JStream-release-pass\release` and its run folder beside it: name those
  to the maintainer, and remove the unzipped release once the run is done.

<a id="steps"></a>
## The steps

1. **Get the build.** Download the packages and their `.sha256` files from the candidate's
   or release's page (`gh release download <tag>`).
2. **Run the platform's pass** with nobody needed:
   - Windows: `scripts\release-pass.bat -AutomatedOnly -Zip <the zip> -Expect <version>`
     ([Windows](hardware-pass.md#windows)). The bench takes about seven minutes and
     captures the screen.
   - Linux: `python3 scripts/release-pass.py --deb <the .deb> --appimage <the AppImage>
     --checkout . --launch` ([Linux](hardware-pass.md#linux)).
   - macOS: the checks by hand in [macOS](hardware-pass.md#macos).
3. **Mark the checklist.** A failed automatic check is AUTO-FAIL on the lines it covers;
   a line whose only checks are automatic and passed is AUTO-PASS; every other line is
   NEEDS PERSON, with the automatic checks it builds on noted. The Linux report does this
   itself.

The agent ends with one reply: the checklist table from the report, the failures with
their details, the NEEDS PERSON lines as the maintainer's to-do list, and where the report
and zip are. A failure gets its own issue, linked from its checklist line.
