# Protocol changelog

What each version of the protocol changed for a client, one line per version, newest first.
The number is `PROTOCOL_VERSION` in `src/version.rs`; how versions are numbered is in
[branches › Protocol versions](../../docs/process/branches.md#protocol). A bump adds its line at the top,
and the test `the_changelog_opens_on_the_current_version` holds the top line to the number.

- **0.236**: a binding's `trigger` takes `audio`: the program mix, a bus or a source, measured
  as an `audio` motion modifier measures it, crossing a level in dBFS (`on`: `rises` or `falls`).
- **0.235**: a binding's trigger takes `pilot` (`item_id`, and `on`: `use`, `enter` or `exit`):
  a walking or flying pilot runs it by pressing `use` (new in `PilotControls`) while looking at
  the item within reach, or by walking into or out of it. `PilotInfo.can_use` names the item a
  press would use now.
- **0.234**: a motion modifier's `property` takes `forward`, a distance along the item's
  heading (where its turn, tilt and rotation point its front): a `drift` flies an item ahead
  however it is turned.
- **0.233**: pilot mode drives vehicles: `PilotMode::Vehicle` with `pilot.set_enabled`'s
  `vehicle` (`PilotVehicle`: the item, its `PilotHandling` of free flight or ground, its top
  speed and which way its nose points) moves and turns an item of the scene, a camera
  anchored to it riding along; `PilotControls.roll` rolls it and `PilotInfo.vehicle` names it.
- **0.232**: `state.preview` answers what a batch of edits would change, field by field,
  before and after, without applying it.
- **0.231**: a value binding's `source_setting` or `filter_setting` target may name a `live`
  `enum` setting: the binding's value is the index of an option, from 0, rounded and kept within
  the list.
- **0.230**: a motion modifier's `property` takes `perspective`, the item's 3D viewing distance
  (`perspective_px`): added, never below 1 px; a `replace` modifier sets it, also on an item drawn
  orthographic.
- **0.229**: a show's overlay, sequence and audio tracks take `muted`: a running show skips a
  muted track's clips and cues as if it were empty, and an edit that mutes or unmutes it takes
  effect at the play head.
- **0.228**: `output.status` adds `key_unencrypted_file`, the file that holds the output's
  stream key unencrypted at rest (Linux with no Secret Service reachable), for a lasting
  warning.
- **0.227**: a walking pilot collides with the scene's models and stands on them, steps up
  low edges and falls under gravity; `PilotControls.jump` jumps, `PilotMode::Fly` flies freely
  through everything, and `PilotInfo.grounded` says whether a walker stands on something.
- **0.226**: pilot mode, a person walking a 3D scene in the first person: `pilot.set_enabled`
  turns it on or off for a scene family, `pilot.input` drives it, `scene.pilot` reads it and
  `pilot.changed` tells when it is turned on or off or someone starts or stops driving.
- **0.225**: `capture.targets` lists the Spout senders running on Windows
  (`CaptureTargetKind::Spout`, with `primary` for the active sender), which the `spout`
  source kind receives.
