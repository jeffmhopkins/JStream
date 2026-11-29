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
depends_on = ["docs/adr/0280-a-vendored-wgpu-core-lets-go-of-idle-command-encoders.md"]
-->

Only `src/command/allocator.rs` and one line of `Cargo.toml`'s `[lints.rust]` (allowing
`unfulfilled_lint_expectations`, which an `#[expect(unused)]` of upstream's raises on JStream's
toolchain, with CI building it under `-D warnings`) differ from the crates.io release (diff it against
`~/.cargo/registry/src/*/wgpu-core-30.0.1`). Upstream's pool of free command encoders
never shrinks, and each raw encoder (a D3D12 command allocator, a Vulkan command pool)
keeps the memory of the most commands it ever recorded, so after a busy stretch (the 3D
extras on: ~156 submits a frame, ~200 encoders in flight) that memory stayed resident for
the device's life: about 440 MB on a Radeon 780M (#1916). The patch destroys an encoder
instead of pooling it once it is 5 s old, and one left unused in the pool for 2 s, so the
pool follows the load within seconds. A hard cap on the pool gave the memory back too but
made encoders every frame (13 to 60 ms of CPU a frame); this makes a few a second.
The trim runs when an encoder is handed back, so a device that stops submitting keeps its
pool until it submits again; the compositor submits every frame. The crate has no test of
it (its harness is upstream's): it was checked with `cargo xtask perf3d` on the 780M,
reading resident memory and CPU time a frame (#1928).
Why JStream carries the copy, and when it goes: [ADR-0280](../docs/adr/0280-a-vendored-wgpu-core-lets-go-of-idle-command-encoders.md).
