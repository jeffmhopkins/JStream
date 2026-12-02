<!-- @doc
id = "CRATE-jstream-ui"
title = "jstream-ui"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-ui

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-ui/src/**"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-ui"]
-->

The web UI: one Rust app, compiled to WASM, for both the desktop app and the browser
([ADR-0045](../../docs/adr/0045-leptos-web-ui.md)). It is built with Leptos and rendered
client-side. The daemon serves it over HTTP and the desktop app loads it in a Tauri
webview. It is a client like the CLI and the MCP server: it holds a `dyn Control` from
`jstream-control` and never links the engine
([R-ARCH-003](../../docs/RULES.md#R-ARCH-003)). Layer 3: it builds on `jstream-control`
(layer 2) and `jstream-protocol`.

Contents ([Design](#design) explains the choices):
- **App** (`app.rs`): `App`, the root component. It shows the connect form until a
  session is open, then the shell (the header over the workspace), or on a projector
  window's page the projector, and keeps the shared state current from the session's
  events. `SessionContext` gives components the open
  session.
- **Header** (`header.rs`): `Header`, the bar along the top: the brand, the File menu
  (headed by the open project's name, marked "unsaved" while it has unsaved changes:
  New project…, Open project…, Save project (Ctrl+S), Save project as…
  and Open recent, which ask Save, Don't save or Cancel first over unsaved changes, as
  closing the desktop app does, with a notice once for changes restored after a crash,
  `project.rs`, ADR-0299, Settings…, Video settings… and Plugins…, which open Settings on
  General, Video and Plugins, Connection details…, a small
  dialog of the engine's URL, protocol, client ID and revision, and Disconnect), the Edit menu (Undo, Redo), the View menu
  (show or hide each panel, and open the program or multiview projector), the Layout menu (saved layouts) and the
  Help menu (the project's pages, Check for updates, on in the desktop app only, and
  About), the stats
  readout (the program's frame rate, the frames the outputs dropped while they ran and the
  engine's CPU use), Studio mode (kept in the browser's storage), Record, and Go
  Live / End stream. `RecordButton`, `Dropped` and `Load` are its logic, tested natively.
- **Projects** (`project.rs`, [ADR-0121](../../docs/adr/0121-projects-open-new-and-save-as.md)):
  `OpenProject`, the open project and the recent ones from `collection.info`, which the
  header reads at start and again on `collection.file_changed`,
  `collection.unsaved_changed` and `events.dropped`, so a switch or save any client or
  agent makes shows at once; `None` while the engine has no
  collection file (`unsupported`). `ProjectDialog` is the New, Open and Save as dialog
  (C18): Open lists the recent projects other than the open one under a Recent eyebrow
  (one tab stop; a click, Space or Up and Down fill Location, a double-click or Enter opens it), then a Location row on the
  property grid, a path on the engine's machine, typed or picked with Browse… (`browse.rs`), sent as
  `collection.new`, `collection.open` or `collection.save_as`, with what an open or new
  stops as a one-line callout. `collection_folder` is the folder Browse… places `collection` assets under: the
  open project's, or the one the desktop app named at start. Its logic (names, suggested
  paths, the warning) is tested natively.
- **About** (`about.rs`): `About`, the About dialog (the app icon, the version and build
  the UI was built as, the engine's protocol, the licence and links, and each installed
  third-party codec, `codec_downloads::InstalledCodecs`), and `Link`, the
  project's pages on GitHub the Help menu and the dialog link to, all under the
  workspace's `repository`. Tested natively.
- **Video settings** (`video_settings.rs`): `VideoPage`, the Settings dialog's Video
  page (File › Video settings… opens it), sets the collection's base resolution (the canvas, from presets or typed) and its base frame
  rate, 30 or 60 fps, as OBS's Video settings do, and its blending space, Browser-style
  (sRGB) or Linear light (ADR-0126). Its `VideoDraft`, kept by the Settings window
  across its pages and following the collection until it is edited (`differs` from the
  settings it was read from), is saved by the window's Save, which sends only what changed, as one batch of
  `canvas.set_size`, `canvas.set_frame_rate` and `canvas.set_blending`, so it is one
  undo step. A new size also rescales every scene unless Scale existing scenes to fit
  is unchecked: `rescale` adds the placement and camera edits that keep each
  scene looking as it did, centred when the canvas changes shape, with the crops of boxes showing a scene mapped too; it is sent at the snapshot's revision, so a change from elsewhere since refuses it. Each
  output's video mix scales from that picture. Tested natively, the rescale through the
  mock engine with its undo.
- **Updates** (`updates.rs`): Help › Check for updates compares the version this UI was
  built as with GitHub's public releases list, pre-releases included, which the desktop
  app fetches for it. It says "You're up to date" or names the newer version and links
  its release page. The Settings dialog's General page holds the "Check for updates" toggle under Updates, off until the
  user turns it on; the desktop app's main window then checks once as the workspace
  opens and shows a dismissable notice only when a newer release exists. A failure is
  quiet there and reported by the menu. A page that isn't the desktop app says the
  check runs there. Nothing is downloaded. The comparison is tested natively.
- **Dock** (`dock.rs`): `Dock`, the model of which panel sits where: the `Zone`s
  around the canvas, four inner ones and each outer `Edge`'s bands, as many as are in
  use, each holding `Group`s of tabbed `PanelId`s, the zones' sizes,
  the saved layouts (`Layout`, with Editing, Live and Show built in; a stored dock
  that predates one gains it), and the Sequence panel's names column and row height
  (`SequenceSizes`, kept with the dock but in no layout; a stored dock without them
  starts them at their defaults). Every change goes
  through it (`place`, `close`, `toggle`, `click_tab`, `resize_zone`, `resize_between`,
  `save_as_new`, which takes the first "My layout N" no saved layout has, `apply`,
  `reset`), and it reads and writes itself as JSON. Tested
  natively.
- **Workspace** (`workspace.rs`): `Workspace`, which draws the dock around the canvas
  (in studio mode, the canvas beside the studio controls and the program monitor, or
  over them for a portrait canvas when that shows the pictures larger, `stacks`, tested
  natively, decided again whenever the stage row changes size, which a
  `ResizeObserver` follows; while a show runs in the Show panel's Run view, beside its
  Next monitor),
  with the splitters, dividers, tabs and close buttons (and the mixer's meter flip in
  its title bar), and drags a tab to dock it;
  `DockState`, the dock as context, which the header's menus change; and `restore`,
  the dock the browser kept.
- **Views** (`views.rs`): `ViewTally`, a view's running counts, `label`, and
  `report_every_second`, which sends them as `preview.report`
  ([Views report back](#views)). Tested natively.
- **Projectors** (`projector.rs`): `Projector`, the page a projector window shows (the
  program, one scene, one source alone or a multiview, filling the window), `Request`
  (what a projector page's query asks for, and its window name), `open`, `pop_out` (a
  scene's Pop out submenu) and `pop_out_source` (an object's), which open one, and `subscribe` and `multiview_scenes`, its logic, tested
  natively.
- **Host detection** (`host.rs`): `desktop()`, the engine URL and token the desktop
  app hands the page through the `__JSTREAM_DESKTOP__` global (its own, or its
  same-origin opener's for a projector window), if the page runs there,
  `desktop_vcam()`, what that global says about the virtual camera,
  `desktop_wheel_focus_only()`, whether the app hears wheel chords only while it has
  the focus (macOS without Accessibility, Wayland, or no hotkey listener), `on_macos()`,
  which picks the wording of a wheel chord's "focus only" note, `browse`,
  which calls the global's `browse` to open a native dialog, and `desktop_network()`
  and `allow_network`, which read and save the app's "Allow devices on my network",
  `desktop_announce()` and `set_announce`, which read and save its "Let devices find
  JStream on my network" (ADR-0233),
  and `desktop_jtunnel()` and `set_jtunnel`, which read and save its "Receive from
  JTunnel senders" as a `JtunnelSetting` of `JtunnelSender`s, each with its "Use this
  sender's state" and "Use this sender's MIDI" (its JSON tested natively), and `desktop_ptz()`
  and `set_ptz`, which read and save its "Accept a PTZ controller" as a `PtzSetting`,
  and `desktop_ptz_cameras()` and `set_ptz_cameras`, which read and save its "Control
  PTZ cameras" as a `PtzCameraSetting` of `PtzCameraEntry`s (ADR-0209).
  `set_desktop_zoom` asks the app to zoom its webview, through the global's `setZoom`,
  for the UI scale.
  `on_file_drop` hands any panel each step of a drag of files from the desktop over the
  app's window as a `FileDrop` (`Over`, `Drop` or `Leave`, the paths, and the pointer
  in CSS pixels; its JSON tested natively), read from the app's `jstream-desktop-drop`
  event, and registers nothing outside the app; `FileDrop::lands_on` (with
  `element_at`, `document.elementFromPoint`) says whether a drop is over a panel's own
  element.
- **UI scale** (`ui_scale.rs`): `UiScale`, the page's scale in percent (`STEPS`, 50 to
  150), which View › UI scale and Ctrl with `=`, `-` or `0` set (a chord the project
  binds as a hotkey is left to it), kept in the browser's storage per machine. In the
  desktop app the webview zooms; in a browser the root element gets CSS `zoom` and
  `--ui-scale`, the style sheet divides viewport units by it, and `css`, `rect`,
  `pointer` and `window_size` turn viewport pixels into the root's CSS pixels where menus,
  dialogs, the dock's zone handles, number drags and the canvas place things by the
  pointer. `pixel_ratio` is the device pixels per CSS pixel the canvas and the monitor
  size their streams by. Projectors aren't scaled. Its steps and keys are tested
  natively, its zoom in `ui-scale.spec.js`.
  `same_engine` says
  whether the open session is that app's own engine, and `own_engine` asks it of the
  session's `ConnectedEngine` (for Browse… and the canvas's full-resolution preview).
- **Browse** (`browse.rs`): the Browse… button beside a path field, and where a picked
  file is stored (`place_asset`, tested natively): under the collection folder as a
  `collection` path, otherwise `absolute`. App assets offer no button. With no desktop
  shell the button is not rendered; connected to another engine it is disabled.
- **Session** (`session.rs`): `Session` (the connection and the engine's `welcome`),
  `Session::connect` and `Session::open` (`hello` with the client name `jstream-ui`),
  and `engine_url_for_page`, the engine URL the connect form offers.
- **Store** (`store.rs`): `Studio`, the state the scene, sources and properties panels
  share: the collection as `state.get` last reported it (`Collection`, with its buses
  for the bus picker, its transition presets, its hotkey bindings, its value bindings, its scene folders and
  the master stage's chains, and `chains` to read any owner's; a keyframe scene's items
  are its parent's with its overrides applied (effects included), `shown_items`, and the children of the
  groups in its tree likewise, `keyframe_children`, which `item_in` and the selection
  count as its own, and `camera_of`, the camera a 3D scene is seen through, a
  keyframe's override or else its parent's), the program and preview
  scenes, whether studio mode is on (and `scene_click`, what a click on a scene sends
  in either mode, and `followed_scene`, the scene the canvas moves to when the preview
  scene changes in studio mode, or the program scene outside it), the `Selection`,
  each source's size (`Sizes`, from `source.sizes` and `source.size_changed`, and a
  3D model's depth, `SourceDepths`, its named objects, `SourceObjects`, and its named
  materials' textures, each with its map, `SourceTextures` (ADR-0300, ADR-0309), from the same,
  and each source that failed to load or loaded in part, `SourceProblems`, from their
  `error` and `warning`; a media file's `duration_ms` isn't
  kept, since nothing in the UI shows it yet;
  `Collection::source_size` adds a nested scene's, the canvas), whether the canvas is in
  crop mode (which a switch of scene leaves), the source kinds
  and the kind descriptors read so far, the collection's shows (`Collection::shows`,
  ADR-0210) and the running show as `studio.get` and `show.changed` report it, with when
  it was heard (`Studio::show`), the warm scenes and whether each is ready (`warm`, from
  `studio.get` and `studio.warm_changed`, ADR-0288), the last failed call, the toast's confirmation
  (`notify`, `notify_with` for one with buttons, `apply_noting`), and `keys_changed`, which the outputs panel bumps when a stream key
  is set or cleared. `enable_effect` sends `effect.enable` for a quarantined effect-pack
  kind and reads `kind.list` again, as a `gpu.device_lost` or `gpu.effect_slow` that
  quarantined kinds does. `kinds.changed` (0.107), from a CLAP scan or the effect packs,
  perhaps another client's, and `events.dropped` read it again too. Also the call helpers (`query`, `apply`, `list_kinds`, `plan_delete`),
  `plan_summary`, `reset_edits` (a keyframe's Reset) and `fresh_id`.
- **Hotkeys** (`hotkeys.rs`): `Hotkeys`, which runs every action bound to a pressed
  chord, in bind order (ADR-0208), while the page has the focus and no dialog or menu is
  open, and the chord of a key
  press, its label and the edits that bind a chord to an action (a scene's
  `scene.switch`, an item's `item.toggle`, `item.show` or `item.hide`;
  `Collection::chords_for` lists a row's chords), tested natively. A wheel chord
  (`Ctrl+WheelUp`, ADR-0112 §3) runs once per notch while the page has the focus:
  `WheelNotches` turns `WheelEvent` deltas into notches (120 pixels, 3 lines or a page
  each): an event of half a notch or more counts on its own, rounded, so Chromium's
  notch is one step whether it reports 120 pixels (Linux, at every devicePixelRatio,
  measured under Xvfb) or 100 (Windows), and smaller events, from a touchpad, add up
  (#1346 tracks the webviews not measured yet; `wheel-chords.spec.js` drives it in
  Chromium at a devicePixelRatio of 1 and 2),
  with Shift held reading the sideways delta browsers report then (`wheel_delta`). The
  window's non-passive wheel listener prevents the browser's own use of a bound chord,
  such as Ctrl+wheel zooming the page, only when the direction turned is bound. A hotkey
  row's Set key, for an action that takes steps, also binds the next turn of the wheel
  over it with a modifier held (`wheel_chord`; a bare turn still scrolls), and a Follow pointer filter's pane offers
  the default `Ctrl+WheelUp`/`Ctrl+WheelDown` zoom bindings while neither chord is bound
  (`default_zoom_edits`, ADR-0112 §4). The desktop
  app also hears wheel chords on X11 while a follow camera is live
  ([jstream-desktop › Design](../../apps/jstream-desktop/README.md#design)). In the desktop app,
  the Settings dialog's General page also holds the "Global hotkeys" toggle, kept as
  the UI setting `hotkeys.global` (`ui_settings::GLOBAL_HOTKEYS_KEY`, on unless it is
  `false`), which the desktop app reads to register the bound chords with the OS
  ([ADR-0112](../../docs/adr/0112-assignable-camera-zoom-bindings.md) §6). A chord it
  registers reaches JStream as a hotkey even while the page has the focus, so the page
  doesn't see that key press. Each of a chord's actions that has a release
  (`Action::on_release`: push to talk, push to mute, a channel held on or off,
  [ADR-0207](../../docs/adr/0207-mute-actions-and-held-triggers.md)) is kept in `Held`
  while down: its key-up sends the release, and blur or `pagehide` sends every held
  release, tested natively.
- **Keys and MIDI triggers** (`bindings.rs`, `panels/triggers.rs`,
  [ADR-0208](../../docs/adr/0208-several-actions-per-key-or-trigger.md)): `bindings.rs`
  is pure and tested natively. `When` is a key chord or a MIDI or live-data `Trigger`
  with its label
  and the edits that bind or unbind an action on it; `rows` lists every chord and
  trigger with the actions it runs, in order (`Collection::bindings` beside the
  hotkeys), `filtered` finds rows by their words and `describe` names an action in
  words. `Pick` is the action picker's list, each with the object it needs (`targets`)
  and the actions it makes: Go live and Record toggle every stream or recording output.
  The Shows picks run the show the action names or the one running (play from a
  bookmark, continue, pause, stop, back, skip), go to one show's bookmark, whose target
  is the show's and the bookmark's ids joined by a newline, or go to bookmark 1 to 8 by
  order (ADR-0210); the Overlays picks show, hide or toggle a scene over program.
  `add_edits` skips actions a row runs already and `in_use` says what a chord runs.
  `DataPreset` and `data_trigger` turn the data trigger form into a `Trigger::Data`
  (ADR-0202): a Bitwig scene selected or launched, a Mod rising to a level, or any key
  and field, checked as the engine checks it; `fires_when` sets when it fires, starting a
  level at 0 when the value held isn't a number, so the level field shows what is sent.
  `panels/triggers.rs` holds the components: `KeysAndMidi`, Settings › Keys & MIDI;
  `TriggerList`, the rows with a chip per action; `ActionPicker`, which adds an action
  to a `When`; `MidiTriggerForm`, a typed trigger or one Learn fills from the next pad
  played or control moved (`midi.last_notes`, `midi.last_controls`); and
  `DataTriggerForm`, a live-data trigger from a preset. Each is public so another panel
  can show the same list.
- **Menus, dialogs and icons**: `chrome.rs` (the browser's own right-click menu and text
  selection, kept to text fields and readable text), `menu.rs` (`ContextMenu`, the right-click menu, and
  `Menus`, the context that opens it with a list of `Entry`s, each with an optional
  check, colour swatch, hint or submenu), `item_menu.rs` (the
  selected items' entries, which the canvas and the sources list share, with the
  layer moves, canvas arrangements, reference ↔ clone switches, grouping and
  ungrouping they send, tested natively), `clipboard.rs` (copy and paste, KB-05: the
  page's own clipboard of items or a scene, and the batches Paste, Paste scene and
  Duplicate scene send; also the item menu's clipboards of one source's filters and one
  item's box and crop, and the edits their pastes send, tested natively),
  `screenshot.rs` (Screenshot (scene) and Screenshot (source), ADR-0096: a one-picture
  PNG preview stream on a tap of the canvas's channel, saved through a download link in
  a browser, and in the desktop app by the app itself, in Downloads, with a toast that
  says where and offers Open and Show in folder (`host::save_screenshot`,
  `host::open_saved`, [ADR-0163](../../docs/adr/0163-projects-and-screenshots-in-the-persons-folders.md));
  the request, the frame's outcome, the file's name and the saved toast are tested
  natively), `dialog.rs` (`Modal`,
  the modal dialog frame, and `DialogPlaces`, where the shell remembers each dialog's
  place for the page) and `icons.rs` (`Icon`, the prototype's stroke icons, plus
  the tool bars' own, a cube for the 3D model type and a key for the mute keys; the 3D model texture type
  takes the image icon).
  The item menu also has a Mute check for an audio source's item.
- **Panels** (`panels/`): the scene list (`scenes.rs`, with its folders: the rows each
  level shows and the edits a drop or the tool bar's arrows send are tested natively),
  the sources list (`sources.rs`), what those two share (`tree.rs`: the search box, the
  favourites and labels filter, the star, the tool bar and drag reordering, with the matching and the drop's index
  tested natively), labels (`labels.rs`: the chips, the tag button and its popover, the label manager
  and the `LabelManager` context that opens it in the Scenes or Sources panel, and each
  label's Actions view (ADR-0133: its keyframes with a one-batch preset change, and every
  hotkey and timeline with a check for the label),
  with the edits they send to a scene, a source, a hotkey or a timeline tested natively), the Inspector (`inspector.rs`: the selected item's box, fit, 3D, crop,
  blending, scene switches and hotkeys in the tabs `Tab` lists, and above its Transform
  tab the object of a 3D model picked in the Sources panel (`ObjectSection`, ADR-0268), with the stored tab and the
  arrow keys' steps tested natively, or the selected scene's objects, uses and transitions, in
  sections whose folds `Folds` remembers by title, and ahead of either the Show page
  while the Show panel's selection names something in the open show), the
  properties form the Properties dialog and a filter's settings draw (`properties.rs`, with a
  `looks` table in `looks.rs`, and a model's `object_poses` as the objects moved and a
  Reset all), the control button beside a live setting, a fader, a send,
  a mute or an item's visibility (the Inspector's hotkeys tab's Control row) (`learn.rs`, ADR-0178 and ADR-0183, whose control matching, learned binding and channel
  binding are tested natively), the Map control dialog and the Learn popover its menu
  opens (`map_control.rs`, with a mapping's ends, the sources it compares and a key's
  edits tested natively), mapping mode (`mapping_mode.rs`: `MappingMode` and
  `MappingBar`, with a drag's amount, the ends it writes and its label tested natively),
  the targets they write through (`map_target.rs`, with a target's mappings, edits and
  offset labels tested natively, and `item_map.rs`, the Inspector fields' mapper),
  what is arriving for them (`live_sources.rs`, outside `panels/`: `live_sources` and
  `Listening`, with a sender's Mods, what moved and a message's fields tested natively),
  the Channels panel (`channels.rs`: `Channels`, the channel
  search `ChannelSearch` the control button and the Sequence panel share, and the live
  values `live_values` reads, with channel IDs, the search and its order tested natively),
  the Mappings panel (`mappings.rs`: `Mappings`, its Mappings, Sources, Triggers and Automation tabs over
  `live_sources`, arming through the Shell's `MappingMode`, with a source's live value,
  what moved and a Mod's reader tested natively, over `mapping_index.rs`, every
  reader grouped by source with the edits that write one back, bypass it, name a Mod and
  list and remove what starts and stops a sequence, tested natively), its Automation tab
  and the Inspector's Automation section (`automation.rs`: `AutomationTab`, `DrivenBy`
  and each row's Edit, `open`, over the crate's `automation.rs`, every driver that changes
  a scene by itself with what it reaches, tested natively, and `saved_fields.rs`, the test
  that every saved field names where the app shows it),
  channel names read as paths (`channel_path.rs`: a name's parts, a setting's path that
  names a channel made for it, and the Sequence panel's lane groups, tested natively),
  the Sequence panel's grips and folds (`seq_layout.rs`: the names column's and the
  rows' `Grip`s over the dock's `SequenceSizes`, and `SeqFolds`, the folded lane groups
  kept in the browser's storage, stored form tested natively),
  the Sequence panel's zoom bar (`seq_zoom.rs`: the Show panel's `Viewport` over a
  sequence counted as one length, each time column's frame and the ruler's step tested
  natively),
  the Sequence panel (`sequence.rs`: `Sequence`, its lanes, points and triggers, with the
  point order, the lane's drawn path, each trigger's sentence, the loop button's steps and
  range and a menu line's trigger toggle tested natively; `lane_offers.rs`: the settings
  and switches Add lane offers and the switch lanes' bars, how one is added, dragged and
  written back as points, tested natively), its
  Events lane (`events.rs`: `Events`, with each event kind's objects, action and chip text
  (`action_text`, which the Show panel's cues use too),
  which cues it edits and how it finds one, tested natively), the Add source dialog (`add_source.rs`:
  `AddSource` and the `AddSourceDialog` context that opens it, with its type list and
  the edits it sends, tested natively), the Properties dialog (`source_properties.rs`:
  `SourceProperties` and the `PropertiesDialog` context that opens it, its live values
  (`live_patch`), and its live
  picture of a capture source in `device_preview.rs`, whose request and what it follows
  are tested natively), the scene
  Properties dialog (`scene_properties.rs`: `SceneProperties` and the `SceneDialog`
  context that opens it, with the edits OK sends and the hotkey chords tested
  natively, and its Follow pointer note and Camera motion in `camera_moves.rs`:
  `CameraMoves`, with the followable items, the Follow pointer note, adding a camera
  modifier and the MIDI, DAW data and Channel kinds it offers tested natively), the
  fields that say which live data a reader reads (`data_read.rs`: `DataReads`, shared by
  the channel card and Camera motion, with a JTunnel sender's Mod slots and their names
  tested natively), the audio fields beside them (`audio_read.rs`: `AudioReads`, what an
  `audio` input hears and follows, with its names and fields tested natively), the Filters
  panel and its dialogs (`filters.rs`: `Filters`, `Chains`, `PropertiesAndFilters`, the
  Properties dialogs' list and pane, and `FilterUndo`, what the Properties dialogs
  opened with, so their Cancel puts back each filter edit, `AddFilter`, `FilterSettings` (the Filters window) and the `FilterDialogs` context that opens
  them and holds the chain an FX button picked, with the catalogue (a scanned CLAP plugin's `clap/` kind under Plugins) and its groups' icons (`group_icon`), the row summaries,
  the choice of in place or dialog, each owner's chains, name and note (an item's
  own filters too, with their "Video" chain head and counts), the window's scope tabs (`window_scopes`), its picture (`shown_by`),
  its bar's steps (`stepped`), its undo keys (`history_key`) and the Properties
  dialogs' restore (`window_restore`, `restore_patch`) tested natively), the
  custom shader editor (`custom_shader.rs`: `ShaderEditor`, with the template, the
  `// @name` and `// @param` lines, the `effect.toml` they make (a source's too), the pack it opens,
  the line an error names and the WGSL colouring (`highlight`) tested natively), its
  shader library (`shader_library.rs`: `LibraryPanel`, the built-in `ENTRIES` and their
  categories, the person's own `library-*` packs and the `HearsPicker` of an audio shader,
  tested natively), the number
  field the panels share (`number.rs`: `NumberField`, with − and + on either side of its
  number, which can sit inline with a short caption before its box,
  and `AxisRow`, a row of such fields under one label, as the Inspector's Position, Size
  and Scale are, #1219), the custom curve editor the Inspector and the
  preset form share (`curve.rs`, a point's range, the drawing's path and its frame, which grows to take in
  an overshoot, tested natively),
  the keyframe timing fields (`keyframe_timing.rs`, the edit each change sends tested
  natively), the Inspector's Motion section (`motion.rs`: its
  pure list helpers, adding with a free ID, each kind's fields (a shake's envelope too)
  and switching kind, an audio row's fields, measure switch and what it hears, tested
  natively) and the delete confirmation they and the mixer share (`confirm.rs`); `outputs.rs`: `Outputs`, the outputs panel
  (the pipeline's health and Start all in its header, then a flat row for the program
  output and for each output with its state dot and words, Start or Stop, FX funnel and ⋯ menu, a
  failed one's reason as plain text (`failure_note`, protocol 0.217), and a
  running one's stats line; Duplicate; each output's settings dialog, which creates or
  edits a stream, recording, virtual camera or cast (its device picked from `cast.devices`) and its stream key, applies nothing until
  Save and follows another client's changes to untouched fields, whose drafts,
  edits, copies and Start all are tested natively; and the delete confirmation);
  `encoders.rs`: `Profiles`, its encoder profile and video mix list and editor, in the
  panel's Encoders & mixes dialog, whose drafts, edits and summaries are tested natively;
  `codec_downloads.rs`: the offer to download Cisco's OpenH264 there and in the encoder
  form, whose wording and when it shows are tested natively, and `InstalledCodecs`, the
  About dialog's list of the installed ones; and the calls and
  logic behind it and the header's Go Live, tested natively against `MockEngine`; and `mixer.rs`: `Mixer`, the
  audio mixer (the master card with its loudness and true peak, the channels folded
  under it with their meters, faders, dB fields, mutes and routing, the same as
  vertical strips, and the buses), with `mute_keys.rs` (`MuteKeys`, the key button
  after a channel's or bus's mute: the chords bound to its `source.mute` or `bus.mute`
  and Toggle, Push to talk and Push to mute keys to bind, ADR-0207, its listing of
  bound keys tested natively) and the mute's control button (`learn.rs`' `SWITCH`
  range, a `source_mute` or `bus_mute` value target),
  also tested natively against `MockEngine`; and `studio.rs`:
  `StudioMode`, the Transitions panel (the preset toolbar with its picker, + and ⋯
  menu of Rename, Duplicate, Set as default and Delete…, the picked preset's editor on
  the property grid, and each scene's overrides, over the studio-mode note), `StudioControls`, studio mode's Transition, Cut, preset and Swap between
  preview and program, and `StageLabel`, the label over each side ([Design](#design)),
  and the scene's Transition in and out submenus the menus share
  (`override_submenu`); and
  `transform.rs`: `Transform`, the Arrange panel (align, distribute and arrange the
  selected items; `PanelId::Transform`, titled Arrange); and `stats.rs`: `StreamStats`, the Stream stats panel (one output's
  pill, uptime, bitrate, dropped frames, health, two-minute bitrate chart with its
  hover readout, and details, from `stats.tick`'s `outputs`), whose figures, chart,
  hover and choice of output are tested natively.
- **Show** (`panels/show/`, [ADR-0210](../../docs/adr/0210-shows-a-run-order-with-bookmarks.md)):
  `Show`, the Show panel (`PanelId::Show`, in the bottom dock), and `ShowPanel`, its
  state, which the shell provides so the Inspector reads what it selected. It edits and
  runs the collection's shows: `model.rs` is what it draws (`ShowView`, its tracks,
  clips, bookmarks and loops, and `RunView`, where the runner is), `wire.rs` reads a
  `ShowInfo` and the running show into them and turns each `Command` into its action,
  `time.rs` is show time on screen (the clock's text, the ruler's ticks and the
  `Viewport`), `edit.rs` the Edit view (the timeline, its tools and menus, with
  `edit/geom.rs` for where things are drawn, `edit/gesture.rs` for what a drag does,
  `edit/zoom.rs` for the zoom bar and `edit/drops.rs` for scenes and files dropped on
  the tracks), `run.rs` the Run view, `edits.rs` each tool's change to a show,
  `drop.rs` what a dropped media file becomes, `prompter.rs` the Run view's notes as a
  teleprompter (its size, rate and where the text has rolled to, kept by the browser),
  `inspector.rs` the Inspector's Show page
  and `inspect_edits.rs` its fields' changes; `NextPane` and `next_monitor_shown` are
  the Next monitor beside the canvas. `ShowPanel::carry_source` lets the Sources panel and
  a mixer strip carry a source's audio onto the tracks. Every one of those but the components is a pure
  function tested natively, `drop.rs` against `MockEngine` too. It sends `show.set`
  (every edit, as one undo step) and `show.delete`, in a batch with `source.create`,
  `scene.create` and the folder and item edits a media drop needs, and the actions
  `show.play`, `show.pause`, `show.stop`, `show.continue`, `show.back`,
  `show.go_to`, `show.seek` and `show.arm`; it reads the shows from `state.get` and the running
  show from `studio.get`'s `show`, kept current by `show.changed`.
- **Settings** (`settings.rs`): `Settings`, the application settings dialog File ›
  Settings…, Video settings… and Plugins… open, with its pages (`SettingsPage`: General,
  Video, 3D rendering, Audio, JTunnel, Keys & MIDI, Plugins, Devices)
  listed on the left, and `SettingsDialog`, the shell's context that opens it on a page.
  The window keeps the Video page's draft, and its footer reads Cancel and Save while
  Video is shown or holds a change, and Close otherwise: every other page applies each
  change at once.
- **Warm scenes** (`warm.rs`, ADR-0117 §7): `WarmScenesSetting`, the General page's
  "Keep ready" choice, under Performance, from "Only the Preview scene" to `MAX_WARM_SCENES` scenes. It
  reads the budget with `studio.get` each time the page opens and sets it with
  `studio.set_warm`, putting the old choice back with an error if the engine refuses;
  it hides for an engine that reports no budget. Beside it, "Memory limit"
  ([ADR-0150](../../docs/adr/0150-the-warm-scenes-gpu-byte-budget.md)) offers No limit
  and 512 MB to 16 GB, and the engine's own value when it is none of those; it sends
  `studio.set_warm` with the count and `gpu_mib`, and hides for an engine older than
  0.117, which reports no `warm_gpu_mib`. Setting the count alone leaves `gpu_mib` out,
  so the limit holds. `budget`, `read`, `set_budget`, `choice_label` and `gpu_label`
  are tested natively.
- **3D rendering** (`rendering.rs`,
  [ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)
  decisions 1, 3 and 4): `RenderingSettings`, the 3D rendering page, led by a Profile
  section (`rendering_profiles.rs`, below), then one toggle per
  `Switch` (Shadows, Ambient occlusion, Volumetric fog, Floor reflections, Reflection
  probes, Screen-space reflections) in a property grid under Effects, each with one help
  line and an (i), then a Probe resolution select (Up to 128, 256 or 512 px,
  `max_probe_resolution`, sent with `probe_cap`) and a Reflection quality select (Low,
  Medium or High: 16, 32 or 64 steps, `screen_space_steps`, sent with
  `reflection_steps`), a 3D model resolution select (Automatic or Fixed, with a
  percentage field from 50 to 100 in steps of 1 beside Fixed, `model_resolution`, sent
  with `model_resolution`; choosing Fixed starts it at 100,
  [ADR-0197](../../docs/adr/0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md))
  and a Lowest automatic resolution field (50 to 100 in steps of 1, disabled while the
  size is fixed, `min_model_resolution`, sent with `min_model_resolution`), and a 3D
  anti-aliasing select (Off, 2x, 4x or 8x multisampling, `model_antialiasing`, sent with
  `model_antialiasing`, [ADR-0242](../../docs/adr/0242-3d-models-are-drawn-multisampled.md)), and a 3D
  edge smoothing select (Off, FXAA or Temporal (TAA), `model_post_antialiasing`, sent with
  `model_post_antialiasing`, [ADR-0265](../../docs/adr/0265-post-process-anti-aliasing-of-3d-models.md),
  [ADR-0284](../../docs/adr/0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)) and a Temporal history select (Least ghosting 70%, Responsive 80%, Balanced 90% or Smoothest
  95%, `history_label`,
  disabled unless the smoothing is Temporal, sent with `model_temporal_history`), then
  a "Texture memory" group with a Compact textures toggle (since 0.212,
  `compact_textures`, sent with `compact_textures`,
  [ADR-0270](../../docs/adr/0270-frame-textures-are-held-compact.md),
  `compact_textures_turn_off_and_on`), then
  a "3D model limits" group: a Compress model textures toggle (since 0.211,
  `model_compress_textures`, sent with `compress_textures`,
  [ADR-0269](../../docs/adr/0269-model-textures-are-compressed-as-they-load.md),
  `compressing_model_textures_turns_off_and_on`), then four selects (`Limit`, since 0.207): Model memory (256 MB
  to 8 GB, `model_max_mib`), Model triangles (500 thousand to 20 million,
  `model_max_triangles`), Model textures (32 to 512, `model_max_textures`) and Model
  texture size (2048 to 16384 px, `model_max_texture_side`), each sent with
  `Limit::change` (`a_model_limit_is_set_to_one_of_its_choices`). A typed
  percentage is rounded and held to `MODEL_RESOLUTION_RANGE` (`typed_percent`). It reads the switches with
  `studio.get` each time the page opens and sends `studio.set_rendering` naming only the
  switch changed, putting back only that switch with an error if the engine refuses; an
  engine that reports no `rendering` (older than 0.147) gets a line saying it has none.
  `read`, `set`, each `Switch`'s change, the probe cap, the reflection steps and the model resolution are
  tested natively.
- **3D rendering profiles** (`rendering_profiles.rs`): `ProfileRow`, the 3D rendering
  page's Profile dropdown, which applies a profile's settings as one
  `studio.set_rendering` (reading the engine's back if it refuses), with Modified shown
  while a setting the profile names differs from the engine's, and Save, Revert, Save
  as new…, Rename… and Delete (which asks first and leaves the settings as they are).
  `built_ins` are Low, Medium (`RenderFeatures::DEFAULT`, so a new install shows
  Medium) and High; they can't be saved over, renamed or deleted, and they leave the
  texture memory and 3D model limits out, since those decide whether a model loads
  rather than how it looks. A saved profile names every setting (`capture`). Names are
  trimmed, at most `MAX_NAME` characters and unique ignoring case; a new one starts as
  "My profile N". The person's own `Profiles` are a UI setting kept under
  `PROFILES_KEY` (`rendering.profiles`,
  [ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)) as version 1, or in the
  browser's storage when no server is in front; a value of another version is left
  alone and the page then offers the built-ins only. Each `Edit` (save as new, save,
  rename, delete) is made by `Profiles::rebase` on the profiles read again just before
  the write, not on the page's copy, so two clients editing at once keep each other's
  profiles, and an edit the kept profiles no longer allow (a name taken since, a profile
  deleted since) is refused with them shown instead. Which profile is chosen is each
  browser's own, kept in its storage, so choosing one on another client changes nothing
  here. The dropdown shows the profile this browser last chose, or else the first that
  matches the engine's settings, or Custom. The
  profiles' logic is tested natively, and the page in `rendering-profiles.spec.js`.
- **Audio plugins** (`clap_plugins.rs`): `ClapPlugins`, the Audio plugins section of
  the Settings dialog's Audio page: the CLAP scan's folders, the effects found and the files that failed
  (`plugin.clap_scan`), and Rescan (`plugin.clap_rescan`, then `kind.list` again), with
  its `summary`, `install_folder` and `sentence` (the engine's reason as a sentence),
  tested natively. Add filter (`panels/filters.rs`)
  links to it from an audio chain's empty Plugins group.
- **Pairing** (`pairing.rs`): `Pairing`, the Paired devices section on the Settings
  dialog's Devices page, which says no device can pair unless the server pairs devices
  (list and revoke devices, and Pair a device…, whose `PairDialog` shows the code), `NetworkAccessSetting`, the desktop app's "Allow devices on my
  network" switch above it with "Let devices find JStream on my network" under it, and the calls behind them, tested natively against `MockEngine` and a
  stub that answers them as the server does.
- **Phone camera** (`panels/phone_camera.rs`,
  [ADR-0283](../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)):
  `PhoneCamera`, Connect a phone in a Phone camera source's Properties. It opens a
  pairing code and draws a QR code (the `qrcode` crate's modules, as SVG) of the
  pairing page going next to the source's camera page, with the code in the fragment
  (`pairing_link`), the certificate's fingerprint, the code's countdown, and the
  source's own link on each address (`camera_links`), which a paired phone keeps as a
  bookmark. With no network access it says to turn on Allow devices on my network. The
  link and QR building are tested natively.
- **JTunnel** (`jtunnel.rs`): `JtunnelPage`, the Settings dialog's JTunnel page, and on
  it `JtunnelSettingView`, the desktop app's "Receive from
  JTunnel senders" switch with the connection under it, accepted senders (each with its "Use this sender's state"
  and "Use this sender's MIDI" checkboxes, and the live one with whether its audio is arriving) and the senders heard on the network
  (`heard`, `jtunnel.senders`), then the receiver's statistics (`network`, `profile.get`'s
  `network` block read every two seconds, kept as two `Readings`; `arrival`, whether a
  sender's audio is arriving; `input_rows` and `receiver_rows`, the counts as the page
  lists them), and `JtunnelLink`, the Devices page's row that opens the JTunnel page. Also `with_sender`, the add row's
  check, `with_heard` (accept a heard sender, or move an accepted one to the address it
  is heard at), `with_live` and `JtunnelSetting::live_name` (the one live sender,
  [ADR-0221](../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)), and `accepts`, whether a heard sender is on the list, tested natively. The
  store's `jtunnel_changed` counts `jtunnel.senders_changed`. `bound_input` is the
  input a learned reader names: none for an accepted JTunnel sender, so Learn, the Map
  dialog (whose JTunnel and Other data readers name no sender) and a channel's Learn
  MIDI bind what follows the live sender, and a MIDI port's own name.
- **PTZ cameras** (`ptz_cameras.rs`, [ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md)
  decision 1): `PtzCameraSettingView`, the desktop app's "Control PTZ cameras" switch and
  camera list on the Devices page, with Edit filling the form for Save camera, saved
  through `host::set_ptz_cameras` and applied by the app at once; `current`, the setting
  last saved in this window or else the app's at start; and `with_camera`, the form's
  check, tested natively.
- **PTZ panel** (`panels/ptz.rs`, ADR-0146, ADR-0209): `Ptz`, the "PTZ cameras" dock panel
  (`PanelId::Ptz`, on the right from the View menu). It reads `ptz.list` every 500 ms while
  shown and controls the picked camera: a pad of arrows that drive while held
  (`ptz.drive`, stopped on release, on leaving, on the focus leaving the pad or the window, and on cleanup, to the camera driven), Home, Wide and Tele, focus
  modes with Near and Far, one Speed (`drive_speeds`, `zoom_speed`), the pose as number
  fields that aim (`aim_pose`) each with `learn::Learn` on a `ValueTarget::PtzAxis`
  (`mapping_range`), presets 1 to 16 and a field with Save arming a store, a preset menu
  (recall, save, name, key, scene shot), names kept in the UI settings under
  `ptz.preset_names` (`preset_name`, `with_preset_name`), and the selected scene's shot
  (`shots_with`, `shot_label`, `scene.set_ptz_shots`). The pure helpers are tested
  natively.
- **PTZ controllers** (`ptz_controllers.rs`): `PtzControllerSettingView`, the desktop
  app's "Accept a PTZ controller" switch, endpoints and allowed controllers on the
  Devices page, and `with_endpoint`, `with_allowed` and `target_label`, the add rows'
  checks and how a target reads, tested natively with the setting's JSON.
- **Device asks** (`device_asks.rs`,
  [ADR-0235](../../docs/adr/0235-pair-a-device-by-approving-it-on-the-host.md)):
  `DevicePrompt`, the "\<name\> wants to connect" dialog the shell draws while a device on
  the network asks to pair (Deny, Allow, answered with `pairing.answer`), on
  `pairing.asked` and gone on `pairing.ask_ended`, with the address it asked from. Closing
  it leaves the device waiting and shows the next ask; a page opened during an ask
  doesn't show it. Like `AgentPrompt`, it holds no session of its own.
- **Agents** (`agents.rs`, [ADR-0131](../../docs/adr/0131-ask-before-a-new-agent-connects.md)):
  `AgentPrompt`, the "Agent wants to connect" dialog the shell draws while the server
  holds a new agent's hello (Deny, Allow once, Always allow), on
  `agent.approval_requested` and gone on `agent.approval_resolved`. Closing it leaves
  the agent waiting and shows the next request in the queue. It holds no session of its
  own, so Disconnect still closes the socket;
  `AskAgentsSetting`, the General page's "Ask before connecting" toggle (the UI
  setting `agents.ask`); and `ApprovedAgents`, the Devices page's list of always-allowed
  agents with Remove. Each shows only where the server asks (`agent.approved`'s
  `asking`, answered `unsupported` elsewhere). The calls behind them and the texts are
  tested natively; the flow end to end in `tests/e2e/specs/agents.spec.js`.
- **Plugins** (`plugins.rs`): `Plugins`, the WASM automation plugins section on the
  Settings dialog's Plugins page, with its install, grant and remove dialogs (drawn over it at the
  page's top level), the calls behind
  them, and `GrantForm`, `ListGate` (no `plugin.list` while the grant dialog is open,
  and no grant while a list is on its way), `suggested_id`, `not_granted` and the row
  texts, tested natively, the section's re-reads (on `plugin.uninstalled` too), grants
  and remove dialog against a fake engine that notes each list, or fails one.
- **Object poses** (`object_poses.rs`, [ADR-0268](../../docs/adr/0268-a-models-objects-move-and-turn-on-their-own.md)):
  a `model` source's `object_poses` setting as the Inspector and the canvas's gizmo edit
  one object of it: `Pose` (an offset in the model's pixels and degrees about the
  object's centre, `Pose::with` keeping a field within the protocol's bounds and an
  angle within ±180°, `Pose::place` drawing a point of the object as the engine does),
  `pose_of`, `with_pose`, which drops an object at rest, and `edit`, the
  `source.set_settings` that sets one object, all tested natively.
- **Texture layers** (`texture_layers.rs`, [ADR-0300](../../docs/adr/0300-a-models-textures-are-layers-of-their-own.md)):
  a model's material textures as layers, the base colour's and (ADR-0309) the emissive
  and normal maps: `layer_scene`, the scene a scene source in the model's texture slot
  on a material and map shows; `free_slot`, its first texture slot that holds no
  source; and `layer_edits`, the batch that makes a texture's layer scene (the scene, a
  `model_texture` source of the model's file, material and map stretched over its
  canvas, a scene source of it, and the slot set to that source on the material and
  map), all tested natively against the mock engine.
- **Canvas** (`canvas/`): the canvas editor. It draws the selected scene's item boxes
  over that scene's live picture (the program mix while it is on program), edits their geometry with the pointer and the keyboard, and undoes and
  redoes ([Canvas](#canvas)); `Monitor` (`monitor.rs`), a monitor of the program mix
  or any scene, moving or one still picture: `ProgramMonitor`, the live program beside
  it in studio mode, and the Show panel's Next monitor.
- **Entry point** (`main.rs`): `start()`, which mounts `App` on the page's `<body>`;
  `index.html`, `style.css` and `Trunk.toml` are the page trunk builds around it
  ([Build](#build)), and `fonts/` holds the bundled IBM Plex files with their licence,
  `OFL.txt` ([ADR-0077](../../docs/adr/0077-bundle-ibm-plex-fonts.md)).

<a id="design"></a>
## Design
<!-- @section
covers = ["crates/jstream-ui/src/**", "crates/jstream-ui/style.css"]
depends_on = ["docs/adr/0045-leptos-web-ui.md", "crates/jstream-control/README.md#design"]
-->

- **Connecting.** The connect form asks for the engine URL and the control token. The
  URL defaults to the page's own host with the API path (`ws://` for an `http:` page,
  `wss://` for an `https:` one), because the daemon serves the UI from the port the API
  is on. The token stays in memory: the page never stores it or writes it to the
  console, and the field is a password field. It may be left empty when the daemon
  served the page behind HTTP Basic with the token as the password: the browser's
  cached Basic credentials then carry the token on the upgrade, and no token
  subprotocol is sent. It may also be left empty in a browser that paired on the
  server's `/pair` page, which holds its device token in a cookie the browser sends on
  the upgrade ([ADR-0047](../../docs/adr/0047-browser-pairing-page-and-device-cookie.md),
  [jstream-server › Design](../jstream-server/README.md#design)); that page is the
  server's, not the UI's. In the desktop app the form is skipped: the
  app defines `window.__JSTREAM_DESKTOP__` (`url`, `token`, `vcam`, `collection`,
  `network`, `networkOpen`, `announce`, `wheelFocusOnly`, `browse`, `allowNetwork`,
  `setAnnounce`, `jtunnel`,
  `setJtunnel`, `ptz`, `setPtz`, `ptzCameras`, `setPtzCameras` and `answerClose`) before
  the page loads, and `App` connects to that engine at once (`host.rs`). When the main
  window closes with unsaved changes, the app dispatches `jstream-desktop-close` on the
  page instead (ADR-0299); the header asks Save, Don't save or Cancel and answers with
  `answerClose` (`host::on_close_requested`, `host::answer_close`). A projector window lacking the
  global (WebView2 doesn't run the app's script in a window handed to its opener) reads
  its same-origin opener's instead. That connection carries the
  token in the subprotocol, which `jstream-server` accepts
  ([jstream-server › Design](../jstream-server/README.md#design)). After a disconnect the form
  shows, without the token; reloading the page connects again. A failed connect shows the transport's reason;
  a browser doesn't say why an upgrade was refused, so a wrong token, a refused origin,
  an unreachable engine and a URL the page's policy blocks read the same.
- **The session.** `Session::connect` opens `jstream-control`'s `WsControl` and says
  `hello`. The open session is provided as Leptos context (`SessionContext`), so a
  panel calls the engine with `session.control.call(…)` and never sees the socket. The
  session is `Rc`-shared: everything in the page runs on one thread, and on `wasm32`
  `Control` needs no `Send`.
- **Events and the shared state.** One task reads the session's event stream. It keeps
  the header's revision current and hands each event to `Studio`, which re-reads
  the state with `state.get` after a `state.changed` newer than its copy (or after
  `events.dropped`), and follows `studio.changed` for the program and preview scenes.
  JStream has no privacy screen
  ([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md) §4), so the
  UI sends no `privacy.*` call. It reads the
  sources' sizes with `source.sizes` after its first read and after `events.dropped`,
  and follows `source.size_changed` between them. Reads coalesce:
  while one `state.get` is in flight, any number of further changes cost one more read.
  Panels never edit the copy: they send edits and the copy follows from the
  `state.changed` that comes back, so every client's change shows the same way. When
  the stream ends (the engine closed the connection) the UI goes back to the connect
  form with the reason. The loop reads the session from the context per event and
  holds no handle of its own, so Disconnecting drops the last one, which closes the
  socket.
- **Selection.** `Selection` is the scene being edited (shown by the sources list) and
  the items selected in it: a primary item (shown in the Inspector) and any
  others the canvas selected with it. A new session reads the program scene
  before the state, so it starts on the scene on program, or in studio mode on the
  preview scene, which it then follows (`followed_scene`). Outside studio mode the
  canvas stands for program, so it follows every new program scene, whatever switched
  it (a click, a hotkey, a trigger, a sequence or another client), and turning studio mode
  off shows the program scene. It is fixed up after every
  change: a
  deleted scene falls back to the program scene, then the first listed scene, and an
  item that left the scene is dropped, the next selected one becoming primary. The
  canvas edits the same scene and selects the same items, so a click on a box selects
  its row and opens its properties, and every selected item's row is highlighted.
- **Scenes and sources.** The Scenes and Sources panels are the prototype's
  trees (spec-panels.md 1 and 2; the prototype calls the second Scene objects), each
  with OBS's tool bar under its rows (`tree.rs`'s `ToolBar`: add, remove, properties,
  filters, one step up and one down), which stays at the panel's foot while the rows
  scroll. A `browser` source whose page is granted the page API has an "API" badge on
  its Sources row, whose tooltip names what it is granted (`page_api_grant`, ADR-0124).
  The scene list shows each
  folder level's folders in folder order, then its scenes in display order (ADR-0064),
  indented by depth, with a caret that folds a folder, and leaves out groups (ADR-0024).
  Under a scene come its own folders (ADR-0222), then its unfiled keyframe scenes, then
  its unfiled sequences; a keyframe, a sequence or such a folder drags, and moves with
  "Move to folder", only among the rows under its scene (`space_of`), as
  `scene.set_folder`, `timeline.set` with the sequence's `folder`, or `folder.set_parent`. It marks the program scene
  "program". A click selects a scene and puts it on program (`scene.switch`, naming no
  preset, so the engine resolves the transition); in studio mode it goes on preview
  instead (`studio.set_preview`), and a hover button puts it on program. A mouse picks
  on the press, as OBS does, so the switch doesn't wait for the button's release (a
  click is about a tenth of a second), and a drag that reorders the scenes picks the
  dragged one (program, or preview in studio mode) as it starts, as in OBS; a press with
  Shift, Ctrl or Meta (on macOS a Ctrl+click opens the row menu), a touch and a pen pick
  on the click, the last two since their press may start a scroll. The action is queued before the selection
  changes, so the request leaves before the panels redraw, and a `scene.switch` shows
  its scene on program at once (`Studio::act`), before `studio.changed` confirms it, so
  the badge moves on the press and the canvas keeps its program stream; a refused
  switch reads `studio.get` back. The pick is
  sent even for a scene already there, which the engine ignores, so a stale copy of
  program or preview never drops one; and outside studio mode the double click that
  opens a scene's Properties puts it on program first, as in OBS. Studio mode is the
  page's own, since the engine has no such switch: the header's button turns it on and
  off, and the browser keeps it (`jstream.studio-mode`). A
  scene's keyframe scenes (ADR-0024 §2) nest under it, one level in, with the diamond,
  folded away by its caret, and stay there: they drag only among the rows under their
  scene, into and out of its own folders (ADR-0222). A keyframe scene has no items of its
  own; it shows its parent's at its overrides, so selecting one lists and draws those,
  and its eye, the canvas, the Inspector's placement fields and the item menu's
  placement choices send placement edits addressed to it, which write its overrides
  (ADR-0049). The children of the groups in its tree (through groups only) list at its
  overrides too: their eye writes its override, a click selects one in the keyframe,
  where the Inspector's placement fields write its override, and its row's item menu
  is the keyframe's, so its placement choices (Center, Fit, Stretch, Reset rotation and
  Clear crop, which `crop::clear` finds through `keyframe_child`) write the override and
  what is off below is off for it too, with Crop, since the canvas draws no box for it
  (#846, protocol 0.55); a plain nested scene's items still open their own scene. Every
  Arrange panel button but Clear crop works on the canvas's boxes, so it leaves such
  a child as it is. What would change the parent's items (Del, dragging rows, Add source,
  New group, layer order, the duplicates, Remove, the blend mode, the reference or clone
  switch) is off there. The
  sources list shows the selected scene's items with the top of the stack first, each
  with its source's type icon, in italics when the source is placed in another scene
  too, the chips of its source's labels, an eye that shows or hides it, and a tag
  button whose popover, under the row, puts labels on the source or takes them off
  (`source.set_meta`). A scene's row has the chips of its own labels and the same tag
  button (`scene.set_meta`; scenes carry labels,
  [ADR-0078](../../docs/adr/0078-scenes-carry-labels.md)). A nested scene's row has a caret that shows
  its items under it, nested ones too; a click on one of them selects it in its own
  scene, which the list then shows, since the engine draws a nested scene as one item.
  There a button before the caption, or Backspace on a row, goes back up (`holder`: the
  scene the panel came down from, kept on `step_trail`'s trail, or the first that nests
  it), selecting the nesting row.
  A 3D model whose file has two or more named objects (`source.sizes`'s `objects`,
  `SourceObjects`) has a caret that lists them under its row; hovering one draws its
  3D bounding box on the canvas, and a click picks it (`Studio::select_object`, held in
  `selected_object` and read by `picked_object` while the model's item is the only one
  selected): its row is highlighted, the Inspector shows its pose, and the canvas its
  posed box and gizmo (OB-12, ADR-0268). Selecting items drops the pick.
  A 3D model whose file has named materials with a base-colour texture
  (`source.sizes`'s `textures`, `SourceTextures`) lists them under its row too, after
  its objects (OB-15, ADR-0300), and their emissive and normal maps as rows of their own
  (“hull · emissive”, “hull · normal map”, ADR-0309). A click opens the scene that
  layers that texture, the one a scene source in the model's texture slot on that
  material and map shows (`texture_layers::layer_scene`); the first click makes it in
  one batch (`texture_layers::layer_edits`): a scene with a `model_texture` source of
  the file's texture stretched over its canvas, a scene source of it, and that source
  in the model's first free slot (`free_slot`) on the material and map. The row is disabled when no
  slot is free or the model has no file.
  A source whose file failed to load has a "Failed" badge on its row, and one that
  loaded in part a "Partial" one, with the engine's sentence as the tip (OB-14); the
  Inspector, under its header, and the Properties dialog, above the form, show the same
  sentence in a callout (`inspector::SourceProblemNote`, IN-14).
  A filter whose file failed to load (`filter.assets`, kept current by
  `filter.assets_changed` in `Studio::filter_assets`, protocol 0.205) has a "File
  failed" badge on its row in the Filters panel, with the engine's sentence as the tip
  (`filters::failed_file`); it passes its input through until its file changes.
  A scene that one of the object's filters uses (a scene mask, or another kind's scene
  setting, on its source's chain or its own effects) is a child row under it with a role
  badge (OB-05); under a plain object they start open, under a nested scene they open
  with its row, the object's caret folds them, and a click selects the
  scene. Each panel has a search box and a filter for
  favourites (the star, `scene.set_meta` or `source.set_meta`), applied in the page; each
  filter also keeps the rows carrying any checked label, and its "Edit labels…" opens
  the label manager over that panel's rows, which renames, recolours, gives icons to,
  adds (`label.create`) and deletes labels; a delete takes the label off every source,
  scene, hotkey and timeline that carries it in the same batch; and opens each label's
  Actions view, which lists the keyframes carrying it and sets the move preset of the
  ticked ones in one batch (`scene.set_transitions`, one undo step), and puts the label on
  any hotkey (`hotkey.set_labels`) or timeline (`timeline.set`) or takes it off
  ([ADR-0133](../../docs/adr/0133-labels-on-hotkeys-and-timelines.md));
  rows drag before or after each other (`scene.reorder`, `folder.reorder`,
  `item.reorder`, counted in the whole list so a hidden row doesn't shift the index) with
  pointer events, but not while a filter is on, and a drop on a folder row's middle half
  moves the row into it (`scene.set_folder`, `folder.set_parent`); one on a nested
  scene's row, or beside one of its items, moves the item into that scene (`item.move`).
  A search keeps the folders and nested scenes that hold a match, open. F2 renames a row in place and Del deletes a scene or a folder (through its
  plan, or at once for an empty folder) or removes an item; a double click on a scene or
  an item opens its Properties dialog (on a keyframe it renames it). New scenes, sources and items get IDs from `fresh_id`, which includes
  the session's client ID so two UIs on one engine don't pick the same one. Sources
  are added through the Add source dialog (below). Deleting a scene, or a source
  everywhere, reads `delete.plan` first,
  shows what else it takes, and sends the plan's edits expecting the plan's revision,
  so a change in between makes the engine refuse it rather than delete more than the
  user saw. Removing an item from its scene is a plain `item.remove`.
- **Right-click menus and dialogs.** `menu.rs` draws the one right-click menu, which
  the shell provides as `Menus` context: a component opens a list of entries (items
  with a check, a colour swatch, a shortcut hint or a submenu, heads and separators)
  at the pointer, and
  the menu keeps itself on screen, opens submenus on hover or the right arrow, moves
  the focus with the arrows, Home and End, and closes on a choice, a press outside,
  Escape or Tab. A menu a panel draws itself (the control button's, a lane point's)
  takes the same keys through `menu::keys` and `menu::focus_first`, and
  `menu::asks_for_menu` reads the Menu key and Shift+F10. The canvas opens the empty canvas or margin menu, the scene and
  sources lists their panels' menus, and a scene row its scene's (Show in preview,
  Rename, Transition in and out, Properties…, New scene, New keyframe, New folder and
  Delete scene work, as do a folder's own menu's, and Edit filters… opens Scene
  properties on its Filters segment (`SceneDialog::open_filters`), both first in the menu; Pop out opens the scene in a projector window, Show in
  multiview toggles the scene's flag (`scene.set_meta`), Keep warm toggles its
  `keep_warm` option (`scene.set_options` with its other options kept, disabled on a
  keyframe scene, [ADR-0149](../../docs/adr/0149-where-warm-scenes-are-pinned.md)), Warm now sends
  `scene.warm` and, once the scene is warmed, Stop warming sends `scene.cool` (disabled on
  a keyframe scene and on the program scene,
  [ADR-0288](../../docs/adr/0288-a-scene-is-warmed-on-request.md)), and a scene warmed
  either way, and in studio mode the Preview scene, which the engine always keeps warm,
  shows "warming", "ready" or "cold" from `studio.get`'s `warm` (the store's
  `warm`, kept current by `studio.warm_changed`), Copy and Paste scene do what
  Ctrl+C and Ctrl+V do, and Duplicate scene sends `clipboard.rs`'s copy of it). A
  Sources row's menu for one item starts with Rename, as F2. The
  Transition in and out submenus,
  on a scene row and on the canvas margin for the scene it shows
  (`studio::override_submenu`), start with "Default (<the default preset>)", checked
  with no override, then list each preset with its kind and duration, checked on the
  scene's override, and end with "Manage presets…", which shows the Transitions panel;
  a choice sends `scene.set_transitions` with the other direction kept. A keyframe row's menu switches to it,
  renames it, resets it to its parent (`item.clear_override` for each field it
  overrides), makes another keyframe of the parent (`scene.create_variant`) and deletes
  it: a plain `scene.delete`, since it holds no items, or the delete plan after a
  confirmation when anything refers to it. A right-click on an item, on the canvas or its row, selects it
  unless it was selected and opens `item_menu.rs`'s menu for the selection, in groups
  (open it; its state; the clipboard; its arrangement; other views; removal): Properties
  (the Properties dialog), for one browser or media item Reload page or Play from start
  (`source.restart`, `item_menu::restart_label`, which the Properties dialog's button
  shares), for one item a Labels submenu (each label checked while the
  source carries it, with its colour as the swatch, then Edit labels…), the Audio check
  (`source.set_audio`), the Visible check (`item.set_visible`), Copy and Paste, an Order
  submenu of the layer order (`item.reorder`s that keep the selected items' order), a Transform submenu of Center,
  Fit and Stretch to canvas and Reset rotation (`item.set_geometry`), a Blending submenu
  (`item.set_blend`, then its amount as `item.set_opacity` at 100, 75, 50 or 25%), Clear crop (`item.set_crop`, with
  each item's uncropped extent as its box while its source's size is known), Crop
  (crop mode, for one item), a Duplicate submenu of Duplicate as reference
  (`item.add` of the same source, 40 pixels down and right, just above the original)
  or as clone (`source.duplicate` first), also Ctrl+D and Ctrl+Shift+D, each confirmed by a
  toast, and Remove from scene, each one batch. Ctrl+C copies the selection (on a scene
  row, the scene) into the page's own clipboard (`Clipboard` context), and Ctrl+V,
  Paste or Paste scene sends one batch that places the copied items' sources again,
  with their placement settings, lock, effects and effects space, or duplicates the copied scene. As OBS's
  does, the item menu also copies the primary item's source's filters (`FilterClip`)
  and pastes them onto each selected item's source, after its own or replacing them,
  chain by chain (a chain the clip has nothing for keeps its own), and copies the
  primary item's whole placement (box, fit, rotation, 3D and flips) and crop
  (`TransformClip`) onto each selected item, each paste one batch. Lock, a check after Visible, locks or unlocks
  each selected item (`item.set_locked`, ADR-0096), as each row's lock button does; a
  locked item's box takes no canvas drag (see [Canvas](#canvas)). Screenshot (source)
  saves the item's source alone as a PNG, and a nested scene's item, the scene's
  Screenshot (scene), as the scene rows' and the canvas margin's menus do. For one item of a source placed more than once, or a
  copy whose original exists, it switches between a reference and an independent clone
  (decision register D3): `source.duplicate` and `item.set_source` to the copy, or
  `item.set_source` back to the original and `source.delete` of a copy nothing else
  places, so the item keeps its ID. Group selection, and New group in the sources list,
  groups the selection (decision register D4): a `group` scene named "Group N", placed
  over the whole canvas where the topmost item was, and the items moved into it with
  `item.move`, keeping their IDs and boxes since the group shares the canvas. In the
  sources list, one item's menu ends with deleting its source everywhere. A nested
  scene and an audio-only source get the prototype's shorter menus; the first can be
  opened, and a group ungrouped: its items move back where it was, each given the box
  it draws at when the group isn't at its default placement (ADR-0024 §1), and the group
  scene and its sources are deleted; a hidden group's items are hidden with it. Each
  keyframe scene whose tree holds the parent (its own, or one of a scene that places
  the parent as a group, at any depth) gets the overrides it needs to keep drawing the items
  where it drew them through the group: its override of an item, or its own value of
  the group, carried onto the item's box, and hidden where it hid the group (#846).
  Ungroup shows disabled, with the reason, while another item places the group, the
  group scene has filters, or the group's look, or a keyframe scene's, can't become its
  items' own (`Kept` in `item_menu.rs`). The scene and object lists fill their dock group, so the space under
  their rows opens the panel's menu. `dialog.rs` is the modal frame: Escape and the
  backdrop cancel, and Enter presses the button marked `data-primary`. Escape reaches the
  topmost dialog wherever the focus is: a capture-phase window listener takes one pressed
  outside it (before its first field has the focus, or on a dialog under it) unless a
  menu is open, and cancels it under the dialog's reactive owner (#1607, #1652). On its
  first frame the dialog focuses its first field, unless the focus is already inside it
  (a click or key on a row before that frame keeps it), and does nothing if it closed
  before that frame (#1703). A primary press
  on that dialog's own header drags it, as a `translate` from the centred place, clamped
  so the box stays inside the window (a box wider than the window keeps covering it; the
  top never goes above the window). The offset is remembered for the dialog's label in
  the shell's `DialogPlaces` context for the page's lifetime, not in the engine's UI
  settings (ADR-0084); a double-click on the header, timed from the pointer event, centres
  it, and a control in the header does not start a drag. The Add source
  dialog (`panels/add_source.rs`, opened through `AddSourceDialog` context) lists the
  source kinds `kind.list` reports, under the prototype's groups, names, icons and
  descriptions (Display capture's says "A whole monitor or screen.", naming no one
  platform's API; the engine's 3D `model`, beyond the prototype, under Media and web
  with a cube icon, its `model_texture` after it with the image icon (ADR-0300), and
  its `light` and `reflection_probe` after that with the sparkle icon, placed at 64 × 64; Spout input, `spout`, under Capture after the video capture
  device, with the spout icon, placed at 1920 × 1080 (ADR-0317); Phone camera,
  `remote_camera`, under Capture after it, with a phone icon, placed at 1280 × 720),
  plus the kinds of placed sources it didn't report, which can be
  placed again but not created, and Scene. A search box above the list narrows it by
  name, description or group (`type_matches`, tested natively), keeping the pick while
  it is shown, else the first match. It shares Add filter's picker layout (C15): the
  `.picker-head` tile, name and one line, then the Name field, with a "New | Existing n"
  segmented control (`Add as`) when the type can be both created and placed again.
  Creating new sends `source.create` and
  `item.add` as one batch (a new `text` or `timer` starting bold with a soft shadow,
  `starting_settings`, over its kind's plain defaults), with a box of the prototype's native size for the type
  (Shape 400 × 120, Timer 300 × 90 and Fog card 1024 × 576, which the prototype doesn't have),
  centred and scaled down to fit the canvas (ADR-0022's `fit` keeps the picture's
  aspect within it). An existing source is placed again 40 pixels right of and below
  its first placement, or, placed nowhere, at its own size when the engine reports one
  (`source.sizes`), scaled down to fit. A scene is nested through a `scene` source, reusing one that
  already shows it. The new item is selected; a new source's Properties dialog opens
  once the engine has accepted the batch, waiting for the collection to list the
  source, and a placement of an existing one shows in the Inspector. A `kind.list`
  that fails leaves only the placed kinds and Scene, and its error shows as any failed
  call's does. While it lists any kinds, a Shader type under Generated writes a custom
  shader source first and opens its Properties with the shader editor (ADR-0135, under
  Filters below), and each custom shader source's kind is listed after it.
- **The browser's own menu and selection** (`chrome.rs`, [CM-09](../../docs/UI-FEATURES.md#menus)).
  A window listener swallows every right-click no menu answered, so the browser's
  generic menu never opens over the app, and an element that keeps a right-click from
  the menu behind it (a dialog, a panel's tool bar) swallows it with `chrome::swallow`.
  Text keeps the browser's menu and its selection: `chrome::TEXT` lists text fields,
  code, links, errors (a toast's text, not its buttons, and settings errors too), the connection details, About's
  facts and the agent's activity log, the style sheet
  turns `user-select` off elsewhere, and `Menus::open` leaves a right-click in a text
  field to the browser. A `selectstart` outside text is cancelled, and a press on the
  chrome clears a stray selection, captured so a drag that stops its press still does.
- **Projectors** (`projector.rs`, [UI features › DL-07](../../docs/UI-FEATURES.md#dialogs)).
  A scene's Pop out submenu (on its row, on the canvas margin for the scene it shows,
  and on a nested scene's item), any other single object's (Source in a window or full
  screen, its source alone with its own filters) and the View menu's Projectors group
  open a projector:
  this same page, opened with `window.open` under one window name per target so asking
  again brings that window back, with a query (`?projector=program`, `multiview`,
  `scene:<percent-encoded ID>` or `source:<percent-encoded ID>`, then `&full=1` for full screen) that `App` reads before
  anything else. Such a page connects as the desktop app's page does, or in a browser
  at once with the credentials the browser already sends (the connect form if they
  aren't enough), keeps `Studio` current like the workspace, and shows `Projector`
  instead of the shell. Every picture on it is a preview stream (`preview.subscribe`,
  with `scene_id` for a scene and `source_id` for a source alone, 0.56) on the session's one binary channel, which `Channels`
  reads and hands out by channel number, each picture taking a number never used
  before on the page; a picture falls back to JPEG as the canvas does, says why when its
  stream ends (a deleted scene), and unsubscribes when it goes. Each picture reports what
  it did with its pictures as its own view ([Views report back](#views)). One picture asks for the
  screen's size in device pixels, at most 1920×1080, at the collection's base rate
  (`canvas::preview::live_fps`, 30 until the collection is read), and opens again when
  that rate changes. The multiview shows
  program (with preview beside it while the page's studio mode, read from the browser's
  storage and followed as the workspace changes it, is on) over up to 8 scenes that are not groups and are marked "Show in
  multiview" (in the scene Properties dialog), red-framed on program and green on preview. A double click fills the
  screen (the Fullscreen API) or leaves it, Escape closes a projector that isn't full
  screen (in the desktop app by navigating to `/close-projector`, where the app closes
  the native window, `projector::CLOSE_PATH`), and the pointer and the hint at the bottom hide after 2 s without moving. A
  window the browser doesn't open is reported in the problem bar; a full-screen one in
  a browser opens as large as the screen, and the toast says to double-click it.
- **The Inspector** ([UI features › inspector](../../docs/UI-FEATURES.md#inspector))
  shows the primary selected item, or with none the selected scene, under a header with
  its type icon (the scene's icon for a scene), name, kind, "+N" for the other selected
  items, the item's source's or the scene's label chips and tag button, whose popover
  opens under the header, and a favourite star (`source.set_meta` or `scene.set_meta`). An item's name is in italics when its source
  is placed in another scene too, and its header has a Properties & filters… button,
  which opens its source's Properties dialog (a nested scene's: the scene's), where the
  source's settings and filters are; the Inspector doesn't show them. Under an item's
  header, a segmented control (Transform, Motion with the modifier count, Behaviour;
  Left, Right, Home and End move along it) shows one tab's sections at a time, and the tab
  last picked is kept in the browser's storage as `jstream.inspector.tab` (#1219). The
  header and the strip stay pinned while the tab scrolls, and every tab stays mounted
  while hidden, so a field keeps what is typed in it. Its sections fold, and each stays as it was last left,
  by title, across items and reloads (`Folds`, kept in the browser's storage as
  `jstream.folds`). Every row has its label in one 88 px column. Transform holds
  Position and size (X and Y of the unrotated box's top-left corner, W, H, W % and H %
  of the source's own size (blank while the engine knows none) and Rotation, sent as
  `item.set_geometry`; the link between W and H, on by default, keeps the aspect ratio
  when either side changes), 3D (folded
  at first: Tilt, Turn, Depth and Perspective, also `item.set_geometry`; Perspective
  shows the prototype's 1200 px while the item has none, and the first change that puts
  the item in 3D sets it, since without one the engine draws 3D orthographically, where
  Depth has no effect), Crop
  (`item.set_crop`, in source pixels), Blending (the nine modes, `item.set_blend`, each drawn by
  the engine since 0.47 in the project's blending space, which File › Video settings…
  sets, and Opacity, `item.set_opacity`).
  Behaviour holds Scene switches (the item's delay, easing, glide and appear and disappear
  effects, each change one `item.set_transition` with the whole settings, "customised"
  while they differ from the defaults, and for a custom curve its drawing and four
  points, kept to x 0 to 1 and y −2 to 3; not shown in a keyframe, whose items switch as
  the parent's), in a keyframe scene Timing into this keyframe in its place (the
  keyframe's own delay, easing and duration of the item in moves into it, each blank
  while it follows the item's or the preset's, with a reset per field and Clear timing,
  sent as `item.set_timing` or `item.clear_override`, ADR-0129), and Hotkeys (Toggle, Show and Hide rows, each the chords bound to
  the item's `item.toggle`, `item.show` or `item.hide`, naming the keyframe in a keyframe
  scene, as a scene's Hotkey row is,
  [ADR-0101](../../docs/adr/0101-item-show-hide-actions.md), then a Control row with the
  visibility's control button, ADR-0207). The Motion tab holds the Motion section (with the modifier count as its hint while folded: a row per motion
  modifier with what it moves, how (wiggle, oscillate with its shape, drift, shake, a
  one-shot impulse with its length and decay, or audio: what it hears, the program mix or
  a bus (or a source set elsewhere, shown as itself until a bus or the program mix is
  picked), what it follows, level, peak, beat or a band, and its curve, ADR-0100, or
  MIDI: what it follows, a control change, pitch bend or pressure, its input by name
  (blank for any) and its curve, with At lowest, At highest, CC, Channel (0 for any) and
  Smoothing (0 jumps) as its fields, ADR-0168, or DAW data: its Sender by name (blank
  for any), the message's Key, the Field within it (a dotted path, blank for the whole
  message), its States (`recording=1, playing=0.5`, for a field that is text) and its
  curve, with At 0 (off), At 1 (on), Number at 0, Number at 1 and Smoothing as its
  fields, starting on the transport's `playing`, ADR-0171, and on an effect or source
  setting a Colour choice, Lightens it, Its #rrggbb text or A palette by its text, with
  the Palette (`recording=#ff2020, playing=#20ff40`, saying which pair it left out) for
  the last, ADR-0171 decision 5,
  cleared when it moves to a placement property; not on a camera), that
  kind's fields, when its time starts (in step, when shown, or when fired; not for
  audio, MIDI or data), an On check, a Fire button on a row that starts when fired
  (`item.trigger_motion` for that modifier, #1107) and Remove,
  and "+ Add motion" up to 32; each change sends `item.set_motion` with the whole list,
  in a keyframe its override, ADR-0099). A modifier that drives an effect's setting
  (ADR-0138, set over the protocol or MCP) shows "Effect setting" as what it moves, and
  picking a placement property for it drops its effect target; the section doesn't add
  one yet). One that drives a setting of its item's source (ADR-0171) shows "Source
  setting" the same way. A scene shows its object
  count, the scenes that use it as a source, its Hotkey row (the chords bound to its
  `scene.switch`, an × that unbinds the switch from one chord, leaving its other actions, and Set key, which binds the next chord pressed,
  adding the switch beside any other action the chord runs and unbinding only another scene's switch, `bind_edits`, ADR-0208), and its Transition in and out (`scene.set_transitions`, with the
  presets from the shared collection). The panel is built
  once per selected item or scene and each field follows the collection, so an edit
  doesn't rebuild it or take the focus. The fields show committed values: a canvas drag
  shows in them once it is dropped. A drag on a box, 3D or crop field shows on output
  as it goes, through `live.set`, and is one undo step (#1734); so does a drag on the
  opacity's field or slider (`EditDrag`, ADR-0213, #1739).
- **Number fields** (`NumberField`, spec-panels.md G10) show the number with its unit
  in one box between − and +, each press of which steps it once; an inline field's
  short caption (X, W, L) sits just before the box, and a drag on it
  scrubs as a drag on the number does. Typed text is sent on Enter or blur, Escape puts the value back, and `−`
  (U+2212) and `,` are read as a minus and a decimal point; ArrowUp and ArrowDown step
  (Shift a tenth for steps under 1, Ctrl, Meta or Alt ten times). A drag across a
  field steps once per 3 px (Shift a tenth, Ctrl four times, per move so a
  modifier never makes the value jump) and is sent once on release, so it is one edit
  and one undo step; a drag whose release the field never saw ends unsent at the next
  move with no button held. A field drags whether or not it has the focus (#1859): only
  one holding typed text not yet sent keeps the press for its caret and selection. A
  press on an unfocused field takes neither the focus nor a text selection, and the
  release blurs the field, so no browser leaves it focused after a drag (WebKit, the
  macOS app's webview, gave the focus back mid-drag); a press released without a drag
  focuses an unfocused field with its number selected, for typing, and places the caret
  in a focused one. The number
  and its caption are `touch-action: none`, so a pen or a touch drags them rather than
  panning the panel, which would cancel the drag. A field given `live` also hands the dragged value on at
  most once per animation frame while the drag goes (#1734), then says how it ended
  (released, or lost with its start to put back): the Inspector's box, 3D and crop
  fields send those values as a gesture's `live.set` and the release's batch ends the
  gesture (ADR-0032), so the output follows the drag and the drag is one undo step; a
  dialog's field puts them in its draft, which in the Properties dialog shows each live
  setting as before (ADR-0091). A filter's form (the Filters panel's rows and window),
  the Inspector's opacity and the mixer's gain fields, faders and sends hand theirs to
  an `EditDrag` (`panels/gesture.rs`, ADR-0213, #1739): it opens a gesture with the
  first value, sends each one as the gesture's `live.set`, one call in flight and the
  newest values next (after a refused `live.set` it sends no more for that drag, so the
  refusal shows once), commits the release's edit in one batch with `ends_gesture`, and
  cancels the gesture when the drag is lost or released where it started; a filter
  parameter its kind doesn't mark `live` is sent on release only. A field whose setting
  is absent or `null` starts from its default, else 0 kept to its range
  (`number_or_default`), so it stays enabled. Every numeric input is this field: a kind
  descriptor's whole and decimal numbers (`number_spec`: the step, places and range),
  the encoder and video mix forms, the scene camera, Video settings' size, a
  transition preset's settings, looks, sends, webcam controls. A value the engine takes
  no live value for (a transition preset's setting, a channel's or a motion's numbers) is
  sent on release only. Values are kept to the field's range and rounded, and
  negatives are written with `−`. A value its panel doesn't send, because the edit
  would change nothing, puts the committed value back in the field.
- **The Arrange panel** ([UI features › transform](../../docs/UI-FEATURES.md#transform))
  aligns, distributes and arranges the selected items with the prototype's rules,
  on their unrotated boxes: alignment is to the selection's bounds with two or more
  selected and Align to on Selection, else to the canvas; distributing (three or more)
  evens the gaps in centre order, keeping the first and last; Center moves the
  selection as a block; Fit and Stretch also stand the item upright; Match width and
  height take the primary item's. `plan` works out the new boxes, and each press sends
  the changed ones as one batch of `item.set_geometry` (Clear crop: `item.set_crop`, and the
  uncropped box while the source's size is known, `canvas::crop::clear`),
  so it is one undo step. Items still in the legacy form are left alone, and Match does
  nothing while the primary item is one.
- **The properties form** is generated from the kind's descriptor (`kind.describe`,
  read once per kind and kept), with no code per kind (ADR-0025): a checkbox, number
  (and slider when bounded), select, colour, text, asset (root and path) or reference
  select (of the scenes, the other sources, or the buses, with None for `null`, which
  for a `waveform`'s or `spectrum`'s `audio` is the program mix; a source reference
  restricted to audio, such as their `audio_source`, offers only the sources that
  report audio settings, less `scene` sources, as the engine accepts no other), or capture
  target list per parameter type. A `capture_target` (a `display`, `window` or `spout`
  source's `target`, a `webcam`'s `device`, or an `audio_input`'s or `desktop_audio`'s
  `device`) lists the targets of its kind that `capture.targets` reports, each by name
  and size, after "Primary display", "First device listed", "System default input",
  "System default output", "Active sender" or "None" for the empty value; the audio device that is the system's
  default now is marked "default now". A target the source names that isn't
  listed as is but, for a window, has a listed window's key (the part after `;`, which
  finds a window again once it is opened again), else the same part before it (the same
  window, its title changed), else the same key but for its last field, with the others
  known (the same program and class under another title, which the engine takes when no
  window has the old one), shows as that target. Any other one not listed now (a closed window,
  an unplugged device, a Spout sender that stopped) shows as "Window not open (<ID>)",
  "Device not connected (<ID>)" or "Sender not running (<ID>)". It asks again each time the field gets focus, so a
  window opened since shows up; until the first list arrives, or while the engine can't
  list targets, it is the ID as text, and a failed refresh keeps the last list. The
  capture fields of one form share one answer. A `capture_format` (a `webcam`'s
  `resolution`, `fps` and `pixel_format`) lists "Auto" and what the formats listed for
  the chosen device offer with the other two parts chosen (sizes largest first, rates
  fastest first), and keeps a value the device doesn't offer as "<value> (not
  offered)". A `camera_controls` (a `webcam`'s, protocol 0.105) is a row per control the
  chosen device lists: its name ("White balance" for `white_balance`), a slider and a
  number over the control's range, and an Auto box for a control the device can set
  itself, which disables the slider while ticked. Each change sends the whole object
  with that control's entry set; a control the setting leaves out shows what the
  device reports, and `"auto"` stored for a control with no automatic mode shows as
  manual, so the slider takes it back. Until the list arrives it says it is listing the
  controls, a device with none says so, and a failed listing says so and asks again when
  clicked; focusing a control asks again too. The rows are keyed on each control's identity
  (`control_identity`: everything but the value and auto state the device reports, which
  each row reads from the latest list), so a re-list after a set redraws none and a
  slider keeps its focus; only another device or another set of controls does. A
  `remote_camera_controls` (a Phone camera's `camera_controls`, protocol 0.215,
  ADR-0289) has the same rows for the controls the phone feeding the source reports:
  the field reads `camera.controls` as it opens, and the store keeps each
  `camera.controls_changed` (`Studio::phone_controls`), so the rows follow the phone as
  it flips cameras. While no phone sends, it says that controls show here while one
  does. A `looks`
  (a `grid`'s, protocol 0.156) is a table drawn by `looks.rs` (`looks_input`): a row per
  state, with its text, an "Own" box for the cell's own colour or a colour picker, its
  brightness and its blink rate, a remove button, "Add a state" and "Clip launcher
  looks" (`clip_launcher`, the states a JTunnel clip slot sends). Each change sends the
  whole object, refused in the form while a state is empty or over 63 bytes, two rows
  share a state, or the table is over 32 rows (the preset replaces the whole table); `rows` and `value` turn the object into rows and back, tested natively. A model's
  `object_poses` (protocol 0.206) reads the names of the objects moved, or "None moved",
  with Reset all, which sends `{}`; the Inspector and the canvas edit one object
  (`object_poses.rs`). A font setting (an `asset` that takes
  `ttf` or `otf` and only font types, `takes_fonts`) is a list from `font.list`
  ([ADR-0092](../../docs/adr/0092-installed-fonts-query.md)): "Bundled font" (none), each installed font by family and style
  (stored as an `absolute` asset of its path), and "Other file…", which shows the
  root and path below it (`font_choices`, tested natively); a stored file the list
  doesn't name selects "Other file…". Until the list arrives, or if the engine can't
  list fonts, only the root and path show. In the desktop app, while the session is
  that app's own engine, a Browse… button sits beside an asset path whose root is the
  collection folder or an absolute path (`browse.rs`). It opens a file dialog filtered
  by the parameter's `accept`, with every file still offered, and stores a file under
  the collection folder as a `collection` path and any other file as `absolute`
  (`place_asset`, tested natively). App assets have no button. A browser page renders
  none. Connected to another engine, the button is disabled and says why. Fields
  come in the descriptor's order, grouped by `group`, advanced
  ones collapsed, and hidden while their `visible_if` doesn't hold or names a field that
  is itself hidden. A field's `warning` (protocol 0.93) shows as a line under it, not only
  in its tooltip. A type this UI
  doesn't know is shown read-only. A change is checked with the descriptor's own check,
  then sent as a one-parameter `source.set_settings` patch, and Reset sends `null` for
  the default. The descriptor's or the engine's reason shows under the field. A
  `scene` source has no settings.
- **Controller learn** (`learn.rs`, [ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md)).
  The properties form puts a learn button after the reset button of every setting its
  kind marks `live` that is a number with both ends or a switch, for a source's settings
  and a filter's; the mixer puts one after each channel's and bus's mute button (for its
  fader), a second after its mute keys for the mute itself (a `source_mute` or `bus_mute`
  target over the `SWITCH` range, on at half way, ADR-0207), and one after the dB
  field of each send that exists; the Inspector's item Hotkeys fold has a Control row
  with one for the item's visibility (`item_visible`). A
  click on it, or a right-click on the setting's row, opens the control menu. The Shell and
  every `Modal` hand a right-click to the row's own button (`row_context`: the field
  around it marked `data-map`, else the nearest ancestor with exactly one `button.learn`
  child, found by its `data-learn`, through `ControlMenuAt`). A mixer row holds two
  control buttons, so its fader, dB field, gain readout and mute button carry their own
  setting's `data-map` (`learn_id`); a free-text field keeps the browser's menu (`keeps_own_menu`), a
  `NumberField` doesn't though its input is typed as text, and a right-click something
  nearer has already answered (`default_prevented`) is left alone.
  The menu: for a learned MIDI control or Mod, a Smoothing field first, which sends the
  binding again with its `smoothing_ms`; Map control…, which opens the dialog below;
  Learn, which opens `LearnPopover` in place; for a mapped setting "Mapped to" with what
  drives it (the override, or else the first offset, and how many more), Edit mapping…,
  Open channel when it follows one, Bypass (every binding on the target sent again with
  `enabled` switched) and Remove mapping (every one cleared); and Add
  to sequence ›, which lists the selected scene's sequences (the open one first) and New
  sequence: it makes the channel if the setting follows none, adds its lane holding where
  the setting is (`sequence::with_lane`), all in one batch, and opens the sequence. A
  sequence that already has the lane gets no `timeline.set`; it only opens. A mapping is
  one `binding.set_value` over the setting's whole range (a fader's over -60 to +6 dB),
  50 ms smoothed, as `learn_<hash of the target>`, the setting's one override, so
  learning again replaces it. A bound
  button shows its control (`CC 7`, `Mod 20`), and one that follows a channel shows the
  channel's name as a chip. Enter or Space opens the menu under the button (a click with
  no pointer, `detail` 0) with its first item focused; Escape or Tab closes it and gives
  the focus back to the button.
- **What is arriving** (`live_sources.rs`, [ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)).
  `live_sources()` reads `data.list`, each sender's `params` message (`data.get`) and
  `midi.last_controls` every 150 ms for as long as its component lives, into
  `LiveSources` (`loaded` once the first read is in). A sender's Mods are `params`'s
  `values`, 32 of them kept within 0 to 1, with `names`. `Listening` is Learn: its first
  two reads note what moves by itself, and after them `hear` answers what has moved
  since, farthest first, without those. A MIDI input has moved when its count of control
  changes grew; a Mod when it went at least 0.02. `fields_of` lists a message's leaves
  for picking a field, texts cut to 40 characters with control characters removed.
- **Map control** (`panels/map_control.rs`, [ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md)).
  `MapControlHost`, mounted once in the Shell, shows the dialog for the
  `MapControlRequest` in `MapControlDialog` (the setting's `MapTarget`, range, label
  and value). Tabs pick the source: Hotkey, JTunnel (each sender's Mod grid), MIDI (each
  input's latest control, or one named by hand), Channel (`ChannelSearch`), Audio
  (`AudioReads` over the draft once "Follow the program mix" made it an `audio` reader,
  [ADR-0206](../../docs/adr/0206-audio-level-drives-channels-and-bindings.md)) and Other
  data (a sender's keys, then a key's fields). The draft is a reader and a mode, Offset
  or Override ([ADR-0203](../../docs/adr/0203-mappings-add-or-replace.md)); changing the
  mode gives the reader that mode's first ends and the fields its limits
  (`MapTarget::shape`). "Mapped to" lists `MapTarget::mappings`: a row's name loads it
  into the draft, Bypass sends `set_enabled` and × `clear`, each at once. The lists' structure is memoized apart from
  their live values, so a row doesn't redraw under the pointer. `picked` gives a new
  source the From, To, Smoothing and Curve already set. Nothing is sent until Use:
  `MapTarget::set` with the draft's mode, or for a hotkey `key_edits` in one batch (a channel whose default
  is 1 with the Fade as its rise and fall, the binding following it from Off to On, and
  the key bound to `channel.switch` `toggle`; a key that already switches a channel just
  gets the setting following that channel). `LearnPopover` takes the one source heard
  after a 900 ms pause with nothing new, or lists several to pick from.
- **Mapping mode** (`panels/mapping_mode.rs`, [ADR-0178](../../docs/adr/0178-value-bindings-drive-any-number.md)).
  `MappingMode`, provided by the Shell, holds the armed source (`armed`, a reader and its
  name; `arm` and `disarm`) and the drag under way (`drag`: the setting's `data-learn`,
  the amount as a share of its range, and `done`). Anything that lists sources arms one
  with `arm`. `MappingBar`, mounted once under the header, shows the armed source and,
  while one is armed, listens on the document's capture phase: a press on a setting's row
  (`setting_at`, the lookup a right-click uses) starts a drag and never reaches the
  control, `dragged` turns pointer travel into the amount (200 px the whole range, a
  tenth as fast with Shift), letting go after less than 3 px is a click that maps
  nothing, the click that follows a press is swallowed, Escape cancels the drag or
  disarms (a menu or a dialog in front gets its own Escape first, `something_in_front`),
  and `[` and `]` step the armed Mod (`stepped_in`: a Mod named in the Mappings panel is armed as its channel, and stepping goes on from it). The press captures the pointer, so the
  release is heard outside the window; a move with no button down ends the drag where it
  got to, and `pointercancel` drops it. The body carries
  `mapping-mode` for the styles. The setting's control button (`learn.rs`) watches
  `drag` for its own ID: it shows `amount_label` of the ends while the drag runs, and on
  `done` writes through `MapTarget::set`. A new mapping is an offset from 0 to the
  dragged share of the range (`reach_after`); a setting the source maps already keeps
  its mode, start, smoothing, curve and amount channel, and an override stays in range
  (`ends_after`).
- **Mapping targets** (`panels/map_target.rs`, `panels/item_map.rs`). `MapTarget` is what
  the Map control dialog and mapping mode write through: `Value`, a setting value
  bindings drive, or `Item`, a placement property of an item as a scene shows it, which
  reader motion modifiers (`midi`, `data`, `channel`, `audio`) drive. Either takes one
  mapping per source, each with a mode (`add`, an offset, or `replace`, an override) and
  `enabled`. `mappings` lists what drives it. `set` writes a mapping in a mode: the one
  from the same source is rewritten and keeps `enabled`, else one is added; a target
  keeps one override, so a new one removes the other. A setting's override is the
  binding `learn_<hash>` and its offsets are `map_<hash>_<n>`, so a mapping whose mode
  changes is cleared under one name and set under the other in the same batch; a
  property's are modifiers `map_<n>` after the item's others, in one `item.set_motion`.
  `set_enabled` bypasses one or brings it back, `clear` removes one, `first_mode` is the
  mode a mapping made without a drag gets (a setting Override, a property Offset) and
  `shape` the first ends and limits of either mode. `ItemUnit` gives a property's offset its
  unit, label and drag span (1000 px, 360°, or 100 % for the properties the engine
  multiplies by one plus the value), and `offset_after` the ends a drag leaves. A
  `NumberField` takes a `MapMark` (`map`): its root carries `data-map`, which
  `setting_at` reads before it looks for a row's control button, and its box shows the
  mark's amount as a tag (`data-map-amount`). `ItemMapper`, made once by the Inspector's
  Transform tab, hands each field its mark, takes the right-click (`ControlMenuAt`) and
  the mapping-mode drag that name one of its fields (`property_of`), and draws the
  field's menu. The dialog's request carries a `MapTarget`, the ends a new source gets
  (`range`) and how far either end may go (`limits`).
- **Channels** (`panels/channels.rs`, [ADR-0183](../../docs/adr/0183-virtual-control-channels.md)).
  The Channels panel (`PanelId::Channels`, beside the Inspector by default from the View
  menu) shows a search over the collection's `channels` (from `state.get`, kept in
  `Collection::channels`), this scene's first, with "+ New channel", then the open channel
  (`Studio::channel`): its name, switch (`channel.switch`), a meter that also sets the value
  (`channel.set_value`), what drives it now (`channel.values`' driver), its inputs (Learn
  MIDI reads `midi.last_controls` as the control button does and adds a `midi` input over
  0 to 1; "+ Channel" adds a `channel` input; "+ Data" opens `DataReads` on a `data`
  input of the first Mod no channel reads yet (`next_mod`), and "+ Audio" `AudioReads` on
  an `audio` input of the program mix's level (ADR-0206), each added on Add input; each input that reads something shows its
  `smoothing_ms`, set with `learn::set_smoothing`), its shaping, the value bindings that follow
  it with their range, the keys that switch it (the Inspector's `HotkeyRow` on
  `channel.switch` `toggle`), and the sequences with a lane on it. Each change is one
  `channel.set` of the whole channel. `live_values` reads `channel.values` every 100 ms
  while a panel that shows values lives.
- **Mappings** (`panels/mappings.rs` over `mapping_index.rs`). The Mappings panel
  (`PanelId::Mappings`, in the bottom dock from the View menu) shows everything that is
  mapped. `mapping_index::readers` lists every reader of a source wherever it is held
  (a channel's `inputs`, a value binding, an item's `motion` as each scene shows it, a
  keyframe's only where it overrides that item's motion, every row of the override even
  one equal to its parent's, and a camera's `camera_motion`), and `rows` groups them by
  what drives them: each channel with what sets it (its inputs, the keys and `bindings`
  whose action switches, sets or nudges it, each once however many of its actions they
  run, the sequences with a lane on it) and everything that follows it or that it scales (`amount`), then each MIDI
  control or data field read directly, all of its readers under it. A channel whose only
  input is one Mod (`named_mod`) is that Mod's name and is shown once, as "Camera roll
  (Mod 20)". The **Mappings** tab draws them as a table: the source, its live value
  (`channel.values`, or `live_sources` for a named Mod and a direct source), and per target its Amount (one-sided "+15°", centred
  "±20°", or "0 → 6.5" for a value binding, which replaces the value), Mode, Smoothing (at
  least `MIN_CHANNEL_SMOOTHING_MS` through a channel), Curve and Bypass (a motion row's or value binding's
  `enabled`), each edited in place as one edit of the list that holds it
  (`write_all`, so two readers in one list change together), and ×. A search, "On
  program now" (the program scene), the kind of source and "Find by moving a control"
  (the first control or Mod that moves, `live_sources::moved`) narrow it; "+ Target…" arms the
  group's source. The **Sources** tab shows each sender's 32 Mods four by eight: a name
  box (`name_mods_edits`: a new channel with the Mod as its only input at 0 ms, the
  mappings that read the Mod directly moved onto it, one batch; a rename of the channel
  that names it; at most 40 bytes, shown while typing; Enter goes to the next, Escape
  restores, several pasted lines fill the Mods after it), what it drives and its live
  bar; the rest of a cell arms it in the Shell's `MappingMode` (`mapping_mode.rs`), whose
  bar shows it, takes the drags, steps the armed Mod with `[` and `]` and disarms on
  Escape; a named Mod is armed as its channel). Beside the grid, the armed source's targets, then the other sources (MIDI
  controls seen, channels, keys that switch one), which arm the same way. The **Triggers**
  tab is `triggers::KeysAndMidi` (every key and MIDI trigger with each action it runs),
  then each sequence's starts and stops (`mapping_index::sequence_triggers`), with Edit,
  which opens the Sequence panel on it, and Remove (`remove_sequence_trigger`, only the
  trigger the row was drawn from). The panel reads
  what is arriving through `live_sources()` (below) while it lives.
- **Automation** (`panels/automation.rs` over `automation.rs`). Nothing a collection holds
  changes the picture or the sound by itself without the app showing it.
  `automation::drivers` lists every driver as a `Driver` (what it changes, what drives it,
  whether it is on, and the scenes, items and sources it reaches): each item's and
  camera's motion modifier of any kind (a wiggle, oscillator, drift or shake as well as
  audio, MIDI, data and channel readers), each follow camera and scene's PTZ shots, each
  sequence (its starts, the channels its lanes set, the scenes and items its cues name),
  each value binding (audio-level ones too), each channel input, each key and MIDI or data
  trigger (`bindings::rows`) with the scenes, items and sources its actions name (read from
  each action's JSON, so a new action is covered), and each browser page granted live
  data. `in_scene` keeps those that reach a scene or the scenes it nests (`shown_scenes`),
  `of_item` those that change one item, its source or its filters. The Mappings panel's
  **Automation** tab groups them by scene (the shown one, or every scene), then what
  reaches no scene; the Inspector's Automation section (`DrivenBy`, under the tab strip)
  lists the selected item's or scene's; and the Sources panel badges each row something
  drives, with the drivers in its tooltip. A row's Edit opens it where it is edited
  (`automation::open`: the Inspector's Motion tab through `ShowMotion`, the Scene
  properties dialog, the Channels or Sequence panel, the Triggers tab through
  `ShowTriggers`, the source's Properties); a motion, value binding or channel input row has
  Bypass and ×, written through `mapping_index::set_enabled` and `remove`.
  `saved_fields.rs` is a test: it walks the protocol schema snapshot from `state.get`'s
  result and fails on any saved field, tagged variant (a motion kind, a binding target, a
  trigger) or action that `SHOWN` doesn't name with where the app shows it.
- **Sequences** (`panels/sequence.rs`, [ADR-0184](../../docs/adr/0184-sequences-lanes-and-triggers.md)).
  The Sequence panel (`PanelId::Sequence`, in the bottom dock from the View menu) edits a
  timeline with lanes of the selected scene (a keyframe's parent): the one in
  `Studio::sequence`, else the scene's first. Its bar, which stays at the top while the
  lanes scroll, picks one or makes `seq_N`, renames or deletes it from its ⋯ menu (the
  picker turning into the name's field), plays or stops it (`timeline.play`,
  `timeline.stop`, which `Studio::act` shows at once, `store::optimistic_timeline`, so a
  second click stops what the first started), loops it (`next_loop`: off, the whole
  sequence, then a range, `TimelineLoop::Range`, whose ends `fit_range` keeps within the
  length and shaded on the ruler), sets its length and adds a lane by `AddLaneSearch`: the
  channels, then the scene's settings and switches (`lane_offers::offers`, from the
  sources' and filters' kind descriptors it reads as it opens, with each filter's on/off
  (`filter_enabled`, #1819), each audio source's mute and each item's visibility,
  ADR-0207, as switches), a setting picked making a
  channel it follows (`learn::follows`) unless it follows one already, in the same batch
  as the lane; its trigger bar shows `starts` and `stops` as sentences
  (`trigger_text`) and each group's "+ Trigger" opens an editor beside it for each kind,
  which never offers a channel the sequence's own lanes drive (the engine refuses one).
  Its zoom bar (`seq_zoom.rs`) is the Show panel's: the view is a `Viewport` over a
  sequence counted as `SEQ_LEN` long, so it zooms in to a fiftieth of any length. The
  ruler, each lane's area, the Events lane and the play head draw the whole sequence in a
  frame `seq_zoom::frame` widens and slides left inside a clipping `.seq-clip`, so a
  press still finds its time from the element it lands on and no gesture changes with
  the zoom.
  Every edit is built on the sequence as the panel's edits still on their way leave it
  (`Pending`): the panel draws that draft at once and drops it once every edit is
  answered and the collection has caught up, or at once when one is refused. Built on
  the collection's copy instead, a second click before the engine answered sent that
  copy back and undid the first. Each lane is an SVG path
  in a `0 0 1000 100` box stretched over the lane (`lane_path`, dashed from the channel's
  value when the first point is after 0) with its points as HTML dots placed with `style:`
  properties. A double-click adds a point, a drag moves one, kept between its neighbours,
  and a click that doesn't move (a few pixels' slop) or a right-click opens its menu: its
  curve, its time and value typed, or delete. A switch lane (`lane_offers::is_switch`:
  every point `hold` at 0 or 1) is its bars instead, drawn as HTML bars with no dots: off
  from 0 to the first bar whatever the channel was (`switch_bars` from off), and written
  back as points from the bars (`bar_points`), so an edit never turns it into a curve. A
  double-click in a gap adds a one-second bar cut short before the next (`insert_bar`), a
  drag on a bar moves it and a drag on one of its ends moves that end, each kept 0.1 s
  from its neighbours so two never join (`drag_bar`), and a click or a right-click opens
  its menu (on at, off at, Delete bar; no curves). The dragged dot or bar only restyles,
  so it keeps the pointer. Each gesture sends one `timeline.set`, and one that changes
  nothing sends none. The menus open beside the click, kept inside the window
  (`events::place`). A point or a bar takes the focus: Enter, Space, the Menu key or
  Shift+F10 open its menu beside it, and Delete removes it.
  The play head runs from `Studio::playing`, kept from `studio.get`'s `timelines` and each
  `timeline.changed`, and a click on the ruler sends `timeline.seek`. Above the lanes, the
  Events lane (`panels/events.rs`) draws the timeline's `cues` as chips on the same
  ruler: a double-click opens an editor there (what happens, which item, keyframe, scene,
  channel, sequence or source, from `objects`), a click or a right-click on a chip edits
  it, a drag moves it with the pointer captured and the grabbed spot kept under it, and the editor deletes it; each is one `timeline.set`,
  with the cues kept in time order. The editor edits a cue only when it can build the
  same action again (`editable`), and keeps an object that is gone as "(missing)"; each
  edit finds its cue by time and action (`position`), and one another client changed
  meanwhile is left as it is, with a problem shown. A chip opens its editor from the
  keyboard (Enter, Space, the Menu key, Shift+F10), Escape closes it, and Delete removes
  the event. The Scenes panel lists each scene's sequences after
  its keyframes (`Row::Sequence`, the teal sequence icon): a click opens one in the
  Sequence panel (`sequence::open_sequence`), its hover button plays or stops it, it shows
  its elapsed time while it plays and the keys bound to play it, and its menu plays or
  stops, renames (F2), sets or removes a key and deletes it (Del). A scene's and a
  keyframe's menus have Play a sequence › (`sequence::trigger_submenu`, with
  `scenes::scene_watches` and `keyframe_watches`), which adds or removes a `scene` or
  `keyframe` trigger in any sequence's `starts` (`toggle_start`, matching one with a wait
  by `same_watch`) or makes a new sequence it starts.
- **Shows** (`panels/show/`, [ADR-0210](../../docs/adr/0210-shows-a-run-order-with-bookmarks.md),
  [UI features › show](../../docs/UI-FEATURES.md#show)). The Show panel draws one
  view-model, `ShowView` (`wire::view_of` of a `ShowInfo` and the collection, which names
  each clip's scene, source, sequence or keyframe, or "(missing)", and lays program's
  clips end to end from their lengths), and `RunView` (`wire::run_of` of `Studio::show`);
  the Edit view, the Run view, the zoom bar and the Next monitor are functions of those
  two, so what each says is tested natively. The play head runs on between reports from
  the position and the time it was heard, ticked about 30 times a second while the panel
  is open. `ShowPanel` lives with the shell rather than the panel, so the Inspector's
  Show page reads its selection and closing the panel keeps its view; its lock is the
  panel's own, never saved. The show it has open is kept by the browser, so it opens
  again, and in the engine's UI settings under `show.open`
  (`ui_settings::OPEN_SHOW_KEY`), the selected show a device such as a Stream Deck
  follows. **Every edit is one `show.set` of the whole show**, so one
  undo step: each tool's gesture is a pure function from the show to the show
  (`edits.rs`, and `inspect_edits.rs` for the Inspector's fields), and `ShowPanel::commit`
  sends nothing when the result equals the show the engine has, and nothing when
  `ShowInfo::problem` (the engine's own check) would refuse it, saying why in the problem
  bar. Program clips carry lengths, not starts, so a trim or a removal ripples by itself;
  `shift_from` moves what sits on other tracks from the old end on, and on a shortening
  takes the cut-out time out of them too (what lay in it is dropped, clamped or cut), so
  the result is one `problem` accepts. A drag is a `Grab` taken on the press and
  `gesture::dragged`, the show as it would be if the pointer came up there, snapped by a
  `Snapper` (clip edges, bookmarks, loop edges and the running play head within about
  6 px, else 0.1 s, Shift free): the view draws that show in place of the engine's
  (`ShowPanel::preview`) and sends it once on release, and Escape drops it. The preview
  stays until the engine's answer brings the new show in, or 1.5 s pass. A refused drag
  says why in its tip and sends nothing. A scene dragged from the Scenes panel, or a
  source's audio dragged from a Sources row or a mixer strip's name, reaches the panel
  as a `Carry` the other panel sets as the pointer moves (a pointer drag, as the rows'
  own reorder is), and the Edit view finds the track under it with
  `host::element_at`; a source's audio goes on the A track it is let go on, or a new
  one (`edits::place_source_audio`). A track head drags to reorder its kind's rows
  (`edits::move_track`, refused across kinds by `geom::reorder_refusal`), and its menu
  renames and deletes overlay and audio tracks. Labels keep out of each other's way
  from the rows' measured width: `geom::place_marks` stacks markers closer than
  `CLUSTER_PX` and gives each stack's first marker the room up to the next stack (its
  name cut short with a CSS ellipsis, left out under `MIN_LABEL_PX`, "+N" for the rest),
  `geom::cut_room` gives a cut badge half the gap each side, and a clip too narrow to
  name draws none; hover and tooltips show the whole name. A scene clip's own audio is never
  stored ([ADR-0216](../../docs/adr/0216-a-scene-clips-audio-is-drawn-linked-under-it.md)):
  `wire::heard_in` finds the sources a scene is heard through when shown, and
  `view_of` draws a read-only `TrackKind::Linked` row per video track whose clips keep
  their scene clips' IDs, so a press on one grabs the scene clip. The play head is the
  runner's while the open show is the running one, else the panel's `cursor` (where Play
  starts, [ADR-0215](../../docs/adr/0215-the-edit-views-ruler-moves-the-play-head.md)):
  `ShowPanel::move_head` seeks a running show or moves the cursor, and Play then seeks
  to it. The Run view's notes are the note of the bookmark the show is at (`run::notes`),
  split into lines to say and `*directions*` (`run::paragraphs`), and the run of show
  marks each bookmark done, NOW or NEXT. Files arrive as a browser drop's `text/uri-list`
  (`drop::dropped_paths`) or as the desktop app's `host::on_file_drop`; **one batch per
  drop** makes each file's "Show media" folder, media source, scene and item
  (`drop::plan_drop`, reusing a file's scene or source when it is there already) and
  ends with the `show.set`, so a drop is one undo step too. A dropped video or audio
  file's length (`edit::drops::media_length_ms`) is unknown until the engine reports
  media durations, so it takes the show's image length for now. Run buttons send one
  action each (`ShowPanel::send`, `wire::action_of`); Lock, the Next monitor and "+
  Overlay track" are the panel's own state or a `show.set`. The Next monitor
  (`NextPane`) is the canvas's `Monitor` of the scene `run::next_picture` names, as a
  still picture (a one-frame stream closed once it is drawn, opened again when Next
  changes) or a moving one, shown beside the canvas only while the open show runs in
  the Run view outside studio mode (`next_monitor_shown`). Times on screen are
  `Viewport` maths (`time.rs`) and positions `geom.rs`'s, placed with `style:`
  properties, which the page's CSP allows. Its colours are `style.css`'s `--show-*`
  tokens.
- **The Properties dialog** (`source_properties.rs`) is one dialog for the source and
  its filters (#1219, `filters::PropertiesAndFilters`): the source's picture on top
  (`device_preview::SourcePreview`: the draft of a capture kind, else the saved source
  by its ID), then a Settings | Filters segmented control. Settings holds the name and
  the same form, on a draft instead of the stored settings; Filters holds the source's
  filter chains (the Filters panel's rows, whose click picks a filter, the first picked
  on entering) and Add filter beside the picked filter's pane, as the Filters window
  draws it. The draft's pane stays mounted while Filters shows, so nothing typed is
  lost. Filter edits apply at once and the dialog keeps a `FilterUndo`, a log of
  each one it sends, so Cancel puts back each one it sent and OK keeps them. OK sends only what the user changed since the dialog
  opened, so another client's edit meanwhile stays: a rename (unless the name is blank
  or as it opened) and one `source.set_settings` with each changed value and `null` for
  each one the draft dropped (`draft_patch`), as one batch, and closes once the engine
  accepts it. Meanwhile each setting the kind marks `live` shows on output as it is
  edited ([ADR-0091](../../docs/adr/0091-source-settings-as-live-values.md)): the
  dialog's first change to one opens a gesture, and each change sends `live.set` with a
  `source.set_settings` of every live setting changed since it opened, plus any it sent
  before, which may be back at its first value (`live_patch`, tested natively). With a
  gesture open, OK's batch carries `ends_gesture`, so it is one undo step.
  Cancel, Escape and the backdrop drop the draft and send `live.cancel` (as does any close
  but a committing OK), so the output shows the stored values again and nothing
  is saved; Defaults empties it, and shows that live too. Enter in a
  field blurs it before pressing OK, so the field's `change` reaches the draft first.
  A double click on
  an item and Properties… in the item menus open it for the item's source; a nested
  scene's item opens the scene's Properties dialog instead. A display, window, webcam or
  Spout source shows a live picture above the name (`device_preview.rs`, DL-02): a
  `preview.subscribe` stream of the draft source (`source`, 0.49, small at 15 fps) on a
  channel from the canvas's taps (`canvas/taps.rs`, numbered from 2³¹ so none is the
  canvas's), drawn by the canvas's `Screen`. It follows the settings the capture reads
  (a webcam's `device`, a display's or window's `target` and `show_cursor`, a Spout
  source's `target` and `alpha`): a change
  closes the stream and opens the next on a new channel, and closing the dialog closes
  it. A window source with no window picked says to pick one; an engine that refuses or
  ends the stream shows why. A Phone camera source's dialog has Connect a phone above
  its settings (`panels/phone_camera.rs`, see *Phone camera* above).
- **The scene Properties dialog** (`scene_properties.rs`) opens from a double click on a
  scene row, the row menu's Properties…, the canvas margin's Scene properties… and a
  nested scene's item. It edits a draft of the name, Transition in and out, the
  hotkey, the Background color, Show in multiview, Include its audio when nested, Keep
  warm (hidden on a keyframe scene) and the camera: the hotkey field takes the next key press as a chord (the modifiers in the
  protocol's order, then the key's `code`; Backspace or Delete clears it, Tab,
  Escape and Enter keep their dialog meaning). OK sends what changed as one batch:
  `scene.rename`, `scene.set_transitions`, `scene.set_meta` (the scene's labels, icon,
  colour and favourite kept as the collection has them at OK), `scene.set_options` (the
  nested audio switch, the background and Keep warm, [ADR-0089](../../docs/adr/0089-scene-options-and-nested-audio.md)),
  and `hotkey.clear` of the old chord before
  `hotkey.set` of the new one, bound to a `scene.switch` with the preset the old binding
  named (none for a first hotkey). A chord bound already, or a background that isn't
  `#rrggbb` or `#rrggbbaa`, is refused before sending, the chord with what it runs.
  The background is a colour swatch, which keeps an alpha the text gives, beside the
  text, blank for none; a keyframe scene's shows its parent's and is disabled. The scene's hotkey is the first binding
  whose action switches to it. Defaults clears the overrides, the hotkey and the
  background and checks both switches, keeping the camera. Below the audio switch, a 3D
  camera check gives the scene a camera ([ADR-0094](../../docs/adr/0094-scene-cameras.md)),
  starting from `SceneCamera::framing`, with its position, target, field of view, roll
  and Nearest on top as fields in one column under Camera and Rendering headings (each
  label on the row of its control, the check in front of its text); OK sends it as `scene.set_camera`, refused first when
  `SceneCamera::validate` would refuse it. On a keyframe scene the check is Own camera,
  an override that starts from the parent's camera, or from the framing camera when the
  parent is 2D (`camera_start`, [ADR-0128](../../docs/adr/0128-moves-between-2d-and-3d-glide.md)). A note warns when items already have depth or angles
  (`has_3d_items`). Under the camera, a Depth of field check (`depth_of_field`) focuses
  on the camera's target with a 6 px blur and autofocus on, and shows an Autofocus check
  ([ADR-0176](../../docs/adr/0176-controllers-and-live-data-drive-scene-cameras.md)), a
  Real lens check (`real_lens`, the camera's `fixed_aperture`, turned on or off keeping
  the blur it draws with,
  [ADR-0223](../../docs/adr/0223-a-camera-with-a-fixed-aperture-blurs-like-a-real-lens.md)),
  Focus distance and Aperture (blur), and Focus
  on selection (`focus_on`) sets the focus to the selected item's distance along the
  view ([ADR-0108](../../docs/adr/0108-camera-depth-of-field.md)).
  With a camera on, a scene's own dialog shows `CameraMoves`
  ([ADR-0113](../../docs/adr/0113-camera-motion-and-follow-pointer.md)): Follow pointer,
  a note (`follow_note`) naming the capture whose `follow_pointer` filter moves the
  camera, with Open its filter, or saying how to add one, with Add Follow pointer…, which
  opens Add filter on the scene's first display or window capture (`followable`)
  ([ADR-0120](../../docs/adr/0120-follow-pointer-is-a-filter.md)); and
  Camera motion, under its own heading, a list of the camera's modifiers with the Inspector's kinds but audio (a camera hears nothing) and DAW data (set over the protocol), MIDI included with its Input ([ADR-0176](../../docs/adr/0176-controllers-and-live-data-drive-scene-cameras.md), `camera_kind`), on Pan and Tilt too, and fields
  (`motion.rs`'s `Param`, `sized_kind`), where + Add camera motion starts a slow wiggle
  on the position's x. The list is a draft field, which OK sends as
  `scene.set_camera_motion`, refused first when `check_camera_motion` would refuse it.
  A keyframe scene shows neither, since it draws its parent's. A scene's own dialog
  that isn't a group's has a Reflections check under Output, sent in `scene.set_options`,
  whose info tip says what reflects what inside a reflection probe's box, and that with
  Screen-space reflections turned on in Settings › 3D rendering models also reflect what
  is on screen
  ([ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)
  decisions 2 and 4). Every dialog but a keyframe scene's has a Resolution row of two
  number fields, placeholder Auto, sent as `resolution` in `scene.set_options` when both
  are typed (16 to 4096, `SCENE_RESOLUTION_SIDES`) and cleared when both are blank, one
  alone or a side out of range refused by `scene_edits`
  ([ADR-0298](../../docs/adr/0298-a-scene-can-be-drawn-with-pixels-of-its-own.md)), and a
  Size row before it, the same two fields (placeholder Canvas) sent as `size`
  ([ADR-0306](../../docs/adr/0306-a-scene-can-have-a-size-of-its-own.md)); while the
  canvas shows a scene with a size, it outlines the box of that size, centred, under the
  item boxes and dims what is outside it (`size_box`), and `Collection::source_size`
  gives a scene source its scene's size (`scene_size`, a 3D scene's too, whose camera
  sees the same box,
  [ADR-0316](../../docs/adr/0316-a-nested-3d-scene-is-drawn-at-its-own-size.md)) before
  the canvas's. A
  group's dialog has a
  Share the 3D space check, sent in `scene.set_options`, and a scene's own camera, when
  the scene places a group, a Moves with picker under Roll (`anchor_choices`: Nothing,
  or each item placing a group, "(flat)" while it doesn't share the space), sent after
  the camera as `scene.set_camera_anchor`
  ([ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md)); its note
  says it is ignored while the camera follows the pointer or the group is flat, and a
  stored anchor naming no group placed in the scene is listed as "(ignored)", kept but
  ignored.
  Duplicate scene copies the scene's options and camera with it, and its camera motion
  and the group item its camera rides with (ADR-0164), as the copy of that item;
  the follow camera, a filter on the item it follows, goes with the copy of that item. As in the source Properties dialog
  (`PropertiesAndFilters`), its Filters segment lists the scene's video chain (a
  keyframe shows its parent's), whose rows pick a filter whose settings show beside
  them; filter edits apply at once and Cancel puts them back.
- **Filters** ([UI features › filters](../../docs/UI-FEATURES.md#filters)). The
  Filters panel shows the primary selected item's source's chains (ADR-0026): video
  unless the source is audio-only, audio when it has a mixer channel and isn't a
  nested scene. Each row's eye sends `filter.set_enabled`, its × `filter.remove`, and a
  drag within its chain `filter.reorder` (the tree rows' pointer drag). Its summary and
  its settings come from the kind's descriptor, read once per kind and kept; a kind the
  engine doesn't describe shows its name alone. A filter with three settings or fewer
  opens the properties form under its row, any other opens the Filters window (the
  segmented scope switcher from `window_scopes`, each scope with its filter count, the chain on the left over a bar of
  Add filter…, Remove filter, Move up and Move down, and on the right the owner's
  picture (`SavedPreview` of `shown_by`: the source, or the scene of a scene's or an
  item's chain) over the selected filter's settings, with its switch and a ⋯ menu of
  Defaults and Remove, over an undimmed canvas, with only Close),
  as the panel's head button does, and a double-click always does: in the
  Filters panel, the panel opens the window on
  the row the double-click's first click landed on (`double_click_target`, within
  800 ms), as that click's fold can scroll the row from under the second, which
  toggles nothing, and a first click anywhere else in the panel forgets that row (#984);
  each field's change is a one-parameter
  `filter.set_settings`. The window applies every change at once, each an undo step,
  and Close, Escape, × and the backdrop only close it: Ctrl+Z and Ctrl+Shift+Z (or
  Ctrl+Y) send `history.undo` and `history.redo` from it, but in a text, number or
  select field, which keeps its own, and the footer says so. The Add filter dialog over
  it adds a filter the window then shows (`landed`). The Properties dialogs, whose
  Cancel does put filter edits back, note each one they send (`FilterDialogs::sent`)
  and on Cancel send one batch (`window_restore`) from those notes and each chain as it
  opened: a filter added removed, one removed added back where it was, a chain
  reordered put back in order, each setting sent and each switch pressed put back,
  including those whose change the engine hasn't reported yet; what another client
  changed stays, but for the settings of a filter the dialog also edited. An item's
  effects in a keyframe that followed the item's own as it opened
  (`following_keyframes`, ADR-0088) are not put back filter by filter: the first edit
  there gave the keyframe its own effects, so the batch clears that override
  (`item.clear_override` of `effects`), which drops every edit made there meanwhile, and
  the keyframe follows the item again (#1028). An
  edit that fails after the window, or the row edited in place, has closed shows in the
  problem bar. Defaults resets each setting but a scene input's scene. The Add filter
  dialog offers `kind.list`'s filter kinds for the source's chains under the prototype's
  groups, names and hints for the kinds it knows, and sends `filter.add` with an ID from
  `fresh_id`; the new filter opens in place, or in the Filters window when it has more
  than three settings or isn't described yet. Added from the open window, any filter
  is selected there instead (`landed`). Edit filters… in the item menus selects the item and opens its
  Properties on Filters (`PropertiesDialog::open_filters`), or the panel for a source
  the dialog doesn't show. Names come from the prototype's catalogue, then `kind.list`, then the kind's ID.
  A filter whose kind `kind.list` marks quarantined (ADR-0087: an effect-pack kind a GPU
  device loss was blamed on, bypassed) shows a "quarantined" badge and a Re-enable
  button that sends `effect.enable` (`Studio::enable_effect`); its badge goes once
  `kind.list` no longer marks it.
  A custom shader (#1232) is an effect pack the UI writes itself: Add filter's Custom
  shader, last under Effect packs for an owner with a video chain, writes the template
  with `pack.write` as the first `custom-<n>` that `pack.list` doesn't have, adds a
  filter of its kind `custom-<n>/shader`, and opens the Filters window with the shader
  editor over it (`FilterDialogs::shader`). If the add fails, it deletes that pack
  again. A custom shader's filter always opens the Filters window, where its pane has
  Edit shader…, which reads the pack with `pack.read` and opens only a pack of
  `effect.toml` and `shader.wgsl`. The shader file is the whole of it: its `// @name`
  line and `// @param` lines make the manifest, so one file is edited, and an agent that
  follows the MCP guidance writes a pack the editor opens. The text shows in colour
  (#1295) without a code-editor dependency: `highlight`, a small WGSL tokenizer (not a
  parser; the engine reports what doesn't compile), splits it into runs, which a
  `<pre>` draws under the textarea in the same font, padding and box. The textarea's
  own text is transparent, with a visible caret and selection, and its scroll moves the
  copy. A change compiles 400 ms after
  the last keystroke, with `pack.write`: an annotation's problem is reported with its
  line before anything is sent, the engine's names its line in `shader.wgsl`, and the
  engine keeps drawing the last version that loaded. A write that loads drops the
  kind's cached descriptor and reads it and `kind.list` again (no event reports a
  changed kind), so the form and the name follow the shader. Closing never drops a
  change unsaid (`closing`): Done, × or Escape sends a change still waiting and closes
  once it loads, and text that doesn't compile keeps the editor open with Close anyway.
  It shows a quarantine (ADR-0087) with Re-enable, since a new version doesn't lift it.
  A Properties dialog's Cancel fits each settings patch to the kind as described now
  (`fit_restore`, `fit_settings`), since the shader can drop or retype a setting the
  dialog sent and the engine refuses a batch with one such key. Cancel doesn't reach
  the disk: a written pack stays. Each `// @renamed <old> <new>` line raises the
  manifest's version by one and adds the pair to `renames` (`Declared::version`,
  ADR-0025). The engine moves every filter of the pack's kind through the renames when
  the new version loads (#1353), so a filter left on the pack keeps its value under the
  new ID; the template asks that no `@renamed` line be deleted, since each is a version.
  Save as pack… writes the shader under a pack ID the person types (`save_as_problem`
  checks it against `pack.list`) and moves only the filter being edited to the new
  kind (`move_to_kind`: a remove and an add in its place, one batch, its settings
  carried through the renames and fitted to the new kind's descriptor, since the engine
  refuses a key the kind doesn't declare); the old pack
  stays for any other filter of it, and the window opens the editor on the new one.
  The coloured copy is sized to the textarea's box inside its scrollbars, through
  CSSOM (the page's CSP refuses a style attribute), so the two scroll as far.
  A shader source (ADR-0135) is written the same way: Add source's Shader type
  (`NEW_SHADER`) calls `custom_shader::write_new` with `Mode::Source`, adds a source of
  the new kind and opens its Properties dialog with the editor over it
  (`PropertiesDialog::open_shader`); if the add fails, it deletes that pack again. Its
  manifest (`source_toml`) is one `[[source]] shader` with one pass, `previous`, whose
  inputs come from `@feedback`, `@audio` and the `scene` settings, and `@size` its
  default size. `custom_shader::open` opens a pack as a source when its manifest has a
  `[[source]]` table. The Properties dialog of a custom shader source has Edit shader…;
  a source has no Save as pack….
  A Shadertoy shader (text defining `void mainImage(…)`, `is_shadertoy`, ADR-0301) is
  written for a source as `shader.glsl` (`GLSL_FILE`, `source_toml_of`), and a filter
  refuses it; its `// @iChannel<n> <name>` lines (`Declared::channels`, `previous`,
  `audio`, `daw` or a `scene` setting) are the pass's inputs in channel order, an unnamed
  channel an empty name. `open` reads `shader.glsl` as it reads `shader.wgsl`, and
  `error_line` finds a line in either. A source's `// @mouse` line (`Declared::mouse`)
  and `// @key <code> "Label"` lines (`Declared::keys`) become its `mouse` and `keys`
  (ADR-0297), and `// @iChannel<n> keyboard` reads the declared keys.
  The shader library (ADR-0302, `shader_library.rs`) is the editor's Library…: built-in
  shaders, one file each under `shaders/library/<category>/<id>.wgsl` and one row of
  `ENTRIES`, whose category says filter or source, shown by `LibraryPanel` in place of
  the text as cards with their preview (`shaders/shader-previews/<id>.png`, copied into
  the bundle by trunk), name and description (the comment paragraph after `// @name`).
  Picking a card hands its text to the editor's change path, so the pack is written and
  the canvas shows it; Cancel puts back the text from before, and a shader that is still
  the template opens on the library (`is_template`). Save to library… writes the text,
  its `// @name` set to the name given (`with_name`), as pack `library-<slug>`
  (`user_pack`), asking before it replaces one; User lists those packs' kinds of the
  editor's mode (`user_entries`), reads one with `pack.read` and deletes one with
  `pack.delete`. While a source's shader has `// @audio`, `HearsPicker` sets its `audio`
  and `audio_source` together (`Hears::patch`). The tests check every entry's
  annotations and description and keep `shaders/packs.snap`, the manifests
  `jstream-effects` loads and draws every entry from.
  An FX button (the Outputs panel's rows, the Mixer's master card or strip) picks the program
  output's chain (owner `master`) or an output's (ADR-0080) instead, and shows the
  panel; the same rows and dialogs edit it with that owner. Both chains show, and the
  virtual camera, which has no sound, has a video chain only. The Add filter dialog
  won't add a kind whose settings name a scene, a source or a bus there (`refers`:
  the engine refuses those references yet), though one that names a file, such as
  Apply LUT, goes on them as on any chain, and, for an output whose video
  chain is empty, reads `output.status` and states what its first video filter costs
  (`first_video_cost`, ADR-0080 §3): its own GPU pass and encoder session, with the
  encoder sessions in use now, or for the virtual camera, which opens no encoder
  session, a GPU pass only, from its next start if it runs. A scene's chain (owner `scene`, ADR-0065) shows while no
  item is selected, for the selected scene, or a keyframe's parent, since a keyframe has
  none of its own; the canvas margin's Edit scene filters… picks it as an FX button does
  (`show_filters`), and a scene row's Edit filters… opens Scene properties on Filters. It is a video chain, and the
  Add filter dialog's Uses the scene picker on it offers only the scenes whose picture
  doesn't hold the scene by nesting or as a keyframe; the engine refuses other cycles.
  Selecting another item or scene goes back to the selection's chains. Under the selected item's source's chains, the panel shows the
  item's own effects (owner `item`, ADR-0065), a video chain for an item whose source has
  a picture, with the same rows and dialogs; `Collection::chains` reads them from
  `ItemInfo.effects`, and their Uses the scene picker leaves out the scenes whose
  picture holds the item's scene. In a keyframe scene that shows the item they are its
  effects as the keyframe shows them (owner `keyframe`,
  [ADR-0088](../../docs/adr/0088-keyframe-scenes-override-item-effects.md),
  `effects_owner`): the item's own until a change there, which the engine applies to a
  copy of them, gives the keyframe its own; a note says which, and Follow the item sends
  `item.clear_override` of `effects`. Their Uses the scene picker leaves out the scenes
  whose picture holds the keyframe. The UI calls these item filters: with an item
  selected, the panel's "Source | This item" segmented control picks which list shows,
  and its header note and Open the Filters window follow it. Under an item's own
  filters, an "Over the canvas" toggle row (`EffectsSpaceCheck`, a switch) sends
  `item.set_effects_space`
  ([ADR-0106](../../docs/adr/0106-item-effects-in-canvas-space.md)), so they run
  after the item is placed. It isn't shown under a keyframe's, since the space
  belongs to the item in every scene. The Add filter dialog lists the vignette, scanlines, hologram, bloom and border
  under Style. A kind with presets (`filter_presets.rs`: the vignette's Subtle, Cinematic
  and Spotlight, the border's Card, Neon and Broadcast frame, the scanlines' Monitor, CRT
  and Film grain, the hologram's Transmission, Steady, Broken signal and Amber) has a Preset select above its form in the Filters window, which sets the
  preset's values and every other setting back to its default in one `filter.set_settings`.
- **The shell** is the header bar over the workspace. When the desktop app's launch
  check finds a newer release, a dismissable notice sits under the header (`updates.rs`).
  A failed call shows in a
  dismissable bar. A confirmation, such as "Added a reference…" after a placement of
  an existing source or a duplicate, shows in the toast (`Studio::notify`, or
  `apply_noting` once a batch is applied): one at a time, bottom centre, gone after
  4.5 s, a new one replacing it. A toast with buttons (`Studio::notify_with`, a saved
  screenshot's Open and Show in folder) stays 10 s, and a button hides it. The look follows the UI prototype ([UI features](../../docs/UI-FEATURES.md)): dark only, with the
  prototype's palette as CSS variables in `style.css`. Menus, dialogs and the secondary
  panels share one design language on top of it: colour roles, buttons, menu anatomy,
  type and controls ([UI design language](../../docs/UI-DESIGN.md)); a menu item that
  deletes is built with `Entry::danger` and reads red. Dialogs share one shell (three
  widths, a 56 px header, a body that fades out above one footer), and their forms one
  property grid: a setting descriptor's field (`.field.prop`) lays itself out, other forms
  use `.prop-grid`, and the details that don't fit a setting's one helper line go behind
  `dialog::Info`'s (i). Tabs come in two levels: a panel strip's, and inside a panel or
  dialog a segmented control (`.segmented`, the Inspector's tabs and the Filters
  window's scopes); a dialog's pages are a rail of 32 px items. The fonts are IBM Plex Sans and
  Mono, bundled in `fonts/` under the SIL OFL 1.1 and served from the page's own origin,
  since its policy loads fonts from nowhere else
  ([ADR-0077](../../docs/adr/0077-bundle-ibm-plex-fonts.md)). They show with
  `font-display: swap`, so the system font stands in until they load.
- **The workspace** follows the prototype's dock
  ([UI features › docking](../../docs/UI-FEATURES.md#docking)): zones nest around
  the canvas, outer columns, full-width top and bottom, sidebars, and above and below
  the canvas. Each outer edge holds bands (`dock::Edge`, `Zone::Bottom(n)` and so on, 0
  nearest the canvas) as many as are in use: `EdgeView` draws them outwards and, while
  a panel is dragged, one more past the last, laid over the edge (`.new-band`), whose
  drop `Arrangement::state_mut` makes the next band; `Arrangement::tidy` removes an
  emptied band after every change and moves the outer ones in. A zone stacks groups (columns top to bottom, rows side by side); a group
  shows one panel with its title, or tabs. Panels are the prototype's eleven: Scenes,
  Sources (`Sources`), the Inspector (`Inspector`), Arrange (the prototype's
  Transform), Filters, Live chat, Stream stats, Audio mixer, Outputs, Agent activity and
  Transitions (`StudioMode`), and beyond it Channels, Sequence and Show; `panel_view` maps each to its component, and a new panel
  adds a `PanelId` and a line there. Live chat waits on the engine (YouTube sign-in),
  so it is an empty state that says what it waits on, and is in no built-in layout. Stream stats
  (`panels/stats.rs`) shows one output's live stats from `stats.tick`'s `outputs`
  (protocol 0.57): the output picked in its menu, else the first running stream, the
  first running output, then the first stream. It reads the outputs and profiles as
  the Outputs panel does, keeps the last 120 `kbps` readings of each listed output for
  the bitrate chart (an output a tick leaves out, or whose uptime went down, starts
  over), and shows the YouTube-only tiles not at all. Hovering the chart picks the
  nearest reading and draws a vertical line, a dot centred on the reading (8 px with a
  2 px ring, as the prototype's) and a tooltip inside the plot ("2.65 Mbps · 14 s
  ago", or "now", hidden from screen readers, which read the chart's label), anchored
  left in the chart's left 30%, right in its right 30% and centred between, as the
  prototype's; a drag on the chart still scrolls vertically; the dot and tooltip are
  placed with `style:` properties, which the page's CSP allows where a `style`
  attribute is refused.
  Agent activity (`panels/agent.rs`) lists what agents did from the engine's
  `activity.list` ([ADR-0083](../../docs/adr/0083-activity-log-over-the-protocol.md)),
  leaving out JStream's own UIs and the desktop app's global hotkeys, and asks again after each `state.changed`,
  `studio.changed`, `output.state_changed`, `live.ended` and `events.dropped`, and every
  5 seconds. It shows the calls in runs under a heading of how long ago (`by_time`,
  tested natively), each with the agent's name on the right. Its Clear button empties only the list shown: `ActivityCleared`, kept by
  the shell, marks the newest entry's `seq`, and the panel asks only after it, so the
  list stays clear across tab switches while the engine's log is untouched; the
  Live layout shows Stream stats, Outputs and it as tabs in one group. The
  panels' own `h2` headings are hidden, since the tab is the title. Narrow windows
  stack the zones, without splitters.
  - Each group keeps every tab's panel mounted and hides the inactive ones, so a tab
    switch keeps a panel's state; moving a panel to another group mounts it afresh.
  - A tab drags with pointer events, not HTML drag and drop, which desktop webviews
    can intercept for file drops. Once a press moves 4 pixels it is a drag: empty zones
    show their "Drop here" placeholders, and the element under the pointer, through its
    `data-drop` attributes, names the target: a tab strip (join that group), half of a
    group's body (a new group before or after it) or a zone (a new group at its end).
    Escape cancels. A tab keeps the arrow pointer, as a title does; the grabbing hand
    shows only while it drags.
  - Splitters and dividers capture the pointer while they drag. Zone sizes and group
    weights are set through the CSS object model, which the page's policy allows,
    unlike `style` attributes. After every dock change the workspace fires a window
    `resize`, which the canvas measures itself on.
  - The dock is kept in the browser's storage (`jstream.dock`) after every change and
    read back when the workspace opens; a stored dock that doesn't parse is ignored.
  - It is also kept in the engine's UI settings under `workspace.dock`
    (`ui_settings.rs`, [ADR-0084](../../docs/adr/0084-ui-settings-kept-by-the-server.md)),
    so the desktop app and every browser of one engine show the same layout. When the
    workspace opens it shows the browser's copy, then reads the server's
    (`ui_settings.get`), and `ui_settings::first_step` decides what happens next. The
    browser also keeps the dock it last read from or sent to the server
    (`jstream.dock.shared`), so it knows when its own copy holds a change the server
    never got (the page closed within the send delay, or the server couldn't be
    reached): that copy is sent. Otherwise the server's dock is shown, or the browser's
    is sent when the server keeps none. A dock this UI can't read is left alone until
    the person changes theirs, so an older UI never overwrites a newer one's just by
    opening. Nothing is sent before that answer. After that each change is sent
    (`ui_settings.set`) once the dock has stayed the same for 500 ms, since a splitter
    drag changes it on every move, and a dock just read from the server isn't sent back.
    A session with no server in front answers `unsupported`, and the browser alone keeps
    the dock. Another open client picks up a change the next time its workspace opens.
- **The header** keeps its own copy of the outputs, as the outputs panel does (both
  re-read on `state.changed` and `events.dropped` and follow `output.state_changed`),
  plus `Studio::keys_changed`, which the panel bumps after a stream key is set or
  cleared, since no event reports that. Go Live and End stream are described under
  Outputs. Record starts every stopped or failed recording output and, while any runs,
  becomes "Stop recording", which stops them; with no recording output it is disabled.
  The stats readout reads "60 fps · 0 dropped · CPU 3% · GPU 41%" from `stats.tick`. The dropped
  count is captured, rendered and encoded frames dropped in the intervals that began with
  an output running (the tick's `outputs` not empty, or an active virtual camera
  output, which `stats.tick` doesn't list: `vcam_feeding`, #1698), counted from when outputs began
  running after none did, and shown only while one runs: what drops while only previews
  use the pipeline is no stream's loss (#1690). A tick of an engine restart counts
  nothing. The frame rate and CPU (`Load`) come from
  the last two ticks' `load` (protocol 0.48): program frames over the elapsed time,
  shown only while the program drew some, and CPU time over the elapsed time and the
  logical CPUs, "<1%" below half a percent, left out when the engine reads none. The
  GPU share is the last tick's `gpu_permille` (protocol 0.216) as it comes, since the
  engine reads it over the interval itself: "<1%" below half a percent, left out when
  the engine reads none (every host but Windows). Undo and
  Redo in the Edit menu call `history.undo` and `history.redo`, like the canvas's
  buttons. A failed call shows in the shell's problem bar. The menus close on Escape
  or on a press anywhere outside them. The Help menu's entries are links to the
  project's pages on GitHub, opened in a new tab (the desktop app hands them to the
  system browser), then Check for updates and About JStream. Check for updates is
  [`updates.rs`](src/updates.rs), on only in the desktop app (in a browser it is off,
  with the tooltip "Available in the desktop app"), File › Settings…, Video settings…
  and Plugins… open [`settings.rs`](src/settings.rs), whose Video page is
  [`video_settings.rs`](src/video_settings.rs), all described under
  [Purpose](#purpose). The About dialog's version is the workspace's
  (`jstream-ui` takes `version.workspace`, as the apps do), its build the `GITHUB_SHA`
  CI built it with (`option_env!`, so a local build says "local build"), and its
  protocol the session's `welcome`. Below the licence it lists each codec
  `codec.downloads` reports installed, Cisco's OpenH264 on Linux, with its name and
  version, Cisco's notice and licence link, and the licence's full text, folded, since
  Cisco's licence asks for them wherever the app presents licensing information (#1119);
  it reads the list each time it opens, and shows nothing while none is installed or
  from an engine older than 0.69. The brand mark, the favicon and the dialog show the
  bundle's `icon.png` (see [Build](#build)).
- **Outputs.** The panel reads the outputs, encoder profiles, video mixes, buses and scenes with `state.get`, then
  each output's `output.status`, and re-reads them on `state.changed` and
  `events.dropped`; `output.state_changed` updates one output's state in place (and a
  recording's file, which the `active` one names, protocol 0.201, and a failed one's
  `reason`, protocol 0.217, which any other state clears), and a
  read that one arrived during is made again rather than applied, so a row never steps
  back to an older state. Since
  #1206 the dock is a compact list: the header has the health (a dot and a word, the
  detail on hover; it sums `stats.tick`'s drop totals over the last five ticks,
  counting an interval only when it began with an output running (an active virtual
  camera included, #1698) and reading "Idle"
  while none runs, so a preview's drops never show as a stream's (#1690), and a `seq`
  that doesn't increase or a total that shrinks, an engine restart, starts it over), Start all and, while any output runs, Stop all (`all_outputs`: every stopped
  output that can start, of any kind, and every running one). The program output's row ("master") comes
  first, then a row per output with its kind icon, ID, a summary (host, file name or
  "Webcam", then the encoder's name), a ⚠ for a cleartext key, its state badge, Start or
  Stop, an "FX N" button counting that chain's filters, which shows the chain in the
  Filters panel, and a ⋯ menu (Settings…, Duplicate, Delete…, also on a right-click).
  A running row's second line is its bitrate, drops and uptime from `stats.tick`'s
  `outputs` (`live_line`). Duplicate reads the outputs again, picks the first free
  `output-N` and sends one batch (`duplicate_edits`: the create, the encoder, mix and
  bus, and each filter's `filter.add` with its settings; a folder recording's copy
  records into the same folder, and a one-file recording's (`NewKind::RecordFile`, from a
  client older than 0.200) gets a free path beside the original's, `copy_path`; never the stream key), then opens the copy's
  settings. Delete… asks first and is off while the output runs.
  An output's settings dialog (Settings…, a double-click, or "+ Add output" with a kind
  picker and a Name field) edits a draft (`OutputDraft`) on a property grid (C16) and
  applies nothing until Save (Add for a new one), which
  send what changed as one batch (`draft_edits`: `output.create` first for a new one,
  then `output.set_target` or `output.set_path` (#1072), `output.set_encoder`,
  `output.set_video_mix`, `output.set_audio_buses`), then the key action
  (`send_settings`). A new output takes the name typed as its ID (`name_problem` checks it as it is typed, and
  `send_settings` against the engine's list at send time); if its key
  is refused after the create, Add again sets only the key on it. While the dialog is
  open, another client's change reaches the fields still as the dialog started them
  (`OutputDraft::reseed`). A running output's target and bus are off, as the engine
  refuses those moves; a new mix or encoder applies when it starts again. In the
  desktop app a recording's folder has a Browse… button, opening a folder dialog (a
  folder recording may leave it empty for the engine's own, `NewKind::needs_target`,
  ADR-0262), and a one-file recording's path one opening a save dialog for an `.mp4`.
  For an empty folder the row, its tooltip and the help name the folder a `record`
  output's `output.status` reported as `recordings_folder` (`own_folder`, protocol
  0.201), and never guess a platform's Videos or Movies; a running recording's row
  shows the file it writes (`describe_row`). A
  recording with no profile of its own shows "Last recording's" as its encoder
  (`encoder_name`), since it records with the last recording's encoding. The Video section has an Edit… link (named Edit mix…) and the Encoder section
  one (Edit encoder…), each only while a mix or profile is picked, and New… (New
  encoder…), which open the Encoders & mixes dialog
  (`encoders.rs`) on that mix or profile or on a new one (`LibraryPick`). That dialog
  lists the profiles and mixes in a rail on the left, each row with a short summary
  (`encoder_short`, `mix_short`), an icon + per group (New encoder, New video mix) and an
  empty text for a group with none, and edits the one picked on the right under its name
  and the whole of it (`encoder_summary`, `mix_summary`), as property-grid rows; the
  form's Delete, Cancel and Save are the dialog's sticky footer, so the libraries
  footer's Close shows only while no form is open (`form_open`: nothing picked, or a
  pick the engine doesn't list, deleted or still saving). Save makes one (`encoder.create`,
  `video_mix.create`, with the first free `enc_N` or `mix_N`) or edits it
  (`encoder.update`, `video_mix.update`), and waits for the engine's answer (`SendEdit`):
  "Saving…", then "Saved." and, for a new one, picks it, or the refusal under the form
  with the draft kept; Delete closes the editor only once the engine takes it; the form checks the draft with the protocol's
  own `problem` before sending, so a refused value is named by its field and the form
  stays open. A profile has the codec (H.264, HEVC, AV1), CBR or VBR with its peak, the
  keyframe interval, the hardware preference and the AAC rate; a mix has its input
  (program, preview or a scene, groups left out), a size preset (vertical 1080 × 1920
  and 720 × 1280 among them) or custom even sides, and a frame-rate divisor. Delete is
  disabled, titled with the outputs that use it, while any does, as the engine refuses
  it then. The dialog also offers a codec the engine can download on a person's request
  (`codec.downloads`, `codec_downloads.rs`,
  [ADR-0140](../../docs/adr/0140-source-types-and-decoding-scope-v3.md)), over the
  encoder editor or when nothing is picked: on Linux, Cisco's OpenH264, when it isn't
  installed and the machine has no hardware encoder for H.264 or a profile asks for
  software H.264, and the encoder form offers it under its title while the draft would
  need it and the dialog's own offer doesn't already show it (`offer_reason`), so it
  shows once. Each offer says why, that JStream downloads Cisco's own copy from
  Cisco only when asked, and shows Cisco's notice ("OpenH264 Video Codec provided by
  Cisco Systems, Inc.") with a link to Cisco's licence and a folded "Licence terms"
  holding the licence's full text (`license_text`, which Cisco's condition 4 asks the
  app to reproduce); its "Download Cisco's OpenH264 2.6.0" button sends
  `codec.download` and reads "Downloading…" until the engine answers. Once installed,
  the dialog keeps the notice, licence link and terms beside a Delete button
  (`codec.delete`). A failure, such as a file that didn't match JStream's pin, shows
  under it. An engine older than 0.69, or one that downloads nothing, shows no offer.
  The header's "Go Live" starts every stopped or failed RTMP output whose stream key is
  set, and "End stream", which replaces it while any runs, stops the running ones;
  recordings start from their own rows, Start all or the header's Record. All of them
  try every output, even after one fails, and report each failure. An RTMP output
  without a key can't be started from the panel.
  A virtual camera output (`virtual_cam`) has no target, key or encoder profile, so its
  dialog shows none of them; neither "Go live" nor "End stream" touches it. The dialog
  says what the page knows of the camera's registration. Only the desktop app knows (its global's `vcam`,
  read in `host.rs`): there an unregistered camera, or one turned off with `--no-vcam`,
  can't be started, and the dialog gives the `jstream-daemon --register-vcam` hint, which
  names the step as optional; an `outdated` one (registered, but not for a current copy
  of this version's DLL) can still be started, and its hint offers registering again,
  also optional. In a
  browser the page can't tell, so it lets the engine decide and explains its refusal:
  an unregistered camera ("is not registered") gets the full registration command, and
  an engine with no camera at all ("no virtual camera": not running on Windows or Linux,
  or the desktop app's `--no-vcam`) gets that, with no registration advice; on Windows 10 the
  sink's own reason ("it needs Windows 11") is shown as it is.
- **Pairing.** In the desktop app the Devices page starts with "Allow devices on my
  network" ([ADR-0104](../../docs/adr/0104-network-listener-over-tls.md) decision 1),
  shown only when the global has `network` and `allowNetwork`. It saves through
  `allowNetwork`, the app's own command, not `ui_settings.set`, so no engine client can
  turn it on. The app applies it at once
  ([ADR-0234](../../docs/adr/0234-network-access-applies-at-once.md)) and answers why
  not when it can't: turned on, the box stays on and says devices can't connect, and
  why (its port taken); a failed save of off puts the box back and says so. When the
  setting was on at start but the listener didn't open (`networkOpen` false), it says
  devices can't connect too. Its note says Windows may ask about its firewall. Under it,
  "Let devices find JStream on my network"
  ([ADR-0233](../../docs/adr/0233-announce-the-network-listener-on-mdns.md)), shown only
  when the global has `announce` and `setAnnounce`, saves the same way through
  `setAnnounce`, applied at once too; its note says finding JStream lets nothing
  in. Below them, a JTunnel row whose JTunnel settings… opens the JTunnel page.
  The JTunnel page holds
  "Receive from JTunnel senders" ([ADR-0123](../../docs/adr/0123-lan-inputs-jtunnel-and-visca.md)
  decisions 1 and 3), shown only when the global has `jtunnel` and `setJtunnel`: the
  switch, the accepted senders (name and `address:port`, each with a "Use this sender's
  state" checkbox, [ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)
  decision 1, off for a new sender, and Remove) and an add row. One accepted sender is
  live ([ADR-0221](../../docs/adr/0221-jtunnel-senders-are-found-on-the-mdns-group-and-one-is-live.md)), marked Live; each other one has Make live, which switches to it, and a
  sender added or accepted becomes live in place of the one before, which stays. Each change saves the whole setting through `setJtunnel`, the app's own command,
  never a protocol call; a refused change is undone and the app's reason shown (the
  page itself only asks for a name, an address and a name no other sender has). The
  app applies a saved change at once, so nothing says to restart JStream.
  Under the switch, the page names the collection's JTunnel audio (`network_audio`)
  sources, through which a sender is heard in the Mixer, or, while there is none, says so
  and offers Add JTunnel audio to the Mixer; turning receiving on or accepting a sender
  while receiving is on adds one when there is none, with every setting at its default,
  so it records the live sender ([ADR-0276](../../docs/adr/0276-audio-devices-are-sources-and-jtunnel-plays-like-a-device.md)).
  Below them, while the engine's receiver runs, "Senders on this network" lists what
  `jtunnel.senders` answers, read when the page opens and again on each
  `jtunnel.senders_changed`, each sender's name (its own text, shown as text) and
  address, with Live, Make live or Accept…. Accept… asks first, naming the sender and its
  address, what accepting lets it do (ADR-0123 §3: the first use is explicit) and which
  sender it replaces as live, and only Accept in that prompt adds it, through the same
  save. A sender accepted by its name but heard at another address (its DAW moved
  port) has Accept… too, and accepting moves it there. With the receiver off it
  says senders show while receiving is on.
  The page's Receiving section says under the switch whether it receives, which sender is live and
  whether its audio is arriving (Receiving while its played frames grow between two
  readings, No audio arriving once they stop, Waiting for audio before any arrive; a count lower than the reading before is a receiver that started again, so it reads Receiving),
  and the live sender's row shows the same. Its Statistics section, shown in a browser
  too, lists for each sender the receiver takes its sample rate, latency, lead, clock
  drift and its frames played, concealed, late and repeated and its restarts, then what
  the receiver took and turned away (MIDI and state messages, state with its use off or
  dropped, datagrams from outside the LAN or an unaccepted address, malformed, and
  unsupported audio), counted since the receiver started; with the receiver off it says
  there is nothing to count. Outside the desktop app the page says the senders are set
  in the app on the engine's machine.
  On the Devices page, below the JTunnel row, "Control PTZ cameras" (`ptz_cameras.rs`,
  [ADR-0209](../../docs/adr/0209-value-bindings-aim-ptz-cameras.md) decision 1), shown
  only when the global has `ptzCameras` and `setPtzCameras`: the switch, the cameras
  (name, address and port, transport and VISCA address, each with Edit and Remove) and
  a form that adds one or, after Edit, saves it. Each change saves the whole setting
  through `setPtzCameras`; a refused change is undone and the app's reason shown, and
  the app applies a saved one at once, so there is no restart note. The PTZ panel's
  gear and empty state open this page and scroll to it.
  Then "Accept a PTZ controller"
  ([ADR-0153](../../docs/adr/0153-ptz-controller-idle-stop-counters-and-setting.md)
  §3), shown only when the global has `ptz` and `setPtz`: the switch, the endpoints
  (address and port, transport, VISCA address and what each drives, each with Remove)
  with an add row whose target picks Program, Preview or a scene of the open
  collection, and the allowed controller addresses with their own add row. Each change
  saves the whole setting through `setPtz`, the app's own command, never a protocol
  call; a refused change is undone and the app's reason shown, and while it differs
  from the setting the app started with it says to restart JStream.
  The pairing panel ([ADR-0044](../../docs/adr/0044-pairing-remote-browsers.md))
  calls `device.list` when it opens and shows its controls only if that is served: a
  session with no server in front answers `unsupported`, and the Devices page then says
  no device can pair with this session, in a one-line callout. Its Paired devices
  section lists the devices, and "Pair a device…" opens a small dialog of its own,
  calls `pairing.start` and shows the code in 28 px mono on an inset card, with a
  countdown from its `expires_in_secs`, and how a browser uses it as three numbered
  steps (`/pair` on the host's HTTPS address), with New code and Done.
  When the answer carries `network` (a server that also listens on the local network,
  [ADR-0130](../../docs/adr/0130-browsers-keep-no-certificate-pin-v2.md)), the panel lists
  the pairing page on each of its addresses (`<url>/pair`) and the certificate's
  fingerprint, and says to continue past the
  browser's certificate warning only if the fingerprint matches. The
  code shows until the countdown ends or a device pairs: every 3 seconds the panel
  re-reads `device.list`, and a device ID that wasn't listed when the code was drawn
  means the code was used; the dialog then says "A device paired.", or that the code
  expired; a refused `pairing.start` gives its reason under a card that says to try
  New code again. A newer code replaces the shown one, and Done stops the countdown and
  closes the dialog. Each device shows its
  name and its paired and last-used dates (UTC), with a button that calls
  `device.revoke` and re-reads the list. The code is never logged or stored by the page,
  and `OpenCode`'s `Debug` form hides it.
- **Plugins** (WA1, [ADR-0069](../../docs/adr/0069-wasm-plugin-limits-and-capabilities.md),
  [ADR-0076](../../docs/adr/0076-saved-wasm-plugins-and-manifest-requests.md)). The
  Plugins section reads `plugin.list` when it opens and shows once that answers; it
  re-reads after each of its calls and on `plugin.state_changed`, `plugin.uninstalled`
  and `events.dropped`, except while the grant dialog is open (`ListGate`). The engine takes a grant to
  acknowledge the request this client was last listed
  ([ADR-0090](../../docs/adr/0090-a-grant-acknowledges-the-request-its-client-saw.md)),
  and the section makes that the request the dialog shows: a re-read waits until the
  dialog closes (failed grants included) and goes out once then, and the dialog's OK,
  and so Enter, is disabled while any list is on its way. A list sent before the dialog
  opened that answers another request for its plugin draws the dialog again with it, so
  the redraw always lands before OK can act. When the enable after a grant fails,
  for example because the plugin now asks for more or its module traps on load, the
  dialog closes, the list is read again, and the dialog opens on what it asks for now
  with the engine's reason.
  Each plugin shows its manifest's name (the plugin's own text, shown as data), its
  state with why it is off, its ID and package path, what its manifest asks for that
  isn't granted, Permissions…, Turn on (`plugin.enable`) when it is off, and Remove…,
  which opens a dialog titled "Remove plugin?" with the name quoted under it beside its
  ID and path, says the plugin stops, its grant is forgotten and its folder stays on
  disk, and sends `plugin.uninstall` only on Remove; a refusal shows above the list.
  The list is read again on `plugin.uninstalled` too, so a plugin another client
  removed goes. Install
  plugin, a medium dialog on the property grid (C18), asks for the package Folder (in the desktop app, a Browse… button opens a
  folder dialog) and an ID, suggested from the folder's name
  (`plg_<name>`, numbered when taken) until it is typed, and sends `plugin.install`
  with no grant beyond `read`; when the manifest asks for more, the grant dialog opens
  next. The grant dialog, titled "Plugin permissions" with the plugin's name quoted
  under it beside its ID and path, so a name can't pass for the dialog's own text,
  offers only what the manifest asks for: `read`, ticked and
  fixed, then each class asked for with what it lets the plugin do, each host, and,
  when it asks for folders, a box of absolute paths, one a line. Its OK sends
  `plugin.grant` with the ticked choices; for a plugin off as `needs_grant` it reads
  "Grant and turn on" and sends `plugin.enable` after it.
- **Audio plugins** ([ADR-0035](../../docs/adr/0035-clap-plugins-out-of-process.md),
  protocol 0.106). The Settings dialog's Audio page's Audio plugins section reads `plugin.clap_scan` each
  time it opens. It names the first folder searched as where to put a `.clap` file, lists
  every folder with whether it exists, the effects found and the files that failed with
  the host's reason (paths and names are shown as data), and a summary line. Rescan
  sends `plugin.clap_rescan`, which answers once the scan ends, then re-reads `kind.list`
  (`Studio::relist_kinds`) and the scan. While it runs the button reads "Scanning…" and
  ignores presses, and it keeps the focus, so Escape still closes the dialog. An engine
  that hosts no CLAP plugins gets its reason, as one sentence in an info callout, and
  no Rescan. Add filter shows an audio
  chain's Plugins group even with no CLAP kind, unless a search is typed: "No CLAP audio
  plugins found." with a link that opens the page (`SettingsDialog`).
- **Studio mode** ([ADR-0029](../../docs/adr/0029-transitions.md)).
  Studio mode is the page's (`Studio::studio_mode`, kept by the browser). On, the stage
  under the header becomes a two-up (`workspace.rs`): the canvas on the left, which
  edits the preview scene, the program monitor on the right (`canvas/monitor.rs`'s
  `Monitor` with no scene: the program mix as a `preview.subscribe` with no `scene_id`, on a channel tapped from the
  canvas's binary channel, sized for its box as the canvas's stream is and opened again
  for a new base rate or a box changed by a quarter), each under a `StageLabel`, and the
  studio controls between them (`StudioControls`). Turning it on sends
  `studio.set_preview` for the scene the canvas shows, and while it is on a new preview
  scene from `studio.changed` or `studio.get` is selected, so the canvas follows it
  (`followed_scene`); turned off, the canvas shows the program scene and follows it
  again. The engine's preview scene is left alone then: it is every client's, and the
  engine has no studio mode (ADR-0052 §4). The controls and the Transitions panel (a tab beside Outputs in
  the Editing layout, under the canvas in Live) share one state, which the shell
  provides (`provide_transitions`): the scenes (groups left out) and presets read with
  `state.get` and the studio state with `studio.get`, re-read on `state.changed` and
  `events.dropped`, with `studio.changed` taken in place (a re-read that a
  `studio.changed` overtook keeps the event's program and preview). A click on a scene
  sends `studio.set_preview`. "Transition" sends `scene.switch` for the preview scene,
  naming the preset picked under it, or none so the engine resolves it; a line under
  the buttons names the preset the engine will use and why, in the engine's order (the
  switch's, the new scene's `transition_in`, the old scene's `transition_out`, the
  default), or why the switch is off. "Cut" names a `cut` preset (the default if it is
  one), and is off when the collection has none. With "Swap" on (the default), the
  scene that was on program then goes on preview with a second `studio.set_preview`,
  as in other studio tools; the engine itself never moves preview on a switch. While a
  transition runs, the controls show an indeterminate progress bar for the
  `duration_ms` `studio.changed` reported; a cut, or program moving without a
  transition, clears it at once. The Transitions panel says where the controls are, or,
  with studio mode off, that a click on a scene puts it on program.
  The presets section is the prototype's (spec-panels.md 10): a picker listing each
  preset as "<name> — <Kind> · N ms" (a cut shows only its kind), the default marked,
  then "+ New preset…", which adds "New preset", a 500 ms ease-in-out fade (ID from its
  name, `-2`, `-3`… when taken), and picks it. Until a preset is picked the editor shows
  the one the switch names, else the selected scene's transition in, else the default.
  The editor sends each change at once, as a `transition.update` naming only what
  changed (after a kind change, the patch is against the new kind's defaults, as the
  engine applies it): Name, the kind as a Cut / Fade / Move / Stinger segmented control, and for
  every kind but a cut the duration, the kind's parameters and the easing (a custom
  curve with its drawing and four points, `curve.rs`). Under them a
  note counts the scenes that override with it ("Overrides: N in, M out."), and Make
  default and Delete show for every preset but the default. The engine's preset wins:
  each change it reports resets the fields to it. The kind's parameters come from
  `kind.list` and `kind.describe` (category `transition`), or the built-in `cut`,
  `fade`, `move` and `stinger` when the engine can't list them; enum, boolean, number and text
  parameters are editable, and a scene parameter (a stinger's scene) is a list of the
  scenes, keyframes left out, with None; others are read-only. A value the editor refuses
  is not sent.
  Each scene's `transition_in` and `transition_out` can also be set in a folded table
  under the editor. The engine runs the transitions, `move` pairing and gliding items,
  and the program preview shows them, so the page draws none itself.
- **The stream key is write-only** ([R-SEC-001](../../docs/RULES.md#R-SEC-001)). Its
  password field is not bound to a signal: the panel reads it only on save, wraps it in
  a `SecretString` at once (trimming a pasted newline), empties the field and sends
  `output.set_key`. It never stores, logs or displays the key, and the engine never
  sends it back: the panel shows only `output.status`'s `key_set`, re-read after it
  sets or clears a key, since no event reports that. Another client's key change shows
  on the next re-read.
- **Plain `rtmp://` gets a warning.** A stream output whose server URL is `rtmp://` to
  a host other than `localhost` or a loopback address shows, under its target, that
  the key is sent unencrypted and to use `rtmps://` if the service offers it
  (`cleartext_warning`, #353). The panel shows it when `output.status` reports
  `cleartext` (from 0.37, #562), so the rule is the engine's alone.
- **Mixer** ([ADR-0028](../../docs/adr/0028-audio-model-v2.md)). The panel reads
  the audio sources (those `state.get` reports with `audio`), the buses and the sends
  into a copy of its own, not `Studio`'s, and re-reads them on `state.changed` and
  `events.dropped`. It follows the prototype's layout
  ([UI features › mixer](../../docs/UI-FEATURES.md#mixer)): the master card on top, the
  channels folded under it (folded at first), then the buses under a folded Buses
  header. The master card's button shows and hides the channels and counts them; it
  has the master's short-term loudness on a bar from −60 to +6 LUFS with a marker at
  the −14 LUFS target (70% along, where the prototype draws it), the three loudness
  readings in its tooltip, and its true peak on a bar of the same scale, with a
  warning over 0 dBTP ("safe" is the bar's tooltip). Both bars fill green to amber to
  red along the whole track: `spread` sizes the fill's gradient to the track, set as
  its `background-size` with a `style:` property. Its icon buttons (C20) are Hear,
  the funnel and ⋯. Hear (headphones, named "Hear: off" and so on) is the master's
  monitor (`bus.set_monitor`, D22): a click turns one on at the default output after
  FX, and later clicks switch it between after and before FX on the same device. The
  ⋯ menu picks Off, After FX or Before FX by name and resets the integrated loudness
  (`audio.reset_loudness`). The funnel counts the master chain's filters, from
  `Studio`'s collection, once it has one, and shows that chain in the Filters panel. Each source gets a row, ordered by name: its meter, fader, a dB field
  (the shared `NumberField`), mute, its mute keys and the mute's control button
  (ADR-0207) and, folded under "Routing", whether its audio is
  on, when it is heard (`always` or `when_shown`) and its send into each bus (on or
  off, and its gain). A nested scene's row has only the routing toggles, since it has
  no fader or sends of its own. Docked in a side column the mixer shows vertical strips
  instead (`MixerOrientation`, until the flip button the dock draws in the mixer's
  title bar, `MixerFlip`, sets an orientation for the session; a memo, so a dock change
  that keeps the orientation doesn't rebuild the rows): a master strip with the
  loudness filling up to the target line, the loudness and true peak (its warning
  heard by a screen reader only, for want of room) and the same "FX N", then, folded
  beside it, a strip per source with its short name, a meter filling upwards, the dB
  field stacked + over − and scrubbed up and down, and mute. Each bus gets a strip, the master first, with, under More, its
  monitor (off, after FX or before FX, and the output device it plays on, empty for the
  default output, trimmed and checked as the engine checks it; the menu shows the
  bus's monitor, so a refused pick goes back, and a tap from a newer engine shows as
  "Another tap"), renaming and (except
  the master) deleting. A delete reads `delete.plan`
  first, as a scene's or source's does: the strip asks, saying how many `waveform` or
  `spectrum` settings drawing the bus the plan clears, and sends the plan's edits
  expecting the plan's revision. New buses take the first
  free `bus-N` ID; the button is off at the protocol's bus limit (`MAX_BUSES`, 16).
  - **Faders** run from −100 to +24 dB on a console taper: unity at three quarters
    of the travel, the quiet end compressed, and snapping to 0 dB within a quarter of
    a dB. While the pointer holds a fader the strip shows the value under it; letting
    go (or each key press) sends one `source.set_audio` or `bus.set_fader`, so a drag
    is one undo step. The drag is heard as it goes: an `EditDrag` sends each value as a
    gesture's `live.set` and the release's edit ends it
    ([ADR-0213](../../docs/adr/0213-number-drags-follow-live.md), see Number fields). A
    source's dB field shows the fader's value during the drag and sends its own value
    the same way: typed, stepped or scrubbed, one edit each.
    Clicking a bus's readout sets 0 dB. An accepted edit is applied to the shown
    state at once, so the strip doesn't jump back before the re-read.
  - **Meters** take `meters.tick`: an RMS bar over a fainter peak bar per channel,
    from −60 dBFS to full scale, and a peak hold that waits about 1.5 s, then falls
    about 3 dB a tick, and turns red at full scale. A source the tick leaves out loses
    its reading, and half a second without a tick (no output runs, so the mixer is
    stopped) blanks every meter.
- **Browser password managers are out of scope.** The stream key and the control
  token are secrets for the OS credential store, not for the browser's
  ([R-SEC-001](../../docs/RULES.md#R-SEC-001)), so their fields opt out: each is
  `autocomplete="off"` with a name that doesn't look like a credential, and neither
  sits in a `<form>`: a button click or Enter saves the key or connects, so there is
  no form submission for the browser to offer saving. A test checks both fields.
- **Native builds.** The crate is a workspace member, so `cargo clippy` and
  `cargo test` build it natively. Its logic is tested there against `MockEngine`
  (`session.rs`, `store.rs`, `panels/outputs.rs`, `panels/mixer.rs`) and in plain functions the panels are built on (the rows,
  the trees' search and drop index,
  the Add source dialog's types and edits, the menu's placement and keys, the item
  menu's layer moves and arrangements, the Properties dialog's draft patch, the scene
  dialog's edits and chords, the Transitions panel's picker, submenus and counts, the
  Inspector's scene switches, the form's
  sections, parsing and checks); only the components
  themselves need a browser.
- **Debug bundle size.** A leptos view's type spells out every element and closure
  inside it, and an unstripped build names each function with those types in the
  `_bg.wasm`'s name section. The server refuses a file over its size limit
  ([jstream-server › Design](../jstream-server/README.md#design)), so the debug build
  uses the workspace's `ui-dev` Cargo profile (`data-cargo-profile-dev` in
  `index.html`), which strips the symbols and leaves no name section
  ([Build](#build)). The mixer's strips, rows, meters, faders and mute buttons also
  return `AnyView` rather than `impl IntoView`, which keeps a nested view's type out of
  its parents' types, and so out of their names in an unstripped build.

<a id="canvas"></a>
## Canvas
<!-- @section
covers = ["crates/jstream-ui/src/canvas/**"]
depends_on = ["docs/adr/0022-item-transform-and-canvas.md", "docs/adr/0032-live-edits-and-undo.md"]
-->

The canvas edits the boxes of [ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md)
in canvas pixels. `transform.rs` maps the page to the canvas, hit-tests boxes and
handles, and turns a drag into a new geometry; `crop.rs` turns a crop handle's drag
into a new box and crop, from the source's size; `group.rs` does the same for several
selected items and the box select; `snap.rs` snaps; `model.rs` lays out the scene and
sends the edits; `preview.rs` chooses the preview stream and decides what to do with
each H.264 frame and when each JPEG decodes. These are pure and tested natively,
`model.rs` against `MockEngine`. `screen.rs` decodes and draws the preview in the
browser, and `mod.rs` is the component. `monitor.rs` is `Monitor`, a picture of the
program mix or of one scene in a box of its own, following the scene it is given:
studio mode's program monitor beside the canvas (`ProgramMonitor`,
[Design › Studio mode](#design)) and the Show panel's Next monitor
([Design › Shows](#design)). It opens its own `preview.subscribe` stream, sized for its
box, on a channel tapped from the canvas's binary channel, and reports itself as the
view `monitor:<label>` (`monitor:program`, `monitor:show-next`). Given a new scene, a
moving monitor moves its open stream there on the same channel (`preview.show`), keeping
its last picture until the new scene's first with no "Starting" placeholder, and opens a
stream of the scene only if the engine refuses. A still monitor asks for 1 fps and closes its stream once the first frame
is drawn, keeping that picture, so it opens a new stream, and costs the engine one frame,
each time its scene changes.

- **What it shows.** The selected scene ([Design › Selection](#design)), laid out with
  `Layout::sized` from the shared collection and the sources' sizes, so it follows every state change the app
  reads. The frame is the largest 16:9 box in the canvas area, with the scene's name
  and the canvas size captioned bottom left. Boxes are outlined with
  `jstream-protocol`'s placement formula, so the overlay matches what the compositor
  draws. An item still stored as a 0.3 legacy placement is not drawn: its box depends
  on the source's runtime size, which the canvas doesn't evaluate a legacy transform
  against yet (ADR-0022 decision 5), and a note top left counts such items. Over the live
  picture only the selected items and the box under the pointer are outlined, so an
  unselected source shows no box; without the picture every visible box gets a faint
  outline and its name. A hidden or fully transparent item draws nothing and isn't hit, marqueed
  or snapped to unless it is selected (`CanvasItem::drawn`, `Layout::seen_boxes`,
  `seen_shapes`, #1732), and even then a press hits it only where no drawn item is
  (`Layout::hit_boxes`). The name sits just inside the box's top-left corner and runs along its
  top edge, so it turns with the box; a flip mirrors the picture and not the box, and
  the name stays on that corner. On a mirrored box the glyphs still grow into the
  box, so the name sits about one line deeper. When that corner or the far end of
  the edge is behind the viewer, or the edge has no direction, the name stays
  upright on the box's bounds. A selected hidden item is drawn dashed, and the box
  under the pointer gets a light outline. A keyframe scene shows its
  parent's items at its overrides under a banner, "◆ Keyframe of “<parent>”: only
  placement and visibility can change", and its edits are addressed to it, so they
  write its overrides (ADR-0049). Its drags send the keyframe's live values, addressed
  to it as the commit is, which the engine takes from protocol 0.53 (#846). A drag
  that first gives items a placement of their own in a keyframe toasts what moved and
  that glides to and from the keyframe move it too, with Put back, which clears those
  items' geometry overrides (`store::newly_placed`, `store::unplace_edits`, #1967).
- **Locked items** (`Layout::is_locked`, ADR-0096). A click selects a locked item as
  any other, but no drag, handle or arrow key moves it: a selection holding one shows
  its outline and readout, which ends “· locked”, with no handles or knob, and a drag
  of several moves only the unlocked ones. The Inspector, the menus and the Arrange
  panel still change it, as the engine applies every edit.
- **The preview.** Under the boxes is the shown scene's picture, live: the program
  mix while the canvas shows the scene on program, so its transitions show, else that
  scene's own stream (`preview.subscribe`'s `scene_id`, CV-03). The canvas opens the
  session's binary channel (`Control::binary`; a session has one, so the canvas is
  its only reader, and hands each frame of another channel to that channel's tap,
  `taps.rs`, the Properties dialog's picture and the monitors: studio mode's program
  monitor and the Show panel's Next monitor) and one `preview.subscribe` stream on it, at the
  collection's base rate (30 or 60, `live_fps`; 30 until the collection is read, and a
  new stream of the same picture when the rate changes) and as
  sharp as the stage (its size in device pixels, kept between 320×180 and 1920×1080, the largest the engine sends); when the stage settles at a size whose picture differs by a quarter or more, as when the window is maximized or the dock resized, the canvas opens a stream at the new size on a new channel. In the desktop app on its own engine (`host::own_engine`, false when the app is connected to another engine), where pictures cost no network, `preview::stage` always asks for the largest picture, so the docked canvas is full resolution at any size and a resize never restarts it. A resize restages only from its newest timeout, so a long drag opens one stream).
  It asks for H.264 first when the browser has WebCodecs' `VideoDecoder`, then JPEG.
  H.264 frames go to a `VideoDecoder` configured from the SPS in each keyframe
  (`avc1.PPCCLL`), starting at a keyframe and skipping to the next one when the
  decoder's queue passes 12 chunks (about a fifth of a second at 60 fps, so a busy
  main thread's short stall, which also holds chunks in that queue, doesn't freeze the
  picture until the next keyframe; #1556). That skip asks the engine for the keyframe at
  once (`preview.request_keyframe`, sent without waiting for its answer), so it lasts a frame or
  two rather than up to the stream's two seconds between keyframes; the monitors and
  projectors ask the same way. JPEG frames go through `createImageBitmap` one at a
  time, and while one decodes only the newest that arrives waits, so the last picture
  is never lost. Each decoded picture is drawn into a `<canvas>` placed with the
  canvas's own fit, so the picture lies exactly under the boxes. The `<canvas>` is sized
  to a picture only as that picture is drawn (`Painter::fit`): a resize clears it, so
  sizing it when a frame arrived, before its decode, showed it black until the picture
  came. If the decoder fails, the canvas closes the stream and subscribes
  again for JPEG only. If the engine refuses or ends the stream, the background says
  why, and the channel is still read for the taps. Showing another scene moves the open
  stream to it on the same channel (`preview.show`, `Stream::showing`), once the change
  has held for 250 ms (`preview::SETTLE`): the decoder and the last picture carry on, the
  engine keeps the stream's encoder where nothing else shares it, and the new scene's
  first picture is a keyframe, so no new stream opens and nothing flashes. A late frame of
  the old scene may still be drawn just before it. Should the engine refuse (the stream
  ended, or a switch to a new channel hasn't opened it yet), the canvas opens the scene's
  stream on the next channel instead. A scene switch from this page shows its scene on
  program as the selection changes (`Studio::act`), so the canvas never wants the new
  scene on its own and keeps the program stream, with its transition, through the
  switch; settling still keeps it through any other moment the selection runs ahead of
  the program (#1205). Until a new
  stream's first frame, the last picture stays on the canvas; only a canvas that has
  shown no picture yet, or whose stream had ended, says the preview is starting. The
  canvas reports what it did with its pictures as the view `canvas`
  ([Views report back](#views)). WebCodecs is reached through `js_sys::Reflect`, because `web-sys` has it only
  behind the `web_sys_unstable_apis` build flag. A drag's live values (below) reach
  the output as it moves, so the preview follows the drag.
- **Live preview off.** The canvas menu's "Disable live preview" (CV-19) closes the
  canvas's stream (`preview.unsubscribe`) and moves `Stream` to the next channel, so
  the engine draws and encodes nothing for the canvas and a late frame of the closed
  stream is never drawn; the background says "Live preview off · right-click to enable
  it" (`PreviewState::Off`). While off, a scene shown, a new rate or a new stage size
  only updates the `Stream` the canvas would have (`switch` and `reshow` open nothing),
  and "Enable live preview" subscribes it, starting as a new stream does. The choice is
  kept in the browser's storage (`jstream.canvas.preview_off`), so a canvas that opens
  with it off opens no stream; the binary channel is still read for the taps.
- **Selecting and dragging.** A press selects the topmost drawn box under the pointer and
  drags it, or, on a box already selected, drags every selected box. Shift-click adds
  a box to the selection (and drags them all) or takes a selected one out. A press on
  empty canvas, or on the dark margin around the frame, draws a marquee that selects
  every box whose bounds it touches (Shift keeps what was selected); a click there
  clears the selection. Ctrl+A selects every box. The shared selection follows each of
  these. A double click selects a box alone and opens its source's Properties dialog
  ([Design](#design)). The pointer is
  followed over the whole canvas area, so handles reaching past the frame can be
  grabbed. The cursor shows what a press would do. The selected box has
  a 2 px outline, eight resize handles, a rotate knob on a stem above its top edge, and
  a readout under it: its size (and rotation, if turned), or during a drag its
  top-left, size or angle. A resize keeps the box's aspect ratio (Ctrl stretches): a
  corner follows the axis that snapped, else the one that changed more, and an edge
  handle scales the other axis about the centre. The opposite corner or edge stays
  put, in the box's own rotated frame, and a box never gets smaller than 10 pixels or
  flips. Rotation turns about the centre and snaps to the nearest multiple of 90°
  within 3°, else to 0.1°; Ctrl moves it in 45° steps. Shift drags at half speed for
  every gesture, following the pointer's movement so pressing it mid-drag doesn't
  jump. Arrow keys nudge the selected boxes by 1 pixel (Shift: 10). Escape cancels a
  drag, or clears the selection. Del removes the selected items, and Ctrl+D and
  Ctrl+Shift+D duplicate the selected one as the item menu does, except in a keyframe
  scene, whose items are its parent's.
- **Several selected.** Each selected box keeps its 2 px outline without handles, and
  a dashed box 4 screen pixels outside their bounds gets the handles, a knob 42 pixels
  above it, and a readout 12 pixels below (`N items · W × H`, the size while scaling,
  the angle turned while rotating). Its handles scale every box from the far side of
  the bounds (an edge handle scales the other axis about the centre), keeping the
  aspect unless Ctrl is held, down to 20 pixels; the knob turns every box about the
  bounds' centre, in 45° steps with Ctrl. A move of several boxes snaps their bounds
  the way one box snaps, unless one of them is rotated.
- **Crop.** In crop mode (the Crop tool or C; V, the Move tool, Escape or a switch of
  scene leaves it) every resize handle of the one selected box crops, and outside it
  Alt on a handle does. The crop is in source pixels, so it needs the source's size
  (`source.sizes`, ADR-0022 decision 4). The handles sit on the item's picture: the
  part of the box the source fills, which `jstream-protocol`'s `content` gives for its
  fit mode, clipped to the box. A drag moves that edge of the picture, which keeps its
  scale, and stops at the uncropped extent, leaving at least 10 pixels; the box becomes
  the picture's rectangle and the crop is rounded to whole source pixels (a `fill`
  box's clipped margins count as crop). A flipped box crops the source's side it
  shows. In crop mode the outline, the handles (12 px, filled) and the readout are
  amber, and the uncropped extent is drawn as a dashed amber ghost, as it is whenever
  the selected item is cropped. While a crop drag goes on the readout says
  `crop l / r / t / b`; at rest it adds ` · cropped` for a cropped item, or, in crop
  mode with no size known, ` · no source size yet`, and then there are no crop handles:
  the box's handles resize as usual, with Alt too.
- **Snapping.** A moved upright box's edges and centre snap, within 6 screen pixels,
  to the canvas's edges and centre lines and to the other boxes' edges and centres,
  using each box's axis-aligned bounds; the lines it lands on are drawn as guides. An
  upright box's resized edges snap the same way. Ctrl moves without snapping, a
  rotated box never snaps, and the Snapping button in the floating tools (top right)
  turns it off. So does the canvas's right-click menu: on the frame it offers Select
  all, the snapping toggle and Add source, on the margin around the frame the scene's
  menu, and on an item the selected items' menu ([Design](#design)).
- **Undoable edits.** A drag changes no stored state until it ends: the overlay draws
  the gesture locally, and on release one batch with an `item.set_geometry` per item it
  changed (and an `item.set_crop` for a crop) commits it, so each gesture (and each nudge) is one undo step. Meanwhile the
  drag opens a gesture (`live.rs`) whose `live.set` carries the same edits as live
  values ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)), so the output and
  the preview follow the drag without changing `rev`. The calls go one at a time, the
  values that arrive while one is in flight collapsing into the newest; the committing
  batch follows them with `ends_gesture` (or none, if no `live.set` got through), on
  the gesture's own scene, and Escape sends `live.cancel` instead, as does a commit
  that fails or can't be sent, so the output doesn't keep the dragged geometry.
  Gesture IDs come from `fresh_id`, so they are unique for the session. The
  local geometries stay drawn until no commit is in flight and the collection has
  caught up with the last one's revision; a later drag replaces only its own items',
  so a nudge still in flight isn't lost. A commit that fails shows its error and stops
  drawing its geometries, unless a later gesture has replaced them. It carries no
  `expected_rev`: a drag is last writer wins per field
  ([ADR-0032](../../docs/adr/0032-live-edits-and-undo.md)). Undo and redo (Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y while the canvas has focus, and
  the Edit menu) are `history.undo` and `history.redo`; nothing left to undo is
  silent, and an `undo_conflict` is explained in the problem bar.
- **3D scenes** (`camera.rs`, [ADR-0094](../../docs/adr/0094-scene-cameras.md)). A
  scene with a camera (`Layout.camera`: its own, or a keyframe's override or else its
  parent's, from `Collection::camera_of`) draws each outline through the camera as the
  compositor draws the box: the camera the engine last drew the scene through
  (`scene.drawn_camera`, read ten times a second while the canvas shows a 3D scene,
  `canvas/drawn.rs`), so camera motion, a follow camera, a live aim or a 3D group the
  camera rides with move the outlines and hits with the picture. An orbit, dolly or
  flight shows its own camera while it moves, and the stored camera is used before the
  first answer, while no picture draws the scene, and from an edit of the camera until
  the next answer. Outlines are `drawn_polygon_seen` clipped to the near plane, so a box
  partly behind the camera is outlined, labelled and hit by the part in front of it
  (`camera::polygon`, #1054). An item whose source has a depth (a 3D model,
  `CanvasItem::solid`, [ADR-0107](../../docs/adr/0107-3d-models.md) decision 8) is
  outlined, labelled, hit and touched by a marquee by its model's bounds instead: its box
  extruded by the model's depth, the hull of their eight corners through the camera
  (`ItemGeometry::solid_outline`). While a corner is behind the camera (the model reaches
  past the near plane) it falls back to its box clipped to the near plane, as a card's,
  so it stays outlined and selectable (#1601). In a 2D scene it
  keeps its box, as cards keep theirs. An item placing a group that shares the scene's
  space (a 3D group, [ADR-0164](../../docs/adr/0164-3d-groups-share-their-scenes-space.md)
  decision 6) is outlined, labelled and touched by a marquee by the convex hull of its
  children's outlines, each child placed through the item's pose as the engine places it
  (`GroupPose`, nested groups in turn), and hit only inside a child's outline, at that
  child's depth, so a press in the gap between children reaches what is behind
  (`camera::Shape`, worked out by `Layout::sized` as the engine plans the pass: a group
  shared once per scene, by a visible item placing it by a geometry, never through
  itself, at most `MAX_NESTING` deep). Its children are the group scene's own visible
  geometry items, without a keyframe's overrides of them, and a group with none is
  outlined by its box. A drag moves the group's own item, and the outline follows it.
  The name uses the projected top-left when that corner and
  the far end of the top edge are both in front of the camera, and stays upright on the
  visible part's bounds when either is not. A press hits the box the engine
  draws on top: the nearest along the view (`CameraView::depth_of`) when the
  camera sorts, the later in stacking order
  on a tie or when it doesn't. A move drag takes the pointer to the moved box's depth
  plane (`CameraView::on_plane`) before the gesture sees it, so the box stays under
  the pointer, and nothing snaps; a group moves by the delta on the first selected
  box's plane, so boxes at other depths move as far in the scene but not under it; the boxes have no handles, and a marquee touches
  each box's on-screen bounds. Alt-drag orbits the camera about its target (0.3° per
  screen pixel, at most 85° above or below it, or on the side a typed camera is
  already past 85°, no further than it is) and Alt+Shift-drag dollies it
  (`exp(0.005 × px)`, no closer than 10 px). Moving the camera is not an edit (#1809):
  the move shows on the overlay (`camera::Preview`) and on output through one live
  gesture's `live.set` of `scene.set_camera`, held open across drags, wheel turns and
  flights (`Held`, with its `camera::Unsaved`: the scene and its stored camera when the
  first move started), and the drop keeps it unsaved. While it is, a Save bar sits
  under the tool bar: Save commits one `scene.set_camera` with `ends_gesture` (on a
  keyframe scene its override), so every move since the last save is one undo step, and
  shows it until the collection has it; Revert ends the gesture with `live.cancel`.
  Leaving the scene, the canvas going away, or the scene's stored camera changing
  elsewhere (Properties, an undo, another client) cancels it the same way
  (`Unsaved::stale`), so the saved camera shows again. Esc during a drag puts the camera
  back where the drag started (`Unsaved::back_to_base`). The drag keeps the scene it
  started on (`Action::Orbit.scene`) and moves nothing once another scene is shown. In place of the
  selection chrome, a pill reads the camera's position, distance to its target and
  field of view.
- **3D tools and camera mode** (`camera.rs`). The Depth and Turn tools (and Ctrl-drag)
  start an `Action::Pose`: `camera::pose` moves each dragged box along the ray from the
  camera through its centre (its distance doubling or halving per `DEPTH_DRAG_PX`, never
  nearer than `MIN_ITEM_DISTANCE`), or turns and tilts it (not a billboard), shown and committed as a move drag
  is. Camera mode starts an `Action::Orbit` from any mouse button, its kind
  (`camera::CameraDrag`: orbit, `look`, `pan`, dolly) from `CameraControls::drag`, which
  binds the left button to the drag its tool bar button picks, the right and middle to the other, and
  Shift to the dolly; `camera::pan` slides camera and target along the view's right and
  down axes, scaled by the target's distance over the focal length so its plane follows
  the pointer. The wheel goes through `camera::wheel`: `zoom` scales `fov_deg` by
  `exp(0.001 × deltaY)` within 1° to 170°, or a dolly of `0.2 × deltaY`, unsaved as an
  orbit is. Camera mode and the item tool are left when the canvas shows a 2D scene.
  A 3D scene starts in Select (Q, `move_3d` off), and each scene the canvas comes to
  starts there again: `Layout::selects_only` holds while none of Move (V), Depth, Turn
  or camera mode is picked, and a press then selects (Shift adds or takes out) and
  drags nothing, with no gizmo and no arrow-key nudge, so a drag can't move a model that
  fills the frame by accident, which in a keyframe would give that keyframe alone a
  placement every glide carries (#1967). Alt-drag still orbits there, unsaved. The bindings are kept in
  `localStorage` (`CameraControls::stored`). Save view batches `scene.create_variant`
  and `scene.set_camera` for a new keyframe scene with the shown camera, and selecting it
  leaves the shown scene's unsaved move behind. After it, the
  live aim (`live_aim.rs`, `LiveAim`): pan, tilt and zoom buttons send
  `scene.drive_camera` for their axis alone while held and 0 on release, Home sends
  `scene.aim_camera` to the stored camera, and a readout reads `scene.camera_aim` every
  300 ms while camera mode is on; none of it is an edit. A button keeps whether it holds
  its axis, so a press sends one drive and a release one stop: the press captures the
  pointer, which lets go on `pointerup`, `pointercancel` or `lostpointercapture` and never
  on leaving, and Space or Enter holds it from the keyboard (repeats ignored) until
  `keyup` or `blur`.
- **Gizmos** (`gizmo.rs`). In a 3D scene the primary selected item shows a gizmo at its
  centre unless a locked item is selected, in camera mode, with the Depth tool or in
  crop mode: with the Move tool three arrows along the scene's x, y and z
  (`gizmo::Kind::Move`, red, green and blue, `ARM_PX` screen pixels long at the item's
  distance), with the Turn tool three rings (`Kind::Rotate`), one per angle, each drawn
  about the axis a change of that angle turns the item about (the gimbal axes of
  `ItemGeometry::place`'s order: `tilt_deg` about the scene's x, `turn_deg` about x
  turned by the tilt, `rotation_deg` about the item's normal); a billboard has only the
  roll ring. A press within `GRAB_PX` of a handle (`gizmo::handle_at`, before the item
  under it is hit) starts an `Action::Gizmo` on every unlocked selected item:
  `gizmo::grab` fixes how the pointer becomes an amount, `gizmo::amount` reads it on each
  move and `gizmo::apply` adds it to each item's start. An arrow seen from the side takes
  the point of its line nearest the pointer's ray, so the item stays under the pointer
  along it; one pointing at or away from the camera (within about 14°) moves by the
  drag's height instead, down bringing the item closer. A ring facing the camera enough
  takes the angle of the pointer's ray on its plane, unwrapped as it goes round; one seen
  edge-on turns by `RING_DEG_PER_PX` along the line it is on screen. Angles stay within
  ±180° and a result the engine wouldn't draw is skipped. The handle under the pointer
  or dragged is drawn yellow, and during a drag a pill under the gizmo reads the axis and
  amount (`gizmo::readout`: `Move X +120 px`, `Roll +45.0°`). It is shown live and
  committed as a move drag is: one undo step, on a keyframe scene as its overrides.
  The handles are drawn on a `gizmo::Frame`: `Frame::item` for an item, and for the
  object of a model picked in the Sources panel (ADR-0268) `camera::object_frame`, whose
  centre is the object's posed box's and whose arrows are the model's x, y and z as the
  item places it (`gizmo::Frame::object`, which also carries its rings, the gimbal axes
  of the object's own angles, into the scene and flips their sense for a mirrored
  placement). A drag on it is an `Action::ObjectGizmo`: `gizmo::apply_pose` adds the
  amount to the object's offset, in the model's pixels, or to one of its angles; each
  move shows the model's `object_poses` live (`Live::show_edits`) and the drop commits
  it as one `source.set_settings` that ends the gesture (`model::commit_edits`), one
  undo step. The object's posed box is drawn yellow (`camera::posed_object_edges`, with
  `object_poses::Pose::place`), and the pose shown until the collection has it.
- **Fly mode** (`fly.rs`), camera mode's look-around mode, on F or its button. The stage
  takes the fly keys (`fly::Move::of_code`, by `KeyboardEvent.code`) before any tool's,
  holds them in `fly::Keys` until keyup or blur, and while one moves the camera runs a
  `requestAnimationFrame` loop: each frame `fly::step` moves camera and target together
  along the view's forward and right axes and the scene's up, and rolls it by
  `ROLL_DEG_PER_S` (R, outside the held keys, levels it through `fly::level`), at `fly::base_speed` (the
  scene's `fly::extent`: the box around its items' `corners_in_scene`, a model's pushed out by its depth along its normal, models first; crossed in `CROSS_SECONDS`) times Shift+wheel's scale
  (`fly::rescale`; the plain wheel zooms), each frame no longer than `MAX_STEP_S`. A left press locks the pointer
  on the canvas area, and pointer moves (`movementX`, `movementY`) turn the camera through
  `fly::look`; unlocked, a left drag does. Both go through the canvas's `turn_camera`,
  which the wheel uses too: the camera unsaved and live on output, as an orbit's is.
  Shift is `Move::Sink`,
  apart from Z's `Move::Down`: once Shift+wheel shows it is a modifier, it sinks nothing
  until released, and the camera goes back to where Shift found it if only Shift had
  moved it since. Fly mode ends with camera mode, letting the keys and the pointer go.
- **Styles** are classes in `style.css`. The hosts' Content Security Policy has no
  `'unsafe-inline'` for styles, so a `style` attribute would be refused, static or set at
  run time (`style=move || …`, `attr:style`); a style computed at run time uses a Leptos
  `style:` binding, which sets it through the CSSOM. A test fails on any `style`
  attribute in the crate's sources outside test modules, or in `index.html`.

<a id="views"></a>
## Views report back
<!-- @section
covers = ["crates/jstream-ui/src/views.rs", "crates/jstream-ui/src/canvas/screen.rs"]
depends_on = ["docs/adr/0132-bench-gates-views-and-quality-probe.md"]
-->

The canvas and each projector picture are *views* of preview streams, and each tells the
engine what it did with its pictures, so `profile.get`'s `views` and `jstream bench` see
what a person saw ([ADR-0132](../../docs/adr/0132-bench-gates-views-and-quality-probe.md)).
`views.rs` holds a view's `ViewTally`, its running `ViewCounts`, and sends them as
`preview.report` every second (`REPORT_EVERY`) while they change; a refused report only
leaves the view unreported. The canvas reports as `canvas`; a projector picture as
`projector#<channel>:<scene>`, `projector#<channel>:program` or
`projector#<channel>:source:<source>`, cut to 64 characters: the channel keeps two
pictures of one scene apart. The Properties dialog's device picture keeps a tally it never reports: it
is not a view of the show.

- `received` and `shown`: `Screen::show` counts every frame of the view's channel, and
  its painter every picture it draws.
- `skipped`: an H.264 frame the feed drops (before the first keyframe, or past the
  decoder's backlog), and a JPEG that a newer one replaced while it waited.
- `decode_errors`: the decoder's error callback, a `configure` the browser refused, and
  a JPEG `createImageBitmap` rejected.
- `placeholders` and `blanks`: an effect on the view's state counts each change to
  "Starting…" (the view's first included) and each change to why it has no picture.
  A scene switch that keeps the last picture until the new stream draws (#1205) counts
  no placeholder.
- `reopens`: every `preview.subscribe` for the view after its first: a new size or rate,
  a scene switch the engine wouldn't move the open stream for, or the JPEG fallback. A
  scene switch that moves the stream (`preview.show`) is no reopen.

<a id="build"></a>
## Build
<!-- @section
covers = ["crates/jstream-ui/index.html", "crates/jstream-ui/Trunk.toml", "crates/jstream-ui/Cargo.toml", "crates/jstream-ui/src/main.rs"]
depends_on = ["docs/adr/0045-leptos-web-ui.md"]
-->

The UI is built with [trunk](https://github.com/trunk-rs/trunk) for
`wasm32-unknown-unknown` (a target `rust-toolchain.toml` already installs):

```sh
cd crates/jstream-ui
trunk build            # debug (the `ui-dev` profile), into dist/
trunk build --release  # what the daemon and the desktop app ship
trunk serve            # rebuilds on change and serves dist/ locally
```

trunk needs the `wasm-bindgen` CLI at the version `Cargo.lock` resolves for
`wasm-bindgen`. It uses one found on `PATH`, and otherwise downloads it; a release build
also downloads `wasm-opt`. `dist/` holds `index.html`, the JavaScript glue, the `.wasm`
and the stylesheet, with content hashes in their names, `fonts/`, copied as it is
(`copy-dir` in `index.html`, so the fonts and `OFL.txt` keep their names),
`shader-previews/`, the shader library's pictures (`shaders/shader-previews`, also
`copy-dir`), and
`icon.png`, the desktop app's `apps/jstream-desktop/icons/icon.png` (`copy-file`), so
the app has one icon: replacing that file changes the UI's mark, favicon and About
dialog too. It is not
committed. trunk's
inline loader script carries a `{{__TRUNK NONCE__}}` placeholder (`create_nonce` in
`Trunk.toml`), which the serving engine replaces with each response's
Content-Security-Policy nonce.

A debug build uses the workspace's `ui-dev` Cargo profile, which `index.html` picks with
`data-cargo-profile-dev`: `dev` without debug info and with the symbols stripped. With
`dev` itself, wasm-bindgen's `_bg.wasm` is many times larger, nearly all of it the name
section, and over the server's size limit for a UI file
([jstream-server › Design](../jstream-server/README.md#design)), so every load would
get a 500. A release build keeps its own profile. The UI installs no panic hook, so a
panic shows in the browser console only as `RuntimeError: unreachable`, with no message
or location; in a debug build its stack frames are unnamed (`wasm-function[N]`) too.

`build.rs` links the `.wasm` with a 4 MiB stack (`-zstack-size`) in place of the
linker's 1 MiB. An unoptimised build keeps each view's state in large frames, and
mounting the whole studio after a connect ran past 1 MiB, which shows in the console as
`RuntimeError: memory access out of bounds` and leaves the page without its header. A
link argument from a build script holds under a `RUSTFLAGS` that CI sets, which would
replace a `.cargo` config's `rustflags`.

CI's `wasm` job builds the UI this way on every PR, with trunk and the `wasm-bindgen`
CLI downloaded at pinned versions and checked against pinned SHA-256 sums, and runs
clippy for `wasm32` over `jstream-control` (with `ws`) and `jstream-ui`.

A page served by trunk is on a different port from the engine, so the engine refuses
its `Origin` unless it is configured as an extra origin.

The built page is tested in a browser by CI's `ui-e2e` job: Playwright against a mock
daemon ([end-to-end tests](tests/e2e/README.md)).
