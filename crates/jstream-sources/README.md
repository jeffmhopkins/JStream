# jstream-sources

## Purpose

Layer-4 source kinds. Every kind lives here: its descriptor, which the engine reports
through `kind.list` and `kind.describe` and validates settings against, and the code that
produces its frames, sound, 3D model, light or capture request. `jstream-core` takes its
kinds from `Registry::builtin()` and drives every source from its own `jstream-sources`
thread. This crate never opens a device, a window or a page itself: captures, media
decoding, browser pages and MIDI ports are injected backends or engine state carried in
the `Context`. A `Source`'s `frame` must never block on I/O, and nothing here runs work
on the mixer or render thread beyond lock-free loads.

## Map

| File | What it holds |
|---|---|
| `lib.rs` | The public surface and the list of kinds |
| `source.rs` | The seams: `SourceKind`, `Source`, `Painter`, `Context`, `AssetRoots`, `Limits`, `ShownModel` |
| `registry.rs` | `Registry`: every kind by ID, `descriptors`, `descriptor`, `create` |
| `describe.rs` | Helpers that build descriptors and parameters |
| `error.rs` | `SourceError`, whose text is what `source.sizes` reports to a person |
| `still.rs` | `Still`: a still image's one frame, let go of and decoded again on demand |
| `color.rs`, `shape.rs` | `color` and `shape` |
| `backdrop.rs`, `fog_card.rs` | Generated studio backdrops and fog cards, seeded noise on the CPU |
| `image/` | `image`: PNG, JPEG, WebP and GIF on pure-Rust decoders; `decode_still` for filters |
| `text/` | `text`: layout, raster, outline, shadow, density, and the bundled Roboto faces |
| `timer.rs` | `timer`: countdown, stopwatch or clock, drawn as text in a box of one size |
| `fonts.rs` | `installed_fonts`: the OS's fonts, for `font.list` |
| `media/` | `media`: a file played on the media clock (`player.rs`) with its sound (`audio.rs`) |
| `scope/` | `AudioScope`, `AudioScopes`, `AudioMeter`; the `waveform` and `spectrum` kinds |
| `audio.rs` | The audio-only kinds and `AudioTarget` |
| `capture.rs` | `display`, `window`, `webcam` and `spout`: what the platform captures |
| `remote_camera.rs` | `remote_camera`: a phone's camera over the network listener |
| `browser.rs`, `page_api.rs` | `browser` and the page API grants and feed |
| `youtube_chat.rs`, `youtube_chat.js` | The `youtube_chat` preset of `browser` and its page script |
| `chat.rs` | `chat_message` and `ChatFeature` |
| `midi/` | `MidiState`, `MidiInputs`, the tempo feed, and the `midi_*` kinds |
| `data.rs`, `grid.rs` | `LiveData` from JTunnel senders, and the `grid` kind that draws it |
| `channels.rs` | `ChannelLevels`: control channels' live levels, lock-free |
| `model/` | `model` (glTF loader in `gltf.rs`, built-in shapes) and `model_texture` |
| `light.rs`, `probe.rs` | `light` (and the environment sky and ground) and `reflection_probe` |

`assets/fonts/` holds the bundled faces and their licence, `schema/kinds.snap` the
descriptor snapshot, `benches/page_data.rs` the page API's cost per page frame.

## Invariants

- **`frame` doesn't block or allocate** for the built-in kinds (apart from a still image
  re-decoded once nothing holds its frame), and a frame handed out stays valid after an
  update. Kinds that follow something live draw in a `Painter`, off any lock, and
  `frame` hands out the one drawn last ([R-RT-002](../../docs/RULES.md#R-RT-002)).
- **Lock-free hand-off to real-time threads.** `AudioScope` pushes, `MidiState` pushes,
  `ChannelCell` and `DataCell` reads take no lock and allocate nothing
  ([R-RT-003](../../docs/RULES.md#R-RT-003)); `tests/scope_no_alloc.rs` and
  `tests/data_no_alloc.rs` hold it under `assert_no_alloc`.
- **`create` may block**, reading and decoding a file, so it never runs on a real-time
  thread or under the engine's collection lock.
- **Settings arrive complete and validated** against the kind's descriptor;
  `needs_restart` says when a change to a non-`live` parameter needs a new source.
- **Decoded sizes are bounded** by `Limits` and `ModelLimits` before memory is taken, so
  a small file can't decode into a huge image or model. See `Limits` and `model/gltf.rs`.
- **Assets stay inside their root.** `AssetRoots::read` and `open` check the file they
  open, not only the path ([SECURITY-MODEL](../../docs/SECURITY-MODEL.md)); errors name
  an asset by its setting's root and path, never the host path.
- **Outside text is data.** Chat messages and page content are drawn or shown as plain
  text and never acted on ([R-SEC-005](../../docs/RULES.md#R-SEC-005)); a browser page
  reaches the local network only with `local_network` on
  ([SECURITY-MODEL › Browser source](../../docs/SECURITY-MODEL.md#browser)).
- **Every frame is packed `Rgba8`**, straight alpha, sRGB, full range.
- **No `unsafe`.** `#![forbid(unsafe_code)]`.

## Testing

`cargo test -p jstream-sources`. Nothing needs hardware: tests use `jstream-platform`'s
`fake` media decoders (frames and audio blocks told apart by colour and level),
`jstream-browser`'s in-memory backend, and files the tests write to a temporary folder
([R-TEST-004](../../docs/RULES.md#R-TEST-004)). `tests/data` holds a few image files made
once with Pillow (its header says how) and a damaged font for the raster cap.

- **Descriptor snapshot.** `tests/kinds.rs` snapshots every built-in kind's descriptor
  in `schema/kinds.snap`; a kind's settings are reviewed there like an API diff. After a
  change, run `INSTA_UPDATE=always cargo test -p jstream-sources --test kinds`, and also
  `INSTA_UPDATE=always cargo test -p jstream-core --lib kinds`, since `jstream-core`
  snapshots the same kinds again with the filter kinds.
- **Golden images.** `tests/text.rs` compares against PNGs in `tests/data/text`;
  `JSTREAM_BLESS=1` rewrites them after a deliberate change. Look at them before you
  commit.
- **No-allocation tests.** `tests/scope_no_alloc.rs` and `tests/data_no_alloc.rs` are
  their own binaries under `assert_no_alloc`'s allocator.
- **Measurements.** `textured_model_load_time` is ignored by default; run it with
  `--ignored` in a release build. `cargo bench -p jstream-sources` runs
  `benches/page_data.rs`.
- The `youtube_chat.js` script runs only in a browser, so no test here runs it; the
  tests check the call each view and channel gives the page.
- The asset-root checks differ by OS: on Unix a file swapped in from outside the root,
  on Windows a junction or symbolic link inside the root, each runs only on its own OS. A
  symbolic link test is skipped, with a note, where the runner may not create one.

## Pitfalls

- **Two snapshots.** A changed source kind fails `jstream-core`'s `kinds` snapshot too.
  Update both in the same PR.
- **A kind's settings are a public format.** Collections store them. Adding a parameter
  with a default that reproduces the old behaviour keeps the kind's version; changing a
  parameter's type or meaning needs a version bump and a migration on load. That is why
  the scope kinds have both `audio` and `audio_source` rather than one setting.
- **Kinds that count from zero.** A `timer` (`counts_from_zero`) is restarted by the
  engine moving its time zero, not by `restart`; `keeps_time` decides which edits keep
  the count. Getting either wrong resets a running countdown on a look edit.
- **The text source doesn't shape or kern.** Each character is its font's glyph, placed
  by its advance, and the bundled faces cover Latin only. Complex scripts and
  right-to-left text need a shaper.
- **Image colour metadata isn't applied.** Gamma, ICC profiles and JPEG EXIF orientation
  are ignored; pixels are taken as sRGB as stored.
- **YouTube owns the chat pages.** If YouTube changes them, `YOUTUBE_CHAT_CSS` may stop
  hiding things and the views and channel follow may stop working.
- **`ttf-parser` is unmaintained** (RUSTSEC-2026-0192), so fonts come from Google's
  fontations (`skrifa`) and `ab_glyph_rasterizer`, not `ab_glyph` or `fontdue`.
