<!-- @doc
id = "ADR-0270"
title = "A scene is warmed on request, and says when it is ready"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0270: A scene is warmed on request, and says when it is ready

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0117](0117-real-time-video-thread-model.md) §7 keeps scenes warm beside the
program, so showing one starts nothing. [ADR-0149](0149-where-warm-scenes-are-pinned.md)
ranks them: Preview, the kept-warm scenes (`keep_warm`), the bound scenes, then the
recent ones, within a count; [ADR-0150](0150-the-warm-scenes-gpu-byte-budget.md) adds a
GPU-byte limit. A show runner's upcoming scene is warm past both, beside Preview.

A warm scene's sources run, its models and stills stay uploaded on the program stage,
and every scene is drawn once on the snapshot thread when the collection opens, so the
program stage finds its shaders made. Two things are still missing for a person or a
script that runs a show by hand:

1. **No way to warm a scene for the next switch only.** `keep_warm` is an edit: it moves
   `rev`, is undone, is saved, and counts against the budget for good. A show that goes
   from one heavy scene, through a light one, to another heavy one wants the next heavy
   scene warm now, and nothing after it.
2. **No way to know a warm scene is ready.** A model takes a moment to load, and a scene
   changed after the collection opened, or whose sources were built again since, still
   compiles on its first program frame. Nothing reports when warming is done, so a
   script can't wait for it before it switches.

<a id="decision"></a>
## Decision
1. **`scene.warm` and `scene.cool`** (protocol 0.208) are actions, studio state like
   `studio.set_preview`: no `rev`, never undone, not saved. `scene.warm` keeps a scene
   warm past the count and the GPU-byte limit, as the upcoming scene is, until it goes on
   program, `scene.cool` lets it go, or it is deleted. In the warm order it comes after
   Preview and the upcoming scene, before the kept-warm ones, the longest warmed first. At
   most `MAX_WARM_SCENES` (8) are warmed this way; one more lets go of the one warmed
   longest ago, so a show that only ever warms never fills up. A keyframe scene is
   refused (`invalid_argument`): it is drawn through its parent, as `keep_warm` is.
   Warming the program scene changes nothing.
2. **Both are bindable and are timeline cues.** A hotkey, a trigger, a sequence's cue or a
   show's step can warm the next scene while the current one is on air. As a cue, each
   sets the state "warmth of a scene", so a seek runs only the last one for each scene.
   A plugin with the edit class may run them, as it may `studio.set_preview`.
3. **Ready.** A warm scene is ready when every source it draws (nested scenes'
   included) has settled (its latest build has started or failed, so a model has
   loaded), and, when the snapshot thread shares the program stage's GPU context, the
   scene has been drawn there once with what it draws now. The draw is a prime, as at
   collection open: small, with no captures. It is drawn again when a source it draws is
   built again (its settings changed) and when a batch makes or gives the scene new
   items or effects; until that prime is drawn the scene is not ready. `scene.warm` on a
   scene already warmed draws it again. Without a shared context there is nothing to
   make ahead, so settled sources are enough. A scene the byte limit leaves cold is never
   ready.
4. **Reporting.** `studio.get` gains `warm`: every warm scene in order, each with `by`
   (`preview`, `upcoming`, `request`, `keep_warm`, `binding` or `recent`), `ready` and
   `cold`. `studio.warm_changed` carries the same list whenever it changes, so a client
   waits for `ready` without polling. It names no client: what makes a scene ready is
   the engine's own work.
5. **Surfaces.** The Scenes list's row menu gains "Warm now" (and "Stop warming" once
   warmed) beside "Keep warm", and a scene warmed either way shows "warming", "ready" or
   "cold". So does the Preview scene in studio mode: it is always warm first
   ([ADR-0149](0149-where-warm-scenes-are-pinned.md)), and its readiness is followed like
   any warm scene's, so the scene put on preview is drawn ahead and the next Transition
   or Cut to it starts nothing; the badge says when it is ready. The bindings editor offers "Warm a scene" and "Stop warming a scene". The CLI
   gains `scene warm <id> [--wait]` and `scene cool <id>`; `--wait` returns once the scene
   is ready, and exits 6 if it stops being warm first. MCP carries both actions as
   reversible.

<a id="consequences"></a>
## Consequences
- **Easier:** a show can warm the next heavy scene while a light one is on air, and wait
  for it, so the cut to it neither loads nor compiles on program.
- **Harder:** warmed scenes sit outside both limits, so a script that warms eight heavy
  scenes holds all of them. The cap of eight, and their ending at the switch, bound it.
- **Limits that remain:** a prime only makes pipelines. The program stage still does its
  own first-draw work for a 3D scene the first time it draws it: the sky's bake, the
  first probe capture, the shadow maps. Drawing a warm scene once on the program stage
  itself, off screen, would close that at the cost of the GPU memory it then holds.
  Measured on the streaming machine (a Radeon 780M on Direct3D 12, a 24-model scene with
  every 3D extra on), a warmed scene's first frames showed no such cost, so that change
  isn't made. There, warming paid off for a switch that follows a scene's creation or
  change before its prime is drawn (a cold one stalled about 0.4 s on compiles; a warmed
  one waits for `ready`, 0.35 s at 1080p, and stalls on none). A change to a
  source's settings or filters that doesn't build it again is drawn ahead only once a
  batch marks the scenes that use it (#1889's follow-up).
- The GPU test that checks a warmed scene becomes ready on a shared device runs where
  there is a software adapter, as the other GPU tests do.
