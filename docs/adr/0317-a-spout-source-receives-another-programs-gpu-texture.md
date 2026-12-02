<!-- @doc
id = "ADR-0317"
title = "A Spout source receives another program's GPU texture"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0317: A Spout source receives another program's GPU texture

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
Visual programs on Windows, such as TouchDesigner and Resolume, share their output over
Spout2. [ADR-0140](0140-source-types-and-decoding-scope-v3.md) lists a Spout2 receiver
source as "later, when wanted", Windows-only, receiving a D3D11 shared texture through
the capture interop path of [ADR-0004](0004-wgpu-with-native-interop.md) in
`jstream-platform-windows` under the `unsafe` rules. Issue #2031 asks for it now, with a
sender picker, a sender that appears, resizes or goes away, and an alpha option.

Spout is a convention between processes, not a service. A sender lists its name in a
shared-memory block, `SpoutSenderNames`, and writes its texture's legacy DXGI share
handle, size and format into a small block named after itself. It orders its writes to
the texture with a named mutex (or the texture's keyed mutex), and may count its frames
on a named semaphore. Spout2's SDK is BSD-2 C++. Linking it would add a C++ build to a
crate that has none, and [R-DEP-002](../RULES.md#R-DEP-002) has lint-deps check every
crate that compiles C. The protocol itself needs only calls the crate already makes
through Microsoft's `windows` crate: file mappings, mutexes, semaphores and
`ID3D11Device::OpenSharedResource`.

<a id="decision"></a>
## Decision
1. **A `spout` source kind.** Its `target` is a `capture_target` of a new kind,
   `CaptureTargetKind::Spout` (protocol 0.225), and names the sender as
   `capture.targets` lists it: `spout:` and the sender's name. An empty `target` receives
   the active sender, which Spout marks for a receiver that names none, else the first
   sender listed. `capture.targets` lists the senders after every other kind, with
   `primary` on the active one. The kind is registered on every platform, so a project
   opens the same everywhere, but senders exist only on Windows. In the source catalogue it
   is "Spout input", under Capture.
2. **Alpha is a setting.** `alpha` is `opaque` (the default), `straight` or
   `premultiplied`. A capture's alpha is ignored elsewhere (#451), and senders differ:
   TouchDesigner sends premultiplied colour, while others send straight colour or leave
   alpha unset. So by default a sender shows as it looks on its own screen, and the
   other two keep its alpha in the way that matches the sender. The engine imports the
   frame with the matching alpha. Nothing is converted: for `premultiplied` the engine
   starts the capture with `CaptureOptions::premultiplied`, and the receiver's ring is
   `Unorm` rather than `UnormSrgb`, the format render's premultiplied import samples.
3. **A hand-written receiver, no Spout library.** `jstream-platform-windows` reads the
   sender list and each sender's info block from Spout's documented layouts, opening each
   block read-only, copying its bytes out (another process writes them, so they are never
   borrowed) and closing it again after each read. A block held open would outlive
   its sender and keep the sender's stale entry alive for every other receiver. It uses
   the same names and lock waits as Spout's own receivers (67 ms), except that listing the
   senders for `capture.targets` waits 5 ms for a lock and then reads without it. No C or C++ is built,
   so R-DEP-002 and lint-deps are unchanged. The only manifest change is the `windows`
   crate's `Win32_Globalization` feature, which decodes a sender's ANSI name.
4. **The GPU path only, with no CPU copy.** `WgcCapture` dispatches a Spout target to the
   receiver. On a context that `WindowsGpu` opened, a thread for each stream opens the
   sender's texture on the context's D3D11 device from its share handle. It copies the
   texture under the sender's lock into the stream's ring of shared textures, the ring
   WGC's GPU path uses, and delivers each copy as a `GpuFrame`: `Bgra8UnormSrgb` or
   `Rgba8UnormSrgb`, whichever matches the sender's 8-bit layout (`Bgra8Unorm` or
   `Rgba8Unorm` for premultiplied alpha). A sender that counts
   its frames is polled every 2 ms and copied only when the count moves. One that
   doesn't is copied every 8 ms. The CPU path refuses a Spout target as `Unsupported`.
   A readback would cost what Spout exists to avoid, and every Windows engine has the
   GPU path.
5. **Senders come and go by name.** A new share handle means the sender made a new
   texture, as it does when it resizes, so the receiver opens the new one and the next
   frame has the new size and layout. A handle that won't open for a second is that
   error, for a sender on another GPU, for example. A sender whose block is gone is
   `DeviceLost`. The engine keeps the last frame and starts the source again every two
   seconds, as it does for a closed window, so a sender that comes back under its name is
   picked up again. A 10-bit or floating-point texture is `Unsupported` for now.
6. **Tests.** The layout parsing (the list, the info block, the handle's sign extension,
   formats and IDs) is tested on every platform. The engine's choice of sender and the
   order in `capture.targets` are tested with a fake backend. Platform tests behind
   `hw-tests` make a sender by hand, exactly as the layouts describe one. They check the
   list, the pixels and alpha of a received frame, a resize to a new size and layout, a
   close, the frame counter, the access mutex, and a refused float format. A run against
   a real Spout sender on Windows is the hardware check.

<a id="consequences"></a>
## Consequences
- TouchDesigner, Resolume and any other Spout sender can feed a scene on Windows at GPU
  cost: one texture copy per frame.
- The receiver follows Spout's layouts, not its code. A future Spout version that changes
  them needs a change here. Spout has kept them since 2.004, and reads the list's size
  from the mapping, not a fixed count.
- Floating-point and 10-bit senders need a ring of that format and a linear import. They
  are left for when they are asked for.
- A Syphon receiver on macOS stays its own roadmap item (ADR-0140).
