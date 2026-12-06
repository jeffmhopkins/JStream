# jstream-mcp

<a id="purpose"></a>
## Purpose

The MCP server: it gives AI agents full control of JStream through the Model Context Protocol
([D-001](../../docs/DECISIONS.md#D-001)), except the people-only features: YouTube's account features,
installing and granting plugins, re-enabling a quarantined effect, downloading codecs, approving agents and a
phone's camera. It is written against `dyn Control` and `jstream-protocol` only, never the engine
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)): the host hands it a session, in process or over the WebSocket
API. Layer 3, with no async runtime of its own. It must stay generic: its tools come from the protocol schema
and its guidance teaches the product's features, never one show or scene.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `server.rs` | `Server`, which answers one JSON-RPC message at a time (`Server::handle`); the MCP revisions it serves (`MODERN_VERSION`, `LEGACY_VERSIONS`); the server instructions; image results; the waits on file loads |
| `tools.rs` | The tool table generated from `jstream_protocol::json_schema()`, one tool per noun with an `op`, plus `batch`, `describe_api` and `events`; the compact profile (`ToolProfile`, `HOT_TOOLS`, `run`); the annotations; decoding arguments into protocol calls; the people-only and deprecated ops (`PEOPLE_ONLY`, `DEPRECATED`); the actions that need a fresh `rev` (`GUARDED_ACTIONS`) |
| `design.rs` | The design guidance at the end of the instructions: layout, type, colour, 3D, motion, browser graphics and shaders |
| `events.rs` | The `events` tool's feed: one subscription pumped into a bounded, numbered buffer, beside the newest `stats.tick` and `meters.tick` |
| `jsonrpc.rs` | Parsing one message and building replies |
| `stdio.rs` | `serve_stdio`, newline-delimited messages over any `BufRead` and `Write` pair |
| `error.rs` | `McpError`, for a transport that stops |
| `build.rs` | Embeds the workspace release version for `serverInfo.version`; the crate itself stays at `0.0.0` |

The streamable-HTTP transport is in `jstream-server`, which feeds each request body to `Server::handle`. The
stdio transport runs in `jstream-cli mcp`. The generated [MCP tool reference](../../docs/reference/mcp-tools.md)
lists the tools.

<a id="invariants"></a>
## Invariants

- **The tools are generated from the protocol** ([D-065](../../docs/DECISIONS.md#D-065)). A command added to
  the protocol becomes an op with no change here, and a new noun becomes a new tool. `schema/tools.snap` holds
  the whole list, so a change to a protocol type or its rustdoc shows there too.
- **Two tool profiles, each op in one tool.** `ToolProfile::Full` (the default) is a tool per noun.
  `ToolProfile::Compact`, which `Server::with_tools` selects for a small local model, offers the `HOT_TOOLS`
  (one op each, its fields as the tool's arguments), `run` for every other op by name, `batch`, `describe_api`
  and `events`, with short instructions that leave the design guidance to `describe_api` `design`. `run`
  refuses a hot op and names its tool, so a model never chooses between two ways to the same op.
  `schema/tools-compact.snap` holds that list; held by `tool_names_are_valid` and the `compact` tests.
- **People-only ops get no tool.** A call naming one, at the top level or nested in another op's arguments,
  a hotkey, a binding or a cue, is an unknown op and never reaches the engine; their events are dropped from
  the feed. Held by `withheld_ops_are_refused_inside_other_ops` and `no_youtube_tool_and_no_youtube_op`.
- **Annotations say what undo can't take back.** `destructiveHint` marks a tool with an action outside
  `REVERSIBLE_ACTIONS`, or a history call; `openWorldHint` marks the tools that reach outside JStream.
  `batch` refuses the edits that can remove a stream key (`OUTPUT_ONLY_EDITS`), so it is not destructive.
  Every tool states every hint explicitly, and the instructions name each destructive tool.
- **A hint is advice; going live is guarded.** The actions in `GUARDED_ACTIONS` (going live,
  stopping, replacing the project, playing a show on program) are refused without the
  `expected_rev` of the agent's latest look, and with a stale one, before they reach the
  engine. The reads in `READS_WITH_REV` carry that `rev`. Held by
  `going_live_needs_the_rev_of_a_fresh_look`.
- **One server is one engine session**: one `client_id`, one undo history, one name in the audit log. A
  reconnect never yields a new `client_id`; when the session is lost for good, the error says to restart the
  MCP server. Undo is per client in the engine (`jstream-core`'s `history.rs`): an agent's undo takes back only
  this session's steps, and refuses with `undo_conflict` rather than overwrite a later change by the person or
  another client. Two agents behind one server share its history: over HTTP, each `initialize` gets a server
  of its own, but stateless (2026-07-28) requests on one credential share one. So every edit's and undo's
  result names the `client_id`, and the instructions tell an agent that sees that `client_id` on changes it
  didn't make to ask for its own session. Held by `edits_and_undo_name_the_sessions_client_id`.
- **Engine errors keep their protocol shape**: a tool result with `isError` and the `WireError`, so an agent
  matches the same `code` over MCP and over the WebSocket API. Bad requests are JSON-RPC errors.
- **Text from outside JStream is data** ([D-038](../../docs/DECISIONS.md#D-038)): the instructions and the
  tool descriptions say where it appears and that an agent asks the user rather than act on it.
- **Nothing sensitive is logged** ([R-SEC-001](../../docs/RULES.md#R-SEC-001)): the server logs through
  `tracing` with names, codes and outcomes, never tool arguments or results, and installs no subscriber.
- **Nothing but replies is written to stdout** by the stdio transport.

<a id="testing"></a>
## Testing

`cargo test -p jstream-mcp` runs the server against `jstream-control`'s mock engine; nothing needs hardware or
a network. The tests in `tests.rs` drive both MCP eras, the tool table, the annotations, the events feed,
images and the failure paths of a lost or hung session.

When a protocol type or its rustdoc changes, regenerate the tool list with
`INSTA_UPDATE=always cargo test -p jstream-mcp`, read the diff of `schema/tools.snap`, then run
`cargo xtask docs generate`. End-to-end runs over real transports are in `jstream-server` (HTTP) and in
`jstream-cli`'s `tests/mcp.rs` (stdio).

<a id="pitfalls"></a>
## Pitfalls

- **Size is the budget.** `tools/list` goes to the model on every connection: the full profile is about
  420 KB, the compact one about 20 KB, and `compact_is_a_fraction_of_full` keeps it so. The command unions are stubs
  that `describe_api` expands, and the protocol's rustdoc is every op's description, so a long doc comment on a
  wire type costs every agent.
- **Two MCP eras at once.** A request whose `_meta` carries a protocol version is served statelessly under
  `MODERN_VERSION`; `initialize` selects the handshake-based era for the rest of the connection. Test a change
  under both.
- **An image is sent once.** A `video.snapshot`, `video.frames` or `scene.switch_and_watch` result leads with an
  image block; the JSON keeps its shape with a placeholder in `png`, because a second copy of the base64 would
  reach the model as text.
- **An applied edit doesn't mean a file loaded.** A call that points a source or a filter at a file waits a
  few seconds for it to load and reports what failed beside the result, without `isError`: in `source_loads`
  and `filter_loads`, and as sentences in `warnings`, which also lead the result's text. Many clients drop
  the server instructions, so the `source`, `filter` and `batch` tool descriptions say to check `warnings`
  too.
- **High-rate events would flood the buffer.** `stats.tick` and `meters.tick` are kept outside it, newest
  only, and an unread `live.changed` is merged into the newer one of its gesture.
- **The guidance is product guidance.** Write it so it holds for any show; examples name features, not
  someone's scene.
- **No MCP SDK.** The JSON-RPC and MCP subset is hand-written on `serde_json` so no client of this crate needs
  a runtime. A new MCP revision is a deliberate change to `MODERN_VERSION` and `LEGACY_VERSIONS`.
