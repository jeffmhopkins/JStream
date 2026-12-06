# jstream-ui

## Purpose

The web UI: one Rust app, built with Leptos, rendered client-side and compiled to WASM. The daemon serves it over
HTTP and the desktop app shows it in a Tauri webview, so both run the same page. It is a client like the CLI and the
MCP server: it holds a `dyn Control` from `jstream-control`, says `hello` as `jstream-ui`, and changes the engine only
through protocol calls. It must never link the engine ([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)), keep a secret
in the browser, or hold state that another client couldn't see: what the page shows follows from the engine's
events. Layer 3: it builds on `jstream-control` and `jstream-protocol`.

## Map

Each module's rustdoc says what it does in detail. Start at `lib.rs`.

**Shell and session**
- `lib.rs`: the crate root and the `App` re-export; `main.rs`: the `wasm32` entry point.
- `app.rs`: the connect form, then the shell (header over workspace) or a projector page; the event loop.
- `session.rs`: connecting, `hello`, the engine URL a page derives from where it was served.
- `store.rs`: `Studio`, the copy of the engine's state every panel reads, the selection, toasts and call helpers.
- `host.rs`: what the desktop app hands the page through `__JSTREAM_DESKTOP__`, and its own commands.
- `header.rs`: the header bar, its menus, the stats readout, Studio mode, Record and Go Live.
- `project.rs`: New, Open, Save and Save as, and the recent projects.
- `about.rs`: the Help menu's links and the About dialog; `updates.rs`: Help › Check for updates.
- `dock.rs`: the dock model (zones, tabbed groups, sizes, saved layouts), pure and serialised as JSON.
- `workspace.rs`: draws the dock around the canvas, with splitters, tabs and tab drags.
- `ui_scale.rs`: the page's scale; `ui_settings.rs`: the UI settings the engine's server keeps for every client.
- `projector.rs`: projector windows (program, a scene, a source, a multiview).
- `views.rs`: each preview view's counts, sent as `preview.report`.

**Shared pieces**
- `menu.rs`: the one right-click menu; `item_menu.rs`: the selected items' entries in it.
- `chrome.rs`: keeps the browser's own menu and text selection off the UI's chrome.
- `dialog.rs`: the modal dialog frame; `icons.rs`: the stroke icons.
- `clipboard.rs`: the page's own copy and paste of items, scenes, filters, boxes and crops.
- `screenshot.rs`: Screenshot (scene) and Screenshot (source).
- `browse.rs`: Browse… beside a path field, and where a picked file is stored.
- `hotkeys.rs`: runs bound key and wheel chords while the page has the focus, and their releases.
- `bindings.rs`: the model of keys, MIDI, data, audio and pilot triggers and the actions they run.
- `live_sources.rs`: what is arriving from JTunnel senders and MIDI inputs, for mapping it.
- `mapping_index.rs`: every mapping grouped by source; `automation.rs`: every driver that changes a scene by itself.
- `saved_fields.rs`: the test that every saved field has a place in the app that shows it.
- `object_poses.rs`: a 3D model's object poses; `texture_layers.rs`: its textures as layers.

**Settings dialog pages**
- `settings.rs`: the dialog and its pages.
- `video_settings.rs`: base resolution, frame rate and blending space.
- `rendering.rs`, `rendering_profiles.rs`: the 3D rendering switches and their profiles; `warm.rs`: Keep ready.
- `pairing.rs`, `device_asks.rs`: pairing devices; `agents.rs`: asking before a new agent connects.
- `jtunnel.rs`: receiving from JTunnel senders; `ptz_cameras.rs`, `ptz_controllers.rs`: PTZ heads and controllers.
- `plugins.rs`: WASM automation plugins; `clap_plugins.rs`: CLAP audio plugins.

**Canvas** (`canvas/`)
- `mod.rs`: the component; `model.rs`: what it edits and the calls it sends.
- `transform.rs`, `group.rs`, `crop.rs`, `snap.rs`: hit tests and the geometry a drag gives, pure.
- `camera.rs`, `gizmo.rs`, `fly.rs`, `live_aim.rs`, `drawn.rs`: 3D scenes, gizmos, fly mode and the camera's aim.
- `pilot.rs`: pilot mode from the canvas: the keys and mouse that walk, fly or drive a 3D scene.
- `live.rs`: a drag's live values on their way to the engine.
- `preview.rs`: which stream to ask for and what to do with each frame, pure; `screen.rs`: decoding and drawing.
- `monitor.rs`: a picture of program or one scene in a box of its own; `taps.rs`: other pictures on the channel.

**Panels** (`panels/`)
- `mod.rs`: the panel list.
- `scenes.rs`, `sources.rs`, `tree.rs`, `labels.rs`: the Scenes and Sources trees and what they share.
- `inspector.rs`, `motion.rs`, `keyframe_timing.rs`, `curve.rs`: the Inspector and its sections.
- `transform.rs`: the Arrange panel.
- `properties.rs`, `looks.rs`: the form generated from a kind's descriptor.
- `source_properties.rs`, `device_preview.rs`, `phone_camera.rs`: the source Properties dialog.
- `scene_properties.rs`, `camera_moves.rs`: the scene Properties dialog.
- `add_source.rs`, `confirm.rs`: Add source, and the confirmation before a delete.
- `filters.rs`, `filter_presets.rs`, `custom_shader.rs`, `shader_library.rs`: filters and custom shaders.
- `mixer.rs`, `mute_keys.rs`: the audio mixer.
- `outputs.rs`, `encoders.rs`, `stats.rs`, `codec_downloads.rs`: outputs, encoders and mixes, stream stats.
- `studio.rs`: Studio mode and the Transitions panel.
- `number.rs`, `gesture.rs`: the shared number field and a number drag's live gesture.
- `learn.rs`, `map_control.rs`, `mapping_mode.rs`, `map_target.rs`, `item_map.rs`,
  `camera_map.rs`: mapping a control onto a setting.
- `audio_read.rs`, `data_read.rs`: what an audio or data reader hears.
- `channels.rs`, `channel_path.rs`: the Channels panel.
- `mappings.rs`, `automation.rs`: the Mappings panel and its Automation tab.
- `sequence.rs`, `events.rs`, `lane_offers.rs`, `seq_edit.rs`, `seq_layout.rs`, `seq_zoom.rs`: the Sequence panel.
- `triggers.rs`: Settings › Keys & MIDI's components.
- `ptz.rs`: the PTZ panel; `agent.rs`: the Agent activity panel.
- `show/`: the Show panel's Edit and Run views, its model and edits, and the Inspector's Show page.

**Outside `src/`**
- `style.css`: every style; `index.html`: trunk's entry, which picks the debug profile and copies the assets.
- `fonts/`: IBM Plex, under the SIL OFL; `shaders/`: the shader library and its preview pictures.
- `build.rs`: the larger WASM stack; `Trunk.toml`: trunk's settings.
- `tests/e2e/`: the browser tests and their mock daemon ([README](tests/e2e/README.md)).

## Invariants

- **No engine.** The crate depends on `jstream-control` and `jstream-protocol`, never on the engine crates or
  `jstream-server` ([R-ARCH-002](../../docs/RULES.md#R-ARCH-002), [R-ARCH-003](../../docs/RULES.md#R-ARCH-003)),
  checked by `cargo xtask lint-deps`. That is why the e2e mock daemon is a crate of its own.
- **The copy follows the engine.** Panels never edit `Studio`'s copy of the state: they send edits, and the copy
  follows from the `state.changed` that comes back, so every client's change shows the same way. A gesture is one
  batch, so one undo step.
- **Secrets stay out of the browser** ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). The control token is held in
  memory only. The stream key field is read on save, wrapped in a `SecretString`, emptied and sent; it is never
  stored, logged or shown, and the engine never sends it back. Both fields sit outside any `<form>` and opt out of
  autocomplete, so no password manager offers to save them
  (`panels::outputs::tests::secret_fields_are_outside_forms_and_opt_out_of_autocomplete`).
- **No `style` attributes.** The hosts' Content-Security-Policy has no `'unsafe-inline'` for styles, so a style set
  at run time uses a Leptos `style:` binding, which goes through the CSSOM
  (`tests::views_set_no_inline_style_attributes`). In the browser tests a policy violation is a console error, which
  fails the test.
- **Nothing saved is hidden.** Every field a collection saves has a place in the app that shows it
  (`saved_fields::every_saved_field_has_a_place_in_the_app`).
- **Old builds keep working.** The Help menu's Getting started link points at `docs/GETTING-STARTED.md` on `main`,
  which shipped builds open, so that path stays (`about.rs`).

## Testing

```sh
cargo test -p jstream-ui                  # the logic, natively
cd crates/jstream-ui && trunk build       # the page, debug, into dist/
```

The crate is a workspace member, so `cargo clippy` and `cargo test` build it natively. Its logic is tested there,
much of it against `MockEngine`, and in the plain functions the components are built on; only the components need
a browser. Those are covered by the Playwright tests in [tests/e2e](tests/e2e/README.md), which CI's `ui-e2e` job
runs.

The page is built with [trunk](https://github.com/trunk-rs/trunk) for `wasm32-unknown-unknown`, a target
`rust-toolchain.toml` installs. `trunk build --release` is what the daemon and the desktop app ship, and
`trunk serve` rebuilds on change. trunk needs the `wasm-bindgen` CLI at the version `Cargo.lock` resolves; it uses
one on `PATH` or downloads it, and a release build also downloads `wasm-opt`. CI's `wasm` job builds the page this
way with both tools pinned and checked against SHA-256 sums, and runs clippy for `wasm32`.

`dist/` is not committed. It holds the page, its script and stylesheet with content hashes, `fonts/`,
`shader-previews/` and `icon.png`, copied from the desktop app's icon, so replacing that one file changes the
UI's mark, favicon and About dialog too. trunk's inline loader carries a `{{__TRUNK NONCE__}}` placeholder, which
the serving engine replaces with each response's Content-Security-Policy nonce.

Nothing here needs hardware. A page served by `trunk serve` is on a different port from the engine, so the engine
refuses its `Origin` unless it is configured as an extra origin.

## Pitfalls

- **The debug build must use `ui-dev`.** `index.html` picks the workspace's `ui-dev` profile
  (`data-cargo-profile-dev`): `dev` without debug info and with symbols stripped. With plain `dev`, the
  `_bg.wasm`'s name section makes it many times larger, over the server's size limit for a UI file, and every load
  gets a 500. A Leptos view's type spells out every element and closure inside it, so the mixer's strips, rows,
  meters and faders return `AnyView` to keep nested types out of their parents' names.
- **A 4 MiB stack.** An unoptimised build keeps each view's state in large frames, and mounting the studio after a
  connect ran past the linker's 1 MiB: `RuntimeError: memory access out of bounds`, and no header. `build.rs` sets
  the stack as a link argument, which survives the `RUSTFLAGS` CI sets.
- **Panics are silent.** The UI installs no panic hook, so a panic shows in the console only as
  `RuntimeError: unreachable`, with no message, and in a debug build with unnamed frames.
- **A failed connect says little.** A browser doesn't say why a WebSocket upgrade was refused, so a wrong token, a
  refused origin, an unreachable engine and a URL the page's policy blocks read the same.
- **One thread.** Everything in the page runs on one thread: the session is `Rc`-shared and `Control` needs no
  `Send` on `wasm32`. A background page in headless Chromium may get about one animation frame a second, which
  matters to anything that waits on frames.
