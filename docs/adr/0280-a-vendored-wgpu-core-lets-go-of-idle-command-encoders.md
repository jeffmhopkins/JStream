<!-- @doc
id = "ADR-0280"
title = "A vendored wgpu-core lets go of old and idle command encoders"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0280: A vendored wgpu-core lets go of old and idle command encoders

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context

After the 3D extras go off, a Radeon 780M (DX12) held several hundred MB more than before
them, and more after each cycle (#1916). [ADR-0277](0277-gpu-allocator-blocks-of-8-to-16-mib.md)
halved what GPU heaps held; the rest is CPU-side command memory. wgpu-core 30.0.1 keeps
every command encoder it is handed back in a free pool that never shrinks, and each raw
encoder (a D3D12 command allocator, a Vulkan command pool) keeps the memory of the most
commands it ever recorded. With the extras on, a frame makes about 156 submits and about
200 encoders are in flight, so their high-water memory stays for the device's life.

Measured with `cargo xtask perf3d` at 1080p on the 780M:

- Capping the pool at 16 or 0 encoders gave the memory back, but made encoders every frame:
  13 to 60 ms more CPU a frame.
- The spans' GPU-time stamps had two command buffers of their own per submit; moving them
  into the work's own encoder (this PR) halves the encoders but leaves the pool unbounded.

wgpu has no setting for the pool, and JStream cannot reach it through the public API.

<a id="decision"></a>
## Decision

1. JStream builds `wgpu-core` from a copy of the crates.io release in `vendor/wgpu-core`,
   wired in by `[patch.crates-io]` in the root `Cargo.toml` and excluded from the workspace.
   [VENDOR](../../vendor/README.md) lists what differs from the release and how to upgrade.
2. The copy's pool destroys an encoder instead of keeping it once the encoder is 5 s old,
   and drops encoders left unused in the pool for 2 s. The pool's signatures are unchanged.
3. The vendored code is upstream's: its lint attributes and lint table stay as published,
   apart from allowing `unfulfilled_lint_expectations`, which an `#[expect(unused)]` of upstream's raises on
   JStream's toolchain under `-D warnings`. JStream's lint and governance rules don't apply to it.
4. The patch is dropped when a wgpu release lets the pool shrink, or when JStream moves to
   a wgpu version the patch doesn't apply to and the memory can be released another way.

<a id="consequences"></a>
## Consequences

- After a busy stretch, the pool follows the load down within seconds; a steady load makes
  a few encoders a second rather than every frame.
- A wgpu upgrade must re-apply the patch to the new release, or drop it; `cargo deny` and
  `Cargo.lock` still name the crates.io version, so the copy must match it.
- The vendored folder is third-party code in the tree; reviews of it are of the diff against
  the release, which VENDOR says how to take.
