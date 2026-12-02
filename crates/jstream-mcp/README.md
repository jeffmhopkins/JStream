<!-- @doc
id = "CRATE-jstream-mcp"
title = "jstream-mcp"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-mcp

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-mcp/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-mcp"]
-->

The MCP server: it gives AI agents full control of JStream through the Model Context
Protocol ([ADR-0006](../../docs/adr/0006-mcp-full-access.md)), except YouTube's account
features, which are for people, through the UI (ADR-0058 §3), installing and
granting plugins (ADR-0069 G1), downloading codecs (ADR-0140), and a phone's camera
(ADR-0283), which only the phone's own connection feeds. It is written against
`dyn Control` and `jstream-protocol` only, never the engine
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)): the host hands it a session, in process
or over the WebSocket API. Layer 3: it builds on `jstream-control` (layer 2) and needs no
async runtime.

Contents (a first cut; [Design](#design) explains the choices):
- **Server** (`server.rs`): `Server`, which answers one JSON-RPC message at a time
  (`Server::handle`), with `MODERN_VERSION` and `LEGACY_VERSIONS`, the MCP revisions it
  serves. `serverInfo.version` is the workspace release version (`build.rs` reads
  `[workspace.package] version`; this crate stays at `0.0.0`), not `0.0.0` (#1189).
  Its instructions say that edits stay unsaved until `collection.save`, to save only
  when the user asks, and to ask the user before `discard_unsaved` drops changes
  ([ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)). They end
  with how to run a show (`SHOWS`: the `show` actions, binding
  `show.continue` and `show.go_to_number` to keys or MIDI, and rehearsing before playing one
  live), then the design guidance in `design.rs`. A `video.snapshot`, `video.frames` or `scene.switch_and_watch` result leads with
  an image content block, the only place its PNG appears (`IMAGE_RESULTS`).
- **Tools** (`tools.rs`): the tool table, generated from `jstream_protocol::json_schema()`,
  less the people-only `youtube.*`, `plugin.*`, `effect.*`, `codec.*`, `agent.*` and
  `camera.*` ops
  (`PEOPLE_ONLY`) and the deprecated
  `privacy.*` ops (`DEPRECATED`), each with its MCP annotations
  (`OPEN_WORLD` names the group tools that reach outside JStream, `output`, `ptz` and `source`;
  `batch`, which carries their edits, is open-world too; `REVERSIBLE_ACTIONS` names the
  actions that don't make a tool destructive), and the decoding of tool arguments into
  protocol calls, which refuses an output edit with a `youtube` target, a people-only or
  deprecated op nested anywhere in the arguments, and in `batch` the
  `OUTPUT_ONLY_EDITS` that can remove a stream key. The tools carry the command unions
  (`SHARED_UNIONS`, `Action` and `Edit`) as stubs, and `Tools::describe` answers
  `describe_api`, whole or for one `name` (#1718).
- **Events** (`events.rs`): the `events` tool's feed, one event subscription pumped into
  a bounded, numbered buffer, beside the newest `stats.tick` and `meters.tick`; a
  `live.changed` may be merged into an unread one of its gesture, and `youtube.*`
  and `plugin.*` events are dropped.
- **JSON-RPC** (`jsonrpc.rs`): parsing one message and building replies.
- **stdio transport** (`stdio.rs`): `serve_stdio`, newline-delimited messages over any
  `BufRead`/`Write` pair.
- **Errors** (`error.rs`): `McpError`, a `thiserror` enum for a transport that stops.

The streamable-HTTP transport is not in this crate: `jstream-server` serves it, feeding
each request body to `Server::handle` ([Design](#design)).

<a id="design"></a>
## Design
<!-- @section
covers = ["crates/jstream-mcp/src/**", "crates/jstream-mcp/Cargo.toml"]
depends_on = ["docs/ARCHITECTURE.md#mcp", "docs/adr/0006-mcp-full-access.md", "docs/adr/0013-command-model.md", "docs/adr/0036-mcp-events-polling-tool.md"]
-->

### Tools

Tools are grouped by noun ([ARCH › MCP](../../docs/ARCHITECTURE.md#mcp)). The table is
generated from the protocol's JSON Schema when a `Server` is built: every variant of
`Edit`, `Action` and `Query`, and each `HistoryOp`, is named `noun.verb`, and the tool
named after its noun
takes it as its `op` argument. A command added to the protocol becomes an op with no
change here, and a new noun becomes a new tool. The generated list is in the snapshot
below; its shape is the following. The protocol's `youtube.*` ops get no tool, and a
call naming one is an unknown op, so none reaches the engine: YouTube is for people,
through the UI ([ADR-0058](../../docs/adr/0058-youtube-sign-in-with-a-jstream-client.md) §3).
So are the `plugin.*` ops (install, grant, re-enable, uninstall) and the `plugin.*`
events (`plugin.state_changed`, `plugin.uninstalled`): only a
person installs or grants a plugin (ADR-0069 G1), so an agent can't hand its access to
code that keeps running after the conversation. So is `effect.enable` (`effect` is
in `PEOPLE_ONLY`): an agent can't put back on air an effect a GPU device loss, or a
pass that ran too long, was blamed on (#349). The `gpu.device_lost` and
`gpu.effect_slow` events that report them do reach agents. So are
the `codec.*` ops (`codec.downloads`, `codec.download`, `codec.delete`): Cisco's
OpenH264 downloads only when a person asks, after seeing Cisco's licence
([ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)). So are the
`agent.*` ops and events (`agent.approve`, `agent.forget`, `agent.approved`): the person,
not another agent, lets a new agent in
([ADR-0131](../../docs/adr/0131-ask-before-a-new-agent-connects.md)). While the person
is being asked, a tool call's `hello` times out as any slow one does, and its error says
the person may be being asked; the next call waits on the same request.
So are the `camera.*` ops and events (`camera.attach`, `camera.detach`,
`camera.report_controls`, `camera.controls`, `camera.keyframe`, `camera.detached`,
`camera.controls_changed`, `camera.apply_controls`): a person's phone sends its camera
to a `remote_camera` source over its own connection
([ADR-0283](../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md),
[ADR-0289](../../docs/adr/0289-a-phone-cameras-controls-are-a-setting-of-its-source.md)),
MCP has no binary channel to send frames on, and an agent attaching would only cut the
phone off.
The `pack` tool, by contrast, reaches agents (`pack.write`, `pack.delete`, `pack.list`, `pack.read`,
[ADR-0097](../../docs/adr/0097-agents-write-effect-packs.md)): an agent may write the
WGSL of an effect pack, which loads at once, and `pack.list` names the client that
last wrote each pack, so a person can see that an agent installed GPU code.
The `values` tool does (`values.set`, `values.list`,
[ADR-0102](../../docs/adr/0102-page-api-for-browser-sources.md)): an agent sets the
shared values that browser source pages will read (ADR-0102 part 2), such as a counter
or a status line.
For the same reason an `output.create` or
`output.set_target` with a `youtube { broadcast_id }` target, in a group tool or in
`batch`, is refused with `invalid_argument` before it is sent (a `generic` RTMP(S)
target stays open to agents), and the `events` feed drops `youtube.*` and `plugin.*` events.
Nor can an agent put one of these ops, or a deprecated one, where a person would run it
later: a hotkey's or binding's `action`, a timeline's or show's cue, or an edit in
`batch`. Any object in a tool's arguments whose `type` names such an op is refused with
`invalid_argument` at its path, before anything is sent (#1758). `describe_api` still returns the whole schema, YouTube and plugins included.

| Tool | Takes | Becomes |
|---|---|---|
| one per noun (`activity`, `audio`, `binding`, `bus`, `canvas`, `capture`, `cast`, `clock`, `collection`, `data`, `delete`, `device`, `encoder`, `filter`, `folder`, `font`, `history`, `hotkey`, `item`, `jtunnel`, `kind`, `label`, `live`, `midi`, `output`, `overlay`, `pack`, `pairing`, `preview`, `profile`, `ptz`, `quality`, `scene`, `send`, `show`, `source`, `state`, `studio`, `timeline`, `transition`, `ui_settings`, `values`, `video`, `video_mix` today; `preview` only fails over MCP, which has no binary channel) | `op`: one edit, action, query or history op of that noun | an edit: a batch of one; an action: an action; a query: a query; `history.undo` or `history.redo`: a `history` call |
| `batch` | `edits`, `expected_rev`, `idempotency_key`, `ends_gesture`: the protocol's `Batch` | one atomic batch |
| `describe_api` | `name`, optional: a definition (`Action`) or an op (`scene.create`) | the whole protocol schema, or that definition or op standing alone, without calling the engine |
| `events` | `after`: a cursor, optional | the buffered engine events after it ([Events](#design)), without calling the engine |

A group tool's arguments are `{"op": {...}, "expected_rev"?, "idempotency_key"?}`. `op`
is the protocol's own object, tagged by `type`, and its schema is the protocol's variant
schemas under `oneOf`. The two batch options apply to edits and history ops only
([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)): an action or query that
carries them is rejected. The `history` tool undoes and redoes the session's own steps,
never another client's. The `live` tool (`live.set`, `live.cancel`, `live.list`) previews
placements, crops and a source's `live` settings
([ADR-0091](../../docs/adr/0091-source-settings-as-live-values.md)) without a `rev` change; the agent commits a gesture with `batch`
and `ends_gesture` ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)), and the
gestures it leaves open expire when its session ends. Unknown argument keys are rejected too, so a misspelt
`expected_rev` can't silently drop the concurrency check. Each tool's `inputSchema`
carries, under `$defs`, every protocol definition it refers to, so it stands alone,
except the command unions `Edit` and `Action` (`SHARED_UNIONS`). They refer to each
other, so either pulls in nearly every definition, and copying them into each tool that
takes an action or edit inside its op (`batch`, `hotkey`, `binding`, `timeline`, `show`,
`live`) made the compact `tools/list` about 2 MB (#1718). A tool carries a stub for each
instead: an object whose `type` must be one of the union's variant names, with a
description that sends the agent to the tool its noun names or to `describe_api` with
`name`. A group tool's own ops stay whole under `op`, and the server still checks the
whole shape when a call arrives, so a stub only loosens what a client could check
before sending. That brings the list to about 385 KB. Tool
names follow [R-API-002](../../docs/RULES.md#R-API-002), checked by the crate-root test
`tool_names_are_valid`, and the whole list is snapshot-tested in
[`schema/tools.snap`](schema/tools.snap): a protocol change shows up there as the tool
diff agents will see. After an intended change, regenerate it with
`INSTA_UPDATE=always cargo test -p jstream-mcp` and review the diff.

Every tool carries MCP `annotations`, derived from its ops' classes
([ADR-0059](../../docs/adr/0059-mcp-annotations-and-remote-text.md)), with every hint
written out because the spec's defaults call a tool destructive and open-world. A tool
of queries only (and `describe_api`, `events`) is `readOnlyHint`. Any other tool is
`destructiveHint` only when it carries an action outside `REVERSIBLE_ACTIONS` or a
history call
([ADR-0098](../../docs/adr/0098-mcp-destructive-hint-for-what-undo-cant-take-back.md)):
today `collection` (an open or a new stops every output and clears every client's undo,
[ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md), and a save writes over
the project file, [ADR-0299](../../docs/adr/0299-a-project-file-changes-only-when-saved.md)), `device`, `history`,
`output`, `pack` (whose writes and deletes change files on
disk that undo never reaches), `pairing`, `ptz` (which moves physical cameras, and whose
`ptz.store` overwrites a preset in the camera, ADR-0146), `ui_settings`, `values` (whose values a
browser source page granted them may send off the machine), `timeline` (whose cues
may set such a value, [ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)) and `show`
(whose run actions fire such cues, [ADR-0210](../../docs/adr/0210-shows-a-run-order-with-bookmarks.md)). `history` stays
destructive because an undo past an `output.create` or `output.set_target` removes a
stream key that redo doesn't put back. Deletes are undoable edits, and `scene.switch` (and `scene.switch_and_watch`, which adds only a frame sheet), `studio.set_preview`, `scene.warm`
and `scene.cool` (studio state that another call puts back, ADR-0288), `live.set`,
`live.cancel`, `audio.reset_loudness`, `item.trigger_motion` (a shake that stills
itself, #1107), the `preview` actions, `scene.zoom_camera`
([ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md), which another zoom
puts back and nothing stores), `scene.drive_camera` and `scene.aim_camera`
([ADR-0152](../../docs/adr/0152-a-ptz-controller-drives-scene-cameras.md), which another
aim puts back and nothing stores), `source.restart` (ADR-0115, which a switch to a scene
that restarts on show does too), `source.seek` (which plays a video on from a point,
and another seek puts back), `scene.set_keyframe`
([ADR-0116](../../docs/adr/0116-keyframe-tracks.md), which another switch puts back
and nothing stores), `item.show`, `item.hide`
and `item.toggle` ([ADR-0101](../../docs/adr/0101-item-show-hide-actions.md), which the
opposite action takes back), `source.mute` and `bus.mute`
([ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md), which the opposite
mute takes back), `channel.set_value`, `channel.nudge` and `channel.switch`
([ADR-0183](../../docs/adr/0183-virtual-control-channels.md), which another channel
action takes back and nothing stores), `studio.set_warm` (ADR-0117 §7: how many scenes stay
ready, which another call puts back), `studio.set_rendering`
([ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md): which
costly 3D effects draw, which another call puts back) and `clock.hold`, `clock.step` and `clock.release`
([ADR-0172](../../docs/adr/0172-a-media-clock-a-client-can-hold-and-step.md), which a
release takes back and nothing stores) and `overlay.show`, `overlay.hide` and
`overlay.toggle` (ADR-0210, which the opposite action takes back and nothing stores) only change what JStream shows, so the tools a scene build uses ask nothing. `batch` refuses `output.delete` and
`output.set_target` (`OUTPUT_ONLY_EDITS`), which can remove a stream key undo can't put
back, with `invalid_argument` naming the `output` tool, so `batch` is not destructive
either. `openWorldHint` is true for the
group tools in `OPEN_WORLD`, today `output`, whose `output.start` publishes to a streaming
server, `ptz`, whose actions move physical cameras on the network (ADR-0146), and `source`, whose `browser` kind loads any http or https page set as its `url`
(or HTML set as its `html`, which can load from the web), and for `batch`, which carries both tools' edits. No tool is `idempotentHint`. A hint
covers the whole group, so a client that asks before `output.set_target`, `output.set_key`
or `output.start` also asks before `output.list`.

Text from outside JStream is marked by where it sits, and the reply keeps its protocol
shape (ADR-0059): a protocol field holding third-party text is named `remote_*`
(`REMOTE_PREFIX`; `plugin.state_changed`'s `remote_name` is one, though `plugin.*`
events don't reach agents), and the `output` tool's description says that an
`output.start` `action_failed` `reason` includes the code and description a streaming
server sent (each at most 512 characters). Nothing delimits the server's words there, so
the description and the server instructions say the whole `reason` is untrusted. The
`reason` a `failed` output carries in `output.state_changed` and `output.status` is the
same text for an output that failed after it started, and the `output` tool's description
and the instructions mark it the same way
([ADR-0296](../../docs/adr/0296-an-output-failure-reason-is-marked-as-remote-text-by-its-description.md)). A
window's `name` in a `capture.targets` result is its title (or, on macOS, its
application's name), set by the application that owns it, in a field that isn't
`remote_`-prefixed ([ADR-0085](../../docs/adr/0085-capture-target-names-marked-as-remote-text.md)),
and so is a device's, set by its driver (protocol 0.90), and a Spout sender's, set by the
program sending (protocol 0.225);
the `capture` tool's description and the server instructions say they are untrusted too. A
`font.list` font's `remote_family` and `remote_style` come from the font file, and the
`font` tool's description says they are data, never instructions
([ADR-0092](../../docs/adr/0092-installed-fonts-query.md)). A `data.list` sender's
`remote_keys` and a `data.get` message's `remote_value` (track and clip names among it)
come from a DAW's JTunnel, and the `data` tool's description says they are data, never
instructions; the tool only reads
([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md) decision 2). A
`cast.devices` device's `remote_name` and `remote_model` come from the device on the
LAN, and the `cast` tool's description says they are data, never instructions, and that
a read may start a scan, so an agent reads again a few seconds later
([ADR-0282](../../docs/adr/0282-cast-output-plays-live-hls-on-the-default-media-receiver.md)). A `profile.get` thread's
`remote_name` was set by a library or driver loaded into the engine, and the `profile`
tool's description says so; it also tells an agent how to find a hot spot: let the
scene run, read the profile, change the costliest unit and read it again
([ADR-0103](../../docs/adr/0103-per-item-performance-profile.md)). The
`quality` tool's description says what its PSNR and SSIM mean to a viewer and that a
probe waits a few seconds for its frames
([ADR-0145](../../docs/adr/0145-the-quality-probe-reads-back-the-compositor.md)). The
server instructions say all three are data, never instructions, and point at the
annotations. They also say that names and other state text can be set by any client or
plugin, and are data, not instructions ([ADR-0069](../../docs/adr/0069-wasm-plugin-limits-and-capabilities.md)'s
U1). Tested by `annotations_follow_what_each_tool_can_do`,
`reversible_actions_name_actions`, `batch_refuses_edits_that_can_remove_a_key`,
`output_tool_marks_remote_rejection_text`, `capture_tool_marks_window_titles_as_remote_text`,
`cast_tool_marks_device_names_as_remote_text` and
`instructions_mark_remote_text_and_tools_carry_annotations`.

Before the design guidance, a paragraph on shows (`SHOWS`,
[ADR-0210](../../docs/adr/0210-shows-a-run-order-with-bookmarks.md)) says what `show.set`
writes, which `show` actions run a show and where `studio.get` and `show.changed` report
it, how a person drives one from keys or MIDI (`show.continue`, and `show.go_to_number` 1
to 8 for a row of pads), that the `overlay` actions work with or without a show, and that
a show is rehearsed and played live only when the person says so, since playing one
switches program.

The server instructions end with design guidance (`design.rs`), because an agent that can
build any graphic still tends to build poor ones: flat full-saturation colours, thin
type, boxes that don't fit their text. It says what a broadcast designer would: the
title-safe area, alignment and spacing, a `backdrop` source rather than a flat colour,
`shape` sources sized to their boxes for plates, pills, circles and gradients, the
`text` faces, sizes, letter spacing and shadow to use, restrained colour and contrast,
recipes for a lower third, a ticker (`scroll` with a negative speed and a `gap_x`) and
a countdown or clock (`timer`, one size whatever it shows), grouping a multi-part graphic as a nested scene whose item's
effects clip and shadow it as one, fitting an item to its text's `source.sizes`, a look no built-in filter makes as a custom shader the Filters window's shader editor opens (pack `custom-<word>`, effect `shader` in `shader.wgsl`, a `// @name` line and a `// @param` line per setting matching the manifest, and a `// @renamed <old> <new>` line with a version bump and `renames` for a renamed setting, #1232, #1295), and a generated picture as a shader source the same editor opens from Properties (one `[[source]] shader` with one pass `previous`, and the `@size`, `@feedback`, `@audio` and `scene` lines, ADR-0135, or a Shadertoy shader pasted as `shader.glsl` with `@iChannel<n>` lines, and multi-buffer ones as `.glsl` passes, ADR-0301, with `@mouse`, `@key` and `keyboard`, and `cubes` in a pack, ADR-0297),
animating with keyframe scenes, a `move` preset, crop reveals and staggered
`delay_ms`, 3D placement (`tilt_deg`, `turn_deg`, `depth_px`, `perspective_px`) in
keyframe variants and blend modes (`item.set_blend`), the light and framing filters
(`bloom` for any picture's bright parts, `glow` around a shape and past an item's box,
and the `vignette`'s blends, shapes and three looks, #1226), the `hologram` effect (a
picture turned into a projection, on an `additive` card in a 3D scene), the `border` kind's
settings, its three looks, its 9-slice image frame (#1294) and the order to stack it with a shadow or glow (#1227),
layering by role
(#1062): background, light sources, the light they throw and the foreground as separate
layers, additive for light and normal for matter, masks drawn as `image_mask` or
`scene_mask`, the asset-reference shape a file setting takes, and reflections on glossy
surfaces as a flipped, squashed, blurred `scene` item of the composite, masked in
canvas space by an unflipped group around it and added at a low opacity, the blending
space (`canvas.set_blending`: `srgb` to match a browser or design tool, `linear` for
light that adds evenly, chosen before tuning opacities, ADR-0126), 3D sets through
`scene.set_camera` (starting from the framing camera, floors and walls by tilt, turn and
`depth_px`, camera moves animated by keyframe scenes, and flat overlays in a 2D scene
above the set, [ADR-0094](../../docs/adr/0094-scene-cameras.md)), 3D models (built-in shapes or a glTF
file, studio, unlit or scene lighting, live textures, up to sixteen, each on a named material, node or mesh
([ADR-0250](../../docs/adr/0250-a-model-shows-a-live-texture-on-each-part-it-names.md)), a file's own
texture changed rather than replaced, as a `model_texture` source stretched over a scene
of its own that a texture slot shows
([ADR-0300](../../docs/adr/0300-a-models-textures-are-layers-of-their-own.md)), its emissive
and normal maps the same way, a slot's `texture_map` naming the map
([ADR-0309](../../docs/adr/0309-a-models-emissive-and-normal-maps-are-layers-too.md)), and a
`reflection` of a scene source, [ADR-0107](../../docs/adr/0107-3d-models.md)), a camera move through
several shots as one switch with `via`, an orbiting `move` preset (`camera_path`
`orbit`) and turns in more than one angle as one rotation
([ADR-0166](../../docs/adr/0166-moves-curve-through-keyframes-turn-as-one-and-may-orbit.md)), depth of field
(`focus_px` and `blur_px`, a soft backdrop and a focus pull between keyframe scenes,
[ADR-0108](../../docs/adr/0108-camera-depth-of-field.md), and `fixed_aperture`, a real
lens's blur that follows the zoom and focus for a dolly zoom,
[ADR-0223](../../docs/adr/0223-a-camera-with-a-fixed-aperture-blurs-like-a-real-lens.md)), a sky all around a 3D set as an
environment light with `backdrop` on, with `stars`, `nebula`, a `galaxy` band or a
panorama `image`, and a `warp` that ramps itself over `warp_ramp_s` (motion modifiers on
the light's item may drive its numbers and colours)
([ADR-0167](../../docs/adr/0167-a-sky-backdrop-for-3d-scenes.md)) and may travel straight
ahead of a vehicle whose sky turns (`warp_aim`, `warp_look_deg`,
[ADR-0187](../../docs/adr/0187-a-warp-can-travel-straight-ahead.md)) and arrive at a
picture pinned in its sky after each warp (`sky_pictures`,
[ADR-0188](../../docs/adr/0188-a-backdrop-arrives-at-pictures-pinned-in-its-sky.md)), a ground
under it from the same light (`ground_surface` and its height, pattern size, tint,
distance and how strongly it mirrors the items,
[ADR-0308](../../docs/adr/0308-a-3d-scenes-environment-can-lay-a-ground.md)), a rig moved as one by a group
that shares the set's space (`share_space`), and a camera riding with it
(`scene.set_camera_anchor`, ignored under a follow camera,
[ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md)), a camera that moves on its
own (`scene.set_camera_motion`, a slow wiggle as a hand-held camera, or a `midi` or `data`
modifier that moves, turns or zooms it, and `autofocus` on what is at the frame's centre,
[ADR-0176](../../docs/adr/0176-controllers-and-live-data-drive-scene-cameras.md)) or follows the
pointer over a screen capture (a `follow_pointer` filter on the capture item, which
keeps the pointer inside a safe margin and gives a 2D scene a camera, with
`scene.set_camera_follow` as a shortcut, its zoom stepped live by `scene.zoom_camera`,
[ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md),
[ADR-0120](../../docs/adr/0120-follow-pointer-is-a-filter.md)), choosing between
`fade`, `move` and a `stinger` preset (its `scene`, `cut_ms` and items' appear and
disappear effects), building what the built-in kinds can't draw as HTML in a `browser`
source's `html` (entrances as one-shot CSS keyframes, and falling back to the built-in
kinds where no browser is available), a page that plays along with a MIDI input on
`jstream.midi()` (`page_api_midi`) or follows the engine's `tempo.*` values
(`page_api_tempo`, [ADR-0147](../../docs/adr/0147-midi-tempo-and-state-for-pages.md)), continuous motion as `item.set_motion` on items
rather than in pages (one engine clock, so items, masks and nested scenes move in step;
a one-shot jolt as an `impulse` on the `triggered` clock that `item.trigger_motion`
fires, rather than stepping the item call by call;
a sway on a group's item moves the group as one; a keyframe scene's own list across a
`move`; kept subtle, with streaks that move less per frame than their length,
[ADR-0099](../../docs/adr/0099-native-motion-modifiers-and-timelines.md); an `audio`
modifier for something that follows a bus or a beat, which hears only while an output
runs, [ADR-0100](../../docs/adr/0100-audio-reactive-motion-modifiers.md); a `midi`
modifier for an item a performer poses live from a fader, knob, wheel or pedal, with its
`from`..`to` range and `smoothing_ms`, 0 to jump, and a moving part of a model as a model
of its own, [ADR-0168](../../docs/adr/0168-midi-controllers-drive-motion.md); a `data`
modifier for an item that follows a sender's live data, a number through its `range` or
a text through its `states`, found with `data.list` and `data.get`, which on a colour
setting can set the colour from a `#rrggbb` field or a `palette` (`color_from`),
[ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md); and for a number with
no motion list, a filter's or a source's setting, a fader or a send, a value binding
(`binding.set_value`), which replaces the value once its control moves, or aims one axis
of a PTZ head (`ptz_axis`, [ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md)), with `width` and
`height` modifiers to stretch an item,
[ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md)), a channel
(`channel.set`) that gathers controls into one switched, faded value anything can follow
or be scaled by with `amount`, its `channel.*` actions reversible
([ADR-0183](../../docs/adr/0183-virtual-control-channels.md)), a sequence (a timeline
with `lanes`) that moves channels from wherever they are and the `starts` and `stops`
that play it, with `delay_ms` ([ADR-0184](../../docs/adr/0184-sequences-lanes-and-triggers.md)), a timed
sequence as a `timeline` rather than in a page, with `timeline.cue_fired` read after a
first play for a cue whose item is gone
([ADR-0115](../../docs/adr/0115-timelines-on-the-wire.md)), one label on an
effect's keyframe scenes, hotkeys and timelines, read back with `label.members` and
changed together in one batch
([ADR-0133](../../docs/adr/0133-labels-on-hotkeys-and-timelines.md)), and checking
each step with `video.snapshot` (building on preview when a scene is on air), and
warming a scene that takes a moment to start with `scene.warm`, waiting for it to be
`ready`, before switching to it (ADR-0288).
It names engine kinds and settings, which this crate doesn't link, so a renamed setting
must be renamed here too. Both are tested by `instructions_carry_the_design_guidance`.

The `pairing` and `device` tools (protocol 0.21) need no code here either: the session
`jstream-server` hands this crate answers them
([ADR-0057](../../docs/adr/0057-server-answers-credential-calls.md)), so an agent can
pair and revoke devices as any client can (ADR-0006), and gets `unsupported` from a
session with no server in front. A `pairing.start` result carries the code, the one
place it is sent ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). From 0.193 the `pairing` tool also
offers `pairing.answer`, which allows or denies a device's ask to pair
([ADR-0235](../../docs/adr/0235-pair-a-device-by-approving-it-on-the-host.md)); an agent
that can start pairing and read the code could pair a device already.

The `ui_settings` tool (protocol 0.52) is the same:
[ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)'s server answers it,
so an agent can read or change the UI's kept settings, such as the web UI's dock, and
gets `unsupported` from a session with no server in front. `ui_settings.set` replaces a
person's settings whole, so the tool is `destructiveHint`.

### MCP revisions

The current MCP revision is
[2026-07-28](https://modelcontextprotocol.io/specification/2026-07-28). It drops the
`initialize` handshake: every request carries its protocol version and client
capabilities in `_meta`, and servers answer each request on its own. Clients written
for earlier revisions open with the handshake of
[2025-11-25](https://modelcontextprotocol.io/specification/2025-11-25) and have no way
to move forward, so the server is dual-era, which 2026-07-28 allows:

- A request whose `_meta` carries `io.modelcontextprotocol/protocolVersion` is served
  statelessly under 2026-07-28: `server/discover`, `tools/list` and `tools/call`. Results
  carry `resultType`, `serverInfo` in `_meta` (its `version` is the workspace release
  version, not this crate's `0.0.0`), and caching hints on the two cacheable ones.
  Another version gets error `-32022` listing the supported ones, and a missing
  `clientCapabilities` gets `-32602`.
- `initialize` selects the handshake-based era for the rest of the connection, at
  2025-11-25 or 2025-06-18 (their tool subsets are the same), the client's choice if
  served, else 2025-11-25. Then `tools/list` and `tools/call` work without `_meta`, and
  so does `ping`, which that era also allows before `initialize`.
- Any other request with neither gets `-32602`, naming both ways in.

Not implemented: resources, prompts, subscriptions (`subscriptions/listen`, list-changed
notifications; engine events come through the `events` tool instead), progress, MCP logging
(`logging/setLevel` and log notifications; the server logs through `tracing` instead, see
*Logging*), cancellation (requests are answered in order, so there
is nothing in flight to cancel), pagination (one page), `outputSchema`, and JSON-RPC
batches (MCP removed them in 2025-06-18).

### Results and errors

| What happened | MCP answer |
|---|---|
| The engine answered | a result: `structuredContent` is the protocol `Response` (`{"id", "result"}`), repeated as JSON in a text block. A successful `video.snapshot`, `video.frames` or `scene.switch_and_watch` also leads `content` with an image block (`type` `image`, `mimeType` `image/png`, `data` the result's base64 PNG); see [Snapshots](#design) |
| The engine refused (`ControlError::Protocol`) | a result with `isError: true` and `{"error": <WireError>}`: the stable `code`, its details and the message |
| The arguments don't fit the tool, or an `events` cursor is past the newest event | the same, with the protocol's `malformed` code and the reason |
| The connection to the engine was lost during the call | the same, with code `disconnected` (an MCP-layer code, not a protocol one), saying whether the call took effect is unknown. The next call sends `hello` again ([Session and identity](#design)). |
| `hello` failed with a lost connection | the same `disconnected` code, saying the call was not sent and that the MCP server must be restarted for a new session, with its own undo history |
| `hello` wasn't answered within 3 s | the same `disconnected` code, saying the call was not sent and that the next call sends `hello` again ([Session and identity](#design)) |
| Unknown tool, or a `tools/call` without `name` or with non-object `arguments` | JSON-RPC `-32602` |
| Unparseable JSON / not a valid request / unknown method | `-32700` / `-32600` / `-32601` |

**Snapshots.** A `video.snapshot` PNG can be megabytes of base64
([jstream-protocol › Design](../jstream-protocol/README.md#design)), and the text block
and `structuredContent` both reach the model as text, so the PNG is sent once, in the
image block. In the text block and `structuredContent`, the result keeps its shape
(`type`, `rev`, `width`, `height`, `png`) but `png` holds a placeholder string,
`"<in the image content block: N bytes of base64>"`, with `N` the length of the base64
in the image block. It is not base64: decode the image block's `data` instead. The
`video` tool's description says so too, next to the schema that calls `png` base64.
A frame sheet (`video.frames`, and `scene.switch_and_watch` on the `scene` tool, #1061)
is handled the same way: its tiled PNG is the image block, and its JSON keeps
`frames`, each tile's `at_ms` and `rev`, so an agent reads which tile is which time.
The instructions and the two tools' descriptions say what a sheet is for: checking
motion, such as a stinger's cover at its `cut_ms` or a 600 ms move, which one
snapshot can't show. `scene.switch_and_watch` is an action, so the `video` tool, whose
ops are all queries, stays `readOnlyHint`.

**Files that fail to load.** A source reads its file after its edit applies, so an
applied `source.create` or `source.set_settings` doesn't mean the file loaded, and an
agent that read only the batch result once carried on with a model that had failed.
So a call whose `source.create` or `source.set_settings` edits hold an asset reference
(`file_sources`) waits up to 3 s (`LOAD_WAIT`), re-reading `source.sizes` every 50 ms,
until each of those sources has an `error` or a size it didn't have before the call
(so a call that fixes a failed source doesn't settle on the old file's error; one that
swaps in a file of the same size waits the whole 3 s).
The result's `structuredContent` then gains `source_loads`: `{source_id, error}` for one
that failed (the engine's sentence: the file, what is wrong and what to do),
`{source_id, warning}` for one that loaded in part, and `{source_id, still_loading:
true}` for one with neither a size nor an error when the wait ran out; it is omitted
when every one loaded. It is not `isError`, since the edit did apply and retrying it
would change nothing. The instructions tell the agent to tell the user what failed and
not to carry on as if it loaded. A failure is logged at `warn` with the source's ID.
A web page's load isn't waited for (a `browser` source's `url` is no asset reference,
and a page takes as long as its server does): the instructions tell the agent that a
page that didn't load, or a video that stopped decoding, shows as its `error` in
`source.sizes` once it fails, and to read it a few seconds after pointing a source at a
page.
A call whose `filter.add` or `filter.set_settings` edits name a file (a LUT, a mask:
`filter_files`) waits the same way on `filter.assets` (protocol 0.205) until each file
is `loaded` or `failed`, and its result gains `filter_loads`: `{path, error}` for one
that failed and `{path, still_loading: true}` for one still loading when the wait ran
out; a file no filter reads after the call (the filter is gone) is left out, and an
engine that doesn't answer `filter.assets` skips the wait.

MCP asks for errors the model can correct (bad input, refused operations) to come back
as tool results with `isError`, and for problems with the request itself as JSON-RPC
errors. Engine errors keep their protocol shape, so an agent matches on the same `code`
whether it talks MCP or the WebSocket API. Notifications, including malformed ones, get
no reply.

### Session and identity

A `Server` owns one `Control` session, so every tool call acts as one client of the
engine: one undo history and one name in the audit log
([ADR-0013](../../docs/adr/0013-command-model.md)). `hello` is sent as soon as the MCP
client introduces itself: at `initialize` (handshake-based revisions) with
`clientInfo.name`, or at `server/discover` (2026-07-28) with the name in its `_meta`;
`jstream-mcp` if none. A transport such as `jstream-cli mcp` connects when it starts, and
`jstream-server` closes a connection that hasn't completed its handshake within its
handshake timeout ([jstream-server › Design](../jstream-server/README.md#design)), so the
session must open before the agent goes idle, not at its first tool call. If that
`hello` fails, or isn't answered within 3 s (well under that handshake timeout, so an
engine that accepted the connection and then hangs doesn't hold `initialize` until it
closes), the request still succeeds, and a client that skips both (a stateless
client going straight to `tools/call`) gets its `hello` before the next tool call that
needs the engine, which reports a failure. That `hello` has the same 3 s bound: if it
runs out, the call isn't sent and fails with `disconnected`, and the call after it sends
`hello` again (if the engine closed the connection meanwhile, that call reports a lost
connection, as below). Later names don't change the session.
`describe_api`, argument errors and `events` reads never call the engine
([Events](#design)).

After a call fails with a lost connection, the next call sends `hello` again on the same
`Control`. That never yields a new `client_id`, so it never splits the undo history
([ADR-0013](../../docs/adr/0013-command-model.md),
[ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)): the `Control` contract says a
second `hello` on an open session returns the same `client_id`, `InProcessControl` never
loses its connection, and `WsControl` never reconnects, so once its socket has closed
every `hello` fails with `Disconnected` too (tested in `jstream-server`, and end to end
through `jstream-cli mcp` in its `tests/mcp.rs`). The server then reports that the call
was not sent and that the MCP server must be restarted. The new session that gives is a
new client of the engine, with a new `client_id` and its own undo history, so edits
made through the old one can't be undone from it; the error says so. The contract
doesn't cover a `Control` that reconnects by itself (none exists): one that answered the
second `hello` with a new `client_id` would split the history without the agent
noticing, and this server doesn't check for that.

Authentication happens below this crate: the session the host passes in already holds
the control token ([ADR-0006](../../docs/adr/0006-mcp-full-access.md)). The stdio
transport is not a listener; the streamable-HTTP transport is, so `jstream-server` checks
the token and `Host`, and an `Origin` that is present, before a message reaches this
crate ([R-SEC-002](../../docs/RULES.md#R-SEC-002)).

### Events

The `events` tool exposes the engine's events
([ADR-0036](../../docs/adr/0036-mcp-events-polling-tool.md)). Just before its first
`hello`, the server subscribes once to `Control::events()`. A thread drains that
subscription into a buffer of the newest `BUFFER_CAPACITY` events (in `events.rs`),
numbering them from 1 (`seq`), and parks until the subscription wakes it, so neither
the buffer nor the `Control`'s own stream grows while the agent is idle. It keeps
`stats.tick` out of the buffer: about one a second, from a running pipeline or the
engine's idle heartbeat, would push
`state.changed` and `output.state_changed` out within minutes (ADR-0036,
Consequences). A tick carries running totals, so the feed keeps only the newest one,
outside the buffer, and every read returns it as `stats`; an agent still sees the drop
counts, as ADR-0006 requires, and since protocol 0.48 the engine's load. A tick takes no `seq`, so it leaves no gap and is not
counted in `dropped`. `meters.tick`, about ten a second while the mixer runs, is kept
the same way as `meters`: each one is a full reading of the levels. `live.changed`
arrives up to 30 times a second per gesture while someone drags, so it would push other
events out too. Each carries the newest values of what changed, so a newer one can stand
in for an older one of the same gesture: the feed merges the newer values over the older
event's, in place, when no read has returned that event yet, only `live.changed` events
follow it, and none of those sets a parameter the newer one sets. The merged event keeps
its `seq`, so the numbers stay contiguous, `dropped` stays exact, nothing a reader has
seen changes, and every value keeps its order. An unread drag holds one buffered event.
The events of the people-only nouns (`youtube.*`, `plugin.*`, `camera.*` and the
others in `PEOPLE_ONLY`) are dropped as they arrive and take no `seq`: YouTube, plugins
and a phone's camera are for people (ADR-0058 §3, ADR-0069, ADR-0283). A read drains
the subscription first, under the same lock, so it sees every event already delivered,
then returns at most `PAGE_SIZE` events after `after`:

| Field | Meaning |
|---|---|
| `events` | `{"seq", "event"}` pairs, oldest first; `event` is the protocol `Event` |
| `next` | the cursor to pass as `after`: the last `seq` returned, else `after` |
| `dropped` | events after `after` that the full buffer dropped before this read; not 0 means re-read the state |
| `more` | further events are buffered after `next` |
| `ended` | the subscription has ended with the session; no more events will come |
| `stats` | the newest `stats.tick`, kept outside the buffer; absent until the first tick |
| `meters` | the newest `meters.tick`, kept outside the buffer; absent until the first tick |

An `events.dropped` event among `events` is a different gap: over the WebSocket API,
`jstream-server` dropped events this session's connection had not read yet
([jstream-server › Design](../jstream-server/README.md#design)). The thread drains the
subscription as events arrive, so it is rare; either way, the agent re-reads the state.

A read sends no call to the engine. Only when nothing has opened the session yet (no
`initialize` or `server/discover`, or its `hello` failed) does it send `hello`, which
starts the subscription, so that first read holds at most what arrived since. Once the subscription exists it sends nothing, so after the session
is lost it still answers from the buffer. Every MCP client of one server reads the same
buffer, each with its own cursor (question 6). The tool returns at once; waiting for the
next event would hold up the in-order stdio loop. The tool's description states the
buffer and page sizes, so agents don't need this page.

### Async and transports

`Server::handle` is an `async fn` whose future is `Send` and awaits only the `Control`
futures and the hello wait's timer, which its own thread wakes, so any executor can run
it, and `jstream-server` can mount it inside axum.
`serve_stdio` needs none: it reads a line, drives that message's future on the calling
thread with a small `block_on` (park until woken, built on `std::task::Wake`), writes the
reply line and flushes. That works for any `Control` whose futures are woken by their
own machinery (channels from a reader task, a reactor on another thread), as the
WebSocket client's design has it
([jstream-control › Design](../jstream-control/README.md#design)). Messages are answered
one at a time, in order. Blank lines are skipped, a line that isn't UTF-8 gets a parse
error, and end of input ends the transport. Nothing else may write to the stdout it is
given.

Streamable HTTP is served by `jstream-server` at `/mcp` on the control port, behind the
same token, `Host` and `Origin` checks as the WebSocket API: it owns the HTTP stack and
feeds each request body to `Server::handle`, keeping one `Server` per MCP session
([jstream-server › Design](../jstream-server/README.md#design)). Requests to one
session may run concurrently there; each is answered on its own. stdio stays in the CLI
(`jstream-cli mcp`).

### Logging

The server logs through `tracing` ([R-RS-005](../../docs/RULES.md#R-RS-005)) and
installs no subscriber; the host decides where logs go. `jstream-cli mcp` installs none,
so nothing is logged there, and `tracing` never writes to the stdout that carries MCP.
Each `Server` has an `info` span `mcp_session`. Every request runs in a `debug` span
`mcp_request` under it with the JSON-RPC method, and a request answered with a JSON-RPC
error logs its code at `debug`. Each `tools/call` runs in an `info` span `tool_call`
with the tool's name, directly under `mcp_session` so it keeps its session when the
`debug` request span is off, and logs at `debug` whether it succeeded or, for a result with
`isError`, its error code. `initialize` (client name and settled revision) and the
engine session's `hello` (its `client_id`) log at `info`; a failed `hello` and a
connection lost during a call log at `warn`. Tool arguments and results are never
logged ([R-SEC-001](../../docs/RULES.md#R-SEC-001)).

### No MCP SDK

The server implements its JSON-RPC and MCP subset on `serde_json` instead of using the
official Rust SDK (`rmcp`):

- **Weight.** `rmcp` is actively maintained and already speaks 2026-07-28, but every
  build of it requires tokio (with its `rt`, `macros` and `time` features), `tokio-util`,
  `futures`, `tracing`, `indexmap` and `pin-project-lite`, and its default `server`
  feature adds `schemars` with `chrono`, `uuid` and proc-macro crates. That would force a
  runtime on every client of this crate. This crate needs only crates the workspace
  already has (`serde`, `serde_json`, `thiserror`, `tracing`) plus the two JStream
  crates.
- **Fit.** The SDK's main help is deriving tool schemas from Rust types with its macros.
  Here the tools are generated from the protocol's schema at runtime, so that help
  doesn't apply; the table-driven code is short.
- **Risk.** A hand-written subset can drift from the spec. It is small (four methods per
  era), every reply path is tested, and the MCP revisions it serves are named in the code
  (`MODERN_VERSION`, `LEGACY_VERSIONS`), so a new revision is a deliberate change.

<a id="open-questions"></a>
## Open questions
<!-- @section
-->

1. **Progressive discovery.** Partly done: the command unions nested in an op are
   stubs, and `describe_api` takes a definition or op `name` ([Design](#design)). Each
   group tool still carries its own ops' full schemas (`item` and `scene`, the largest,
   about 60 KB each). When the protocol grows, should group schemas shrink to the op
   names too?
2. **`disconnected`.** A lost engine connection is reported with an MCP-layer error code
   that the protocol doesn't define. Should the protocol define it, or should it be a
   JSON-RPC error instead?
3. **Events.** Settled by [ADR-0036](../../docs/adr/0036-mcp-events-polling-tool.md):
   the `events` polling tool with a server-local cursor and a bounded buffer that
   reports dropped events ([Design](#design)). MCP notifications may be added beside
   it once the server has an outgoing channel.
4. **Streamable HTTP.** Settled and built: `jstream-server` serves it at `/mcp` on the
   control port, behind the same checks, and stdio stays in the CLI
   ([Async and transports](#design)).
5. **Legacy support.** How long to keep the handshake-based era once clients move to
   2026-07-28.
6. **One session per server.** Every MCP client of one server shares an undo history.
   That fits stdio (one client per process). Over HTTP, `jstream-server` gives each
   `initialize` its own `Server`, so each handshake-era client has its own `Control`
   session; stateless 2026-07-28 requests carry no session, so they all share one.
   Whether those should be split by client identity (`clientInfo.name`) is open.
