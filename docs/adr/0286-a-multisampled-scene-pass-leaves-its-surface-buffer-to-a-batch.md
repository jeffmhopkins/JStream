<!-- @doc
id = "ADR-0286"
title = "A multisampled scene pass leaves its surface buffer to a batch"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0286: A multisampled scene pass leaves its surface buffer to a batch

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0264](0264-the-shared-3d-pass-is-multisampled.md) has a scene's shared 3D pass write
the scene's surface buffer as it shades (decision 9). Above one sample it writes that
buffer into three multisampled targets beside its colour, kept from step to step and
resolved once after the last, each texel the nearest of its samples (decision 6).

That costs more than drawing the buffer again. On the streaming PC (a Radeon 780M, DX12),
the 24-model 1080p perf scene at 4 samples spent 14.6 ms of GPU a frame with screen-space
reflections on, and 18.2 ms with every extra on. Drawing each reflecting model's surface
after the pass instead, single-sampled into the buffer, took those to 11.4 and 15.4 ms,
and the reflections looked the same (52 to 54 dB PSNR against the frames the pass wrote).
The three multisampled targets are written by every fragment the pass shades and read
whole by the resolve, about 200 MB at 1080p and 4 samples. A second, single-sample
shading of the reflecting models touches a quarter of that.

Drawn one submit each, the surfaces cost about 1.2 ms of CPU a frame (11 submits became
25). A shared pass's steps are one batch already: one command buffer and one submit for
the pass, each step taking a slot of the frame uniform. The surface draws can be one
batch the same way.

At one sample the pass writes the buffer for less than drawing it again (8.7 ms against
9.4 in the same scene), so there it still does.

<a id="decision"></a>
## Decision
1. **Who writes the buffer.** A shared pass drawn single-sampled (one sample set, or the
   temporal pass of [ADR-0284](0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md))
   writes the scene's surface buffer as it shades, as ADR-0264 decision 9 says. A pass
   drawn at more than one sample writes none and makes no multisampled buffer for it:
   every model whose surface the buffer needs is drawn into it after the pass, as a
   model whose surface the pass did not write is, merged when its own layer drew its
   surface this frame, drawn again otherwise, the nearest kept. ADR-0264 decision 6's
   multisampled surface buffer is then never made for the scene pass; a model's own
   layer keeps its multisampled surface (ADR-0242 decision 3).
2. **One batch.** The surface buffer's model draws after the pass are one batch: they
   record into one command buffer, each with its own slot of the frame uniform, and go
   to the GPU in one submit, or another when the batch is full or a model's materials
   are written otherwise for a later draw, as a shared pass's steps do. A clear, seed or
   merge of the buffer first submits what the batch holds, so each still runs in its
   place.

Every other decision of ADR-0264 stands.

<a id="consequences"></a>
## Consequences
- **Easier:** screen-space reflections at 4 samples cost about 3 ms of GPU less in the
  perf scene, and the scene pass no longer holds three multisampled targets of the
  canvas's size for them.
- **Harder:** above one sample a reflecting model is shaded twice, once in the pass and
  once, single-sampled, for the buffer, so the buffer's edges are one sample's, as they
  were before ADR-0264; the reflections read it as they did. Whether the pass writes the
  buffer depends on its samples, so both paths are kept and tested.
- **Not decided here:** a lighter format for the buffer; drawing only the reflecting
  primitives a reflection can reach.
- **Follow-up:** none. The batch, the switch and the tests land with this record.

<!-- Once accepted, only `status` and `superseded_by` may change (R-DOC-009), and the
     generated `adr-status` banner, which only `cargo xtask docs generate` writes (ADR-0038).
     A changed decision is a new ADR that supersedes this one. Not a tracked doc. -->
