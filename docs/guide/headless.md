# Headless: the daemon and the CLI

`jstream-daemon` is the engine without a window: the same scenes, sources and outputs,
controlled over the WebSocket API, MCP, `jstream-cli`, or the web UI in a browser. It
ships in the Windows zip and the Linux `.deb`, and builds from source everywhere
([Build from source](build-from-source.md)). It goes live on Windows, macOS and 64-bit
Linux.

<a id="start"></a>
## Start it

```sh
jstream-daemon --token-file ~/.config/jstream/token --port 4460 \
    --collection ~/.config/jstream/collection.json --ui-dir <the ui folder>
```

It prints the token file it uses, then `mcp endpoint: http://127.0.0.1:4460/mcp`, the
`ui:` address with `--ui-dir`, and `listening on ws://127.0.0.1:4460/api/v1/ws` once it
serves. Scripts wait for that last line.

- **The token file** is the control password. Its folder must exist. The daemon creates
  the file with a new token the first time, user-only, and reuses it after that. It
  refuses a file other users can read. Never paste the token into a chat, an issue or an
  agent prompt.
- **The collection** is the project file. Changes are written to it only when a client
  saves (`jstream-cli collection save`); until then they are kept for recovery, and the
  next start restores them. Without `--collection`, everything is lost when it stops.
- **The web UI.** With `--ui-dir` pointing at the `ui` folder (beside `jstream.exe` in the
  Windows zip, `/usr/lib/jstream/ui` from the `.deb`), open the `ui:` address in a browser
  on the same machine. Enter any user name and the token as the password.
- **The CLI** reads the token from `--token-file` or `JSTREAM_TOKEN_FILE`, never from the
  command line: `jstream-cli --url ws://127.0.0.1:4460 scene list`. `jstream-cli help`
  lists every command.

| Option | Meaning |
|---|---|
| `--token-file <path>` | The token file. Default: `JSTREAM_TOKEN_FILE` |
| `--port <port>` | The port on `127.0.0.1`. Default: one the OS picks, printed at start |
| `--collection <path>` | The project file, created if missing |
| `--ui-dir <dir>` | Serve the web UI from this folder |
| `--lan` | Also listen for paired devices on the network, TLS only, on port 4456 (`--lan-port`, `--lan-bind`) |
| `--log-dir <dir>`, `--log-level <spec>` | Where logs go, and the filter (`RUST_LOG` syntax) |
| `--register-vcam`, `--unregister-vcam` | Windows: set up or remove the virtual camera, then exit |

`jstream-daemon --help` lists every option, including JTunnel senders, PTZ cameras and
controllers, effect packs and plugins.

<a id="live"></a>
## Going live by hand

`$cli` stands for `jstream-cli --url ws://127.0.0.1:4460`, with `JSTREAM_TOKEN_FILE` set.

1. **Create the output**, over MCP (the `output` tool with `output.create`) or with
   `$cli edit output.create live <server URL>`. The server URL is `rtmp://host[:port]/app`
   or `rtmps://…`, without the key. `$cli output list` shows it.
2. **Set the stream key with the CLI**, never through an agent, so the key never enters
   the agent's context: `$cli output set-key live --key-file <path>`, or leave out
   `--key-file` and type it. `$cli output status live` then says `stream key set`. A
   warning about plain `rtmp://` means the key crosses the network unencrypted: use the
   service's `rtmps://` address if it has one.
3. **Watch the events** in a second terminal: `$cli events`. A `stats.tick` line comes
   about once a second. Its drop counters are running totals, so zeros are healthy and a
   counter that keeps climbing is worth a report.
4. **Go live:** `$cli output start live`. The events show the output go `starting`, then
   `active`. `reconnecting` means it is retrying a dropped connection; `failed` means it
   stopped, and `$cli output status live` says why.
5. **Check the picture:** `$cli --json video snapshot` returns the program as a PNG in
   base64; an agent gets the same from the `video` tool.
6. **Stop:** `$cli output stop live`, then Ctrl-C in the daemon's terminal. It prints
   `stopped` and exits 0. `$cli output clear-key live` removes a test key from the store.

<a id="exit"></a>
## Exit codes

| Code | Meaning |
|---|---|
| 0 | Stopped by Ctrl-C or SIGTERM, or a `--help`, `--version` or virtual-camera command finished |
| 1 | It couldn't start or keep serving: the message says which file, port or backend failed |
| 2 | The command line didn't parse |
| 3 | Windows: Media Foundation or its AAC encoder is not installed |

Logs and crash reports go to `logs` in the data folder, as for the app
([Troubleshooting](troubleshooting.md)). Each run's log is
`jstream-daemon-<time>-<pid>-<n>.log`, and every change a client makes is a line in
`audit.jsonl` there.
