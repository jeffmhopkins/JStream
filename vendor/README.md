<!-- @doc
id = "VENDOR"
title = "Vendored crates"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Vendored crates

Third-party crates JStream builds from a patched copy, through `[patch.crates-io]` in the
root `Cargo.toml`. Each is the published crate at the version `Cargo.lock` pins, with one
small change, listed here. Upgrading the crate means copying the new release over the
folder and re-applying the change, or removing the patch once upstream has it.

<a id="wgpu-core"></a>
## `wgpu-core` 30.0.1
<!-- @section
covers = []
depends_on = []
-->

Only `src/command/allocator.rs` differs from the crates.io release (diff it against
`~/.cargo/registry/src/*/wgpu-core-30.0.1`). Upstream's pool of free command encoders
never shrinks, and each raw encoder (a D3D12 command allocator, a Vulkan command pool)
keeps the memory of the most commands it ever recorded, so after a busy stretch (the 3D
extras on: ~156 submits a frame, ~200 encoders in flight) that memory stayed resident for
the device's life: about 440 MB on a Radeon 780M (#1916). The patch destroys an encoder
instead of pooling it once it is 5 s old, and one left unused in the pool for 2 s, so the
pool follows the load within seconds. A hard cap on the pool gave the memory back too but
made encoders every frame (13 to 60 ms of CPU a frame); this makes a few a second.
