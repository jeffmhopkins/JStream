# jstream-effects

<a id="purpose"></a>
## Purpose

Loads third-party **effect packs**: folders holding an `effect.toml` manifest and the WGSL
(or Shadertoy GLSL) files it names. Each effect becomes a `video_filter` kind and each
shader source a `source` kind, both with the ID `<pack>/<id>`, so a pack never shadows a
built-in kind. Packs are data, not code: the crate validates every shader with naga before
anything draws it, and a pack that fails to load, or panics naga, never takes the others
down. It opens no GPU device and has no `unsafe`; `jstream-render`'s filter harness draws
what it loads. What third parties may add, and how agents write packs, is in
[DECISIONS › Extensions](../../docs/DECISIONS.md#extensions).

<a id="map"></a>
## Map

| File | What it holds |
|---|---|
| `lib.rs` | The crate's overview and its public items |
| `manifest.rs` | `effect.toml` parsing and every manifest rule (IDs, types, paths, sizes, renames) |
| `shader.rs` | An effect's shader contract: the generated `Params` header, naga validation, uniform bytes |
| `pack.rs` | `Pack::load` and `Effect`: a checked pack and each effect as a kind and a `VideoFilter` |
| `source.rs` | `ShaderSource`: a `[[source]]` table as a program of passes, its header and inputs |
| `glsl.rs` | Shadertoy GLSL passes translated to WGSL, cube maps, mouse and keys |
| `watch.rs` | `PackWatcher`: hot reload by polling; `load_pack` for one folder |
| `error.rs` | `PackError`, which always names the file and, where there is one, the line |
| `*_tests.rs`, `tests.rs` | Manifests, errors, the watcher, and draws on the test adapter |

The rustdoc on each module is the reference for pack authors: the full manifest example
is on `manifest.rs`, the shader contract on `shader.rs`, the shader-source header on
`source.rs` and the Shadertoy mapping on `glsl.rs`.

<a id="invariants"></a>
## Invariants

- **A pack cannot shadow or reach past the engine.** Kind IDs are always
  `<pack>/<id>`, `clap` is not a pack ID, a path is relative and stays inside the pack
  folder (no `..`, no drive, no symlink out, no DOS device name), and a shader may add no
  bindings, immediates, overrides or entry points. Tests in `tests.rs` and
  `source_tests.rs` cover each refusal.
- **Bounded work.** The manifest is read up to 64 KiB, a shader up to 256 KiB, an image up
  to `MAX_IMAGE_BYTES` and `MAX_IMAGE_SIDE`; a shader's memory is capped by
  `MAX_VALUE_BYTES` per value, for its private globals, and per function, because a huge
  array makes a driver spill or stall.
- **Validation is portable.** naga runs with every validation flag and no optional
  capability, so a pack that loads runs on every adapter.
- **A bad reload never takes an effect off the air.** A failed reload keeps the last good
  version live and reports the error once; a load that panics is caught around that one
  pack ([R-SEC-005](../../docs/RULES.md#R-SEC-005): pack text is untrusted).
- **Settings survive versions.** `renames` with a version above 1 migrates older settings;
  settings from a newer version are kept verbatim; any other breaking change is a new ID.
- **The `Params` layout matches naga's.** A test checks `Effect::uniforms`' offsets
  against the ones naga computes.

<a id="testing"></a>
## Testing

```
cargo test -p jstream-effects
```

Most tests need no GPU. The draw tests open `jstream-render`'s compositor on whatever
adapter there is: lavapipe on Linux CI, WARP on Windows, the GPU on a developer machine.
They draw an effect, change its settings in place and draw it again after a reload; draw a
two-pass shader source with feedback, an image and a scene slot; and draw GLSL passes for
orientation, colour, feedback, channels and the DAW data image (`glsl_tests.rs`).

`library_tests.rs` loads every built-in shader of `jstream-ui`'s shader library from
`crates/jstream-ui/shaders/packs.snap` and draws each with a song playing at 120 BPM,
failing on one that draws a single flat colour. `JSTREAM_LIBRARY_PREVIEWS=1` rewrites the
library's previews; `JSTREAM_LIBRARY_SHOTS=<dir>` writes larger frames to look through.

<a id="pitfalls"></a>
## Pitfalls

- A pack's pixel parameters count in its input's texels, while a built-in kind's count in
  the input's extent. On a layer drawn with fewer pixels than it stands for, a pack effect
  reaches further across the picture than a built-in one.
- The watcher stamps files by modification time and size. An edit that keeps a file's
  size within the file system's timestamp resolution is seen only on the next change; a
  host that replaces a folder itself calls `mark_stale` on it.
- A second folder declaring a pack ID already loaded is refused until the first is
  removed or renamed; the poll that frees the ID loads it.
