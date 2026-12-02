# Vendored crates

Third-party crates JStream builds from a patched copy, through `[patch.crates-io]` in the
root `Cargo.toml`. Each is the published crate at the version `Cargo.lock` pins, with one
small change, listed here. To upgrade one, copy the new release over its folder and
re-apply the change, or drop the patch once upstream has it.

<a id="wgpu-core"></a>
## `wgpu-core` 30.0.1

What differs from the crates.io release (diff against
`~/.cargo/registry/src/*/wgpu-core-30.0.1`):

- `src/command/allocator.rs`: the pool of free command encoders lets them go. Upstream's
  pool never shrinks, and each raw encoder (a D3D12 command allocator, a Vulkan command
  pool) keeps the memory of the most commands it ever recorded, so a busy stretch of 3D
  rendering left hundreds of MB resident for the device's life. The patch destroys an
  encoder once it is 5 s old, and one left unused in the pool for 2 s, so the pool
  follows the load within seconds while making only a few encoders a second. The trim
  runs when an encoder is handed back, so a device that stops submitting keeps its pool
  until it submits again; the compositor submits every frame.
- `Cargo.toml`, `[lints.rust]`: allows `unfulfilled_lint_expectations`, which an
  upstream `#[expect(unused)]` raises on JStream's toolchain under `-D warnings`.

The crate carries no test of the patch (its harness is upstream's). Check a change to it
with `cargo xtask perf3d` ([the 3D benchmark](../xtask/perf/README.md#models)), reading
resident memory and CPU time a frame.

The patch is dropped when a wgpu release lets the pool shrink, or when JStream moves to a
wgpu the patch doesn't apply to and the memory can be released another way.
