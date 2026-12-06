# Connect an agent

An AI agent such as Claude can build and run your scenes through MCP. It gets the same
control you have in the window, and can look at the program with snapshots. Agents can't
connect until you turn this on, and JStream asks you before each new one connects.

<a id="start"></a>
## 1. Start JStream with `--mcp`

JStream then listens for agents on `127.0.0.1:4455`, on this computer only, and keeps the
password agents use in a file named `token` in its data folder, readable only by you.

- **Windows:** right-click `jstream.exe`, choose **Show more options › Create shortcut**,
  open the shortcut's **Properties**, add ` --mcp` at the end of **Target**, and start
  JStream from that shortcut. The token is `%APPDATA%\JStream\token`.
- **macOS:** in Terminal, `open -a JStream --args --mcp`. The token is
  `~/Library/Application Support/JStream/token`.
- **Linux:** run `jstream --mcp` (or the AppImage with `--mcp`). The token is `~/.local/share/jstream/token`.

If another program uses port 4455, the window says so: add `--port 4460`, or any free
port, after `--mcp`, and use that port below. The [headless daemon](headless.md) serves
agents the same way, on the port you give it, but has no window to ask you in: any agent
with its token connects.

<a id="client"></a>
## 2. Point the agent at JStream

There are two ways in. `jstream-cli mcp` is a small proxy the agent's app starts, which
reads the token file itself; it ships in the Windows zip and the Linux `.deb`. Or the
agent's app connects straight to `http://127.0.0.1:4455/mcp` with the token as a bearer
token (`Authorization: Bearer <token>`), which is the way on macOS and with the Linux
AppImage.

**Claude Desktop:** **Settings › Developer › Edit Config**, and add to
`claude_desktop_config.json`, with your own folders:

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

**Claude Code** on Windows, in Command Prompt:

```bat
claude mcp add jstream -e JSTREAM_TOKEN_FILE=%APPDATA%\JStream\token -- "C:\Users\you\Documents\JStream\jstream-cli.exe" --url ws://127.0.0.1:4455 mcp
```

On Linux with the `.deb`, the same with `JSTREAM_TOKEN_FILE=$HOME/.local/share/jstream/token`
and `jstream-cli`. On macOS, and with the AppImage, which has no `jstream-cli`, add the HTTP
endpoint (on Linux the token is `~/.local/share/jstream/token`):

```sh
claude mcp add --transport http jstream http://127.0.0.1:4455/mcp \
  --header "Authorization: Bearer $(cat ~/Library/Application\ Support/JStream/token)"
```

That copies the token into Claude Code's settings, so change the token if those settings
are ever shared ([below](#token)).

<a id="small-models"></a>
**A small model on your own computer:** the full tool list is about 100,000 tokens, which
a local model takes minutes to read before its first step. Ask for the compact list instead:
a dozen tools, with the everyday ones (switching scenes, showing and hiding items, a
snapshot, undo) as tools of their own, and `run` for everything else. Add `--tools compact`
after `mcp` (`jstream-cli --url ws://127.0.0.1:4455 mcp --tools compact`), or connect to
`http://127.0.0.1:4455/mcp?tools=compact`.

<a id="approve"></a>
## 3. Approve it

Restart the agent's app with JStream running. The first time it connects, JStream asks
**Agent wants to connect**: choose **Always allow**, or **Allow once** to be asked again
next time. If nobody answers within two minutes, the agent is turned away.
**File › Settings… › Devices** lists the agents you always allow, and **General** can turn
asking off.

Then ask the agent to build a scene and watch the window. **Agent activity** lists each
change it makes. An agent on another computer that paired as a device and connects to
`/mcp` is listed too, as `device:<name> via MCP`; a device's other connections, such as a
Stream Deck's, are left out as your own. An agent may ask before going live, changing a
stream key, or another step undo can't take back. JStream lets it go live, stop an output,
open, start or revert a project, or play a show only right after it has read where things
stand: if anything changed since, the step is refused and the agent has to look again. It
can undo its own edits; your **Undo** steps through yours, and neither undo overwrites a
later change by the other. Give each agent its own connection: two agents on one
connection share one undo history, and can undo each other's edits. Before a change you
care about, such as the minute before a show, ask it to dry-run the change first: it can
show you each setting the change would alter, before and after, and then apply exactly
that.

<a id="token"></a>
## The token

Treat the `token` file like a password: anyone with it controls JStream. Asking before an
agent connects lets you turn away one you didn't expect, but a program that can read the
file can still get in. To change it, close JStream, delete the file, start JStream again,
and update or restart the agent's app.

Give stream keys to JStream yourself, in **Outputs** or with `jstream-cli output set-key`,
never through the agent, so they never enter its context.

An agent on another computer pairs as a device instead and presents its own device token
at `/mcp` on the network listener. A device token expires 90 days after it was issued,
however often it is used. To keep working, the agent's app trades it for a new one with
`POST /api/v1/pair/refresh`, presenting the current token, once the `refresh_after` time
its last pairing or refresh answer gave has passed; the old token works until the new
one is first used. An app that never refreshes has to pair again when its token expires.
