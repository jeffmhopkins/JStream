# jstream-protocol

<a id="purpose"></a>
## Purpose

The JStream control API. Every capability is a command, query, event or binary stream defined here first
([R-ARCH-001](../../docs/RULES.md#R-ARCH-001)), and the engine, the web UI, the CLI, plugins and MCP agents
all speak it ([D-001](../../docs/DECISIONS.md#D-001)). It is layer 1: plain data types with serde and
`schemars` derives, no I/O, no `unsafe`, and WASM-safe, because `jstream-ui` and `jstream-control` compile it
to `wasm32`. It depends on no other JStream crate. It must never hold engine behaviour: what a type means on
the wire belongs here, how the engine carries it out belongs on the engine's items.

The rustdoc on wire types is not only for Rust readers. It becomes the description text of the JSON Schema
that every client loads and that the MCP server turns into tool descriptions, so it stays terse and current
([R-DOC-015](../../docs/RULES.md#R-DOC-015)).

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `envelope.rs` | `ClientMessage` (`hello`, `request`) and `ServerMessage` (`welcome`, `response`, `error`, `event`), `Call` and its four kinds, `ActionResult` |
| `command.rs` | `Edit`, `Action` and `Batch`; the `Command` classification view; the bind, cue and show checks on actions |
| `query.rs` | `Query` and every query result |
| `event.rs` | `Event`, what the server pushes after the handshake |
| `history.rs` | `history.undo` and `history.redo` |
| `live.rs` | Live values for gestures: which setters `live.set` takes, and the limits |
| `error.rs` | `ProtocolError` with its stable codes, `WireError`, `Blocker` |
| `id.rs`, `version.rs` | Opaque IDs (`Arc<str>`, written as plain strings), `Rev`, `PROTOCOL_VERSION` and `can_serve` |
| `finite.rs` | `Finite32`, the only float type on the wire |
| `geometry.rs`, `geometry/` | `ItemGeometry` and the placement formula; `camera.rs` the scene camera, `drawn.rs` the 3D polygon and its inverse, `group.rs` 3D group poses, `solid.rs` placed 3D models |
| `kind.rs`, `settings.rs` | Kind descriptors, settings maps, typed references and the checks on one value |
| `filter.rs`, `transition.rs`, `motion.rs`, `camera_motion.rs`, `camera_aim.rs` | Filter chains, transition presets and easings, motion modifiers, camera motion and live aim |
| `keyframe.rs`, `organise.rs` | Keyframe scenes and their overrides; folders, labels and scene metadata |
| `audio.rs`, `mix.rs`, `output.rs`, `encoder.rs` | Audio settings, buses and sends; video mixes; outputs and stream keys; encoder profiles |
| `hotkey.rs`, `binding.rs`, `channel.rs` | Key chords, controller and value bindings, channels |
| `timeline.rs`, `show.rs`, `warm.rs` | Timelines, shows, warm scenes |
| `preview.rs`, `frames.rs`, `camera.rs` | Binary preview streams, frame sheets, a device camera feeding a `remote_camera` source |
| `plugin.rs`, `clap.rs`, `pack.rs` | Plugin capability classes and reach checks, the CLAP scan, effect packs |
| `agent.rs`, `pairing_ask.rs`, `youtube.rs` | Agent approval, pairing requests, YouTube state |
| `activity.rs`, `profile.rs`, `quality.rs`, `rendering.rs`, `data.rs`, `values.rs`, `ptz.rs` | The activity log, profiling, stream quality probes, 3D rendering switches, live data, shared values, PTZ shots |
| `schema.rs` | `json_schema()`, the schema generated from these types |
| `fixtures.rs` | Tests only: one value of every message, command, query, event and error variant |
| `parity.rs` | Behind the `fixtures` feature: one batch that builds a collection, and the exact answer to every read of it and to batches rejected against it |

What each protocol version changed for a client is in [CHANGELOG.md](CHANGELOG.md). The generated
[protocol reference](../../docs/reference/protocol.md) lists every call with its one-line description.

<a id="invariants"></a>
## Invariants

- **Every command is an edit or an action** ([R-ARCH-006](../../docs/RULES.md#R-ARCH-006),
  [D-060](../../docs/DECISIONS.md#D-060)). An edit's whole effect is a change to the collection, with an
  inverse computable from the state before it: undoable, batchable, atomic. Everything else is an action,
  never undone or batched. A `Batch` holds only edits; `Call` has exactly four kinds: `batch`, `action`,
  `query`, `history`. Held by `every_command_is_classified`.
- **Names are `noun.verb`** in snake_case ([R-API-002](../../docs/RULES.md#R-API-002)), and the name is the
  serde tag, so MCP tools, the CLI and logs use the same string. Held by `names_are_valid`.
- **Every enum is internally tagged**: `type` names a message, command or event, `kind` names a call's class,
  `code` names an error. A message is one flat JSON object.
- **Every command has a plugin capability class**, or is listed as never granted, so no new command reaches
  plugins without a decision. Held by `every_command_has_a_plugin_scope`.
- **Every variant has a fixture**, so the wire examples cover the whole schema. Held by
  `fixtures_cover_every_variant_in_the_schema`.
- **The schema snapshots are the API review** ([R-TEST-002](../../docs/RULES.md#R-TEST-002)): any change to a
  type or its rustdoc shows as a diff of `schema/protocol.snap` and `schema/examples.snap`. Held by
  `schema_snapshot` and `wire_examples_snapshot`.
- **Versions follow semver apart from the app** ([R-API-001](../../docs/RULES.md#R-API-001),
  [D-046](../../docs/DECISIONS.md#D-046)): an addition bumps the minor, a removal or rename the major. A
  server serves a client with the same major and a minor no newer than its own. The top line of
  [CHANGELOG.md](CHANGELOG.md) is the current version, held by `the_changelog_opens_on_the_current_version`.
  How numbers are taken when several pull requests bump at once is in
  [branches › Protocol versions](../../docs/process/branches.md#protocol). A change to rustdoc alone changes
  no message and takes no version.
- **No float is NaN or infinite on the wire**: wire floats are `Finite32`, checked at construction and
  deserialization.
- **No secret travels** ([R-SEC-001](../../docs/RULES.md#R-SEC-001)): a stream key is write-only, and no
  query, event or log line carries one.
- **Text from outside JStream is marked** ([D-038](../../docs/DECISIONS.md#D-038)): a field that carries it is
  named `remote_*` and its description says it is data.
- **Clients match on `code`, never on `message`.** An unknown error code, event or server message parses as an
  `Unknown` variant that a client skips.

<a id="testing"></a>
## Testing

`cargo test -p jstream-protocol` runs everything; nothing needs hardware. After an intended change to a type
or its rustdoc:

1. `INSTA_UPDATE=always cargo test -p jstream-protocol` (or `cargo insta review`) and read the diff of both
   snapshots.
2. `INSTA_UPDATE=always cargo test -p jstream-mcp`, since the MCP tool list in `jstream-mcp/schema/tools.snap`
   is generated from this schema.
3. `cargo xtask docs generate`, so [docs/reference/protocol.md](../../docs/reference/protocol.md) follows.

The `fixtures` feature exposes `parity.rs`. `jstream-graph` and `jstream-control`'s mock engine are both
layer 2, so neither can test against the other ([R-ARCH-002](../../docs/RULES.md#R-ARCH-002)); both enable
the feature in dev-dependencies only and are held to its answers, so every implementation agrees. Extending
the parity fixture changes no message and never changes `PROTOCOL_VERSION`.

<a id="pitfalls"></a>
## Pitfalls

- **Rustdoc here ships to every client.** The two snapshots are close to 1.5 MB, and every word reaches
  every agent that loads the tools. Write what a client needs to send a call or read a result. Leave out how
  the engine does it, history, and decision or pull request numbers.
- **A new value in a string enum without an `Unknown` fallback breaks older clients.** `OutputState`,
  `EntityKind` and `BlendMode` have none, so a client parsing a message that holds a new value fails the whole
  response. Enums added later (output kinds, kind categories, motion and encoder enums, show enums) parse an
  unknown value as `Unknown`, and the edit checks refuse it. Give a new wire enum that fallback.
- **Every public enum is `#[non_exhaustive]`** except `FilterChain`, which code matches exhaustively.
- **A new optional field must keep old clients working.** It is skipped when absent and defaults on read, so a
  client that never sends it gets the old behaviour.
- **A new variant has several homes.** Add its fixture, its plugin class, its parity answer if it is read from
  the collection, and the MCP tool list follows through the snapshot. The mock in `jstream-control` and the
  CLI usually need it too.
- **IDs are opaque.** A client chooses the IDs of what it creates, so a batch can refer to an object it
  creates earlier in the same batch and an undo can re-create a deleted object under its old ID. Never parse
  meaning out of one.
- **The legacy item transform is deprecated**, not gone: `item.set_transform` and `ItemTransform` keep their
  0.3 meaning until protocol 1.0 removes them with the `privacy.*` calls.
