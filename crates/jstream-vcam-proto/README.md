# jstream-vcam-proto

<a id="purpose"></a>
## Purpose

The contract between the engine, which produces the virtual camera's frames, and the
[`jstream-vcam-windows`](../jstream-vcam-windows/README.md#purpose) media source DLL, which
Frame Server loads and which serves them: the shared-memory control block, the names and
security of the shared objects, and the frame format. Layer 0: no dependencies, no `unsafe`
and no Windows bindings, so both sides share one definition and its tests run on any host.
It must never call the OS; mapping the block, creating the objects and registering the DLL
live in `jstream-platform-windows` (engine side) and `jstream-vcam-windows` (DLL side).

The hand-off per frame, the compatibility rule and what the DLL re-checks are in the crate
docs: `cargo doc -p jstream-vcam-proto --open`.

<a id="map"></a>
## Map

| Module | What it holds |
|---|---|
| `lib.rs` | `MAGIC` and `VERSION`, the frame format (1920x1080 at 30 fps, BGRA), the ring size, the liveness timeout, the mapping size, the media source's CLSID and the camera's friendly name |
| `control.rs` | `Control`, the `repr(C)` block at the start of the mapping (producer and consumer halves), its states, `slot_of` and `choose_frame` |
| `names.rs` | `Scope` (`Global\` or a session's namespace), the texture, fence and block names and the order the DLL probes them in, and the DACLs `sddl_objects` and `sddl_user_only` |

<a id="invariants"></a>
## Invariants

- Every `Control` field is atomic, and a compile-time assertion pins each field's offset.
- Any change to the layout, the names or a field's meaning bumps `VERSION`; a consumer
  uses a block only when `is_live` (magic and version) holds.
- `choose_frame` picks only a frame whose fence already completed and whose slot the
  producer wasn't rewriting, so the DLL never waits on a producer that died.
- `sddl_objects` admits only SYSTEM, Administrators, LOCAL SERVICE (Frame Server) and the
  producing user; `sddl_user_only` only SYSTEM and the user. Both share one builder and its
  SID check ([SECURITY-MODEL › Virtual camera](../../docs/SECURITY-MODEL.md#vcam)).

<a id="testing"></a>
## Testing

`cargo test -p jstream-vcam-proto` on any host. Nothing needs Windows or hardware: the
tests cover the offsets, the frame choice, restarts and the names and DACLs. The real
hand-off is checked by `jstream-vcam-windows`' [hardware check](../jstream-vcam-windows/README.md#hardware-check).

<a id="pitfalls"></a>
## Pitfalls

- The ring has no back-pressure: the DLL's copy must finish within about one frame
  period, before the producer comes back round to the slot.
- A restarted producer re-initialises the block with `STATE_EMPTY` first, so a consumer
  re-checks `format_matches` and liveness rather than trusting what it read before.
