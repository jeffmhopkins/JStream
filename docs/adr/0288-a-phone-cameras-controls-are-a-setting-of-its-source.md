<!-- @doc
id = "ADR-0288"
title = "A phone camera's controls are a setting of its source"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0288: A phone camera's controls are a setting of its source

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
A `remote_camera` source shows a phone's camera
([ADR-0283](0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)). The
maintainer asked for its camera controls: zoom, exposure, focus, white balance and the
torch. The phones in mind run Android. Their browsers expose these controls on the camera's
video track. `getCapabilities()` says which controls the camera offers, with their
ranges. `getSettings()` says where each one is now, and `applyConstraints()` sets them.
Each phone and each of its lenses offers a different set.

A `webcam` source already has camera controls (#1196). They are a `camera_controls`
setting, an object from a control's name to an integer or `"auto"`. The UI lists them
from `capture.targets`, which reads the device's ranges on the host. The engine sets each
change on the device. A phone's camera is not on the host. Only the page on the phone can
read its ranges and set them.

The maintainer also asked that the camera link be easy to open again from the phone, as a
shortcut saved to its home screen.

<a id="decision"></a>
## Decision
1. **The setting is the source's.** A `remote_camera` source has a live `camera_controls`
   setting of the new type `ParamType::RemoteCameraControls`. Its value has the same form
   and the same check as a `webcam`'s `camera_controls`. It is stored, undone and saved
   with the collection like any setting, so the phone's camera comes back as it was set
   when it connects again.
2. **The phone reports what it offers.** After `camera.attach`, and whenever its camera
   changes, the page sends `camera.report_controls`. This is a list of
   `CameraControlInfo` in whole numbers: `zoom` in hundredths (250 is 2.5×),
   `exposure_compensation` in hundredths of a stop, `exposure_time` in microseconds,
   `focus` in centimetres, `white_balance` in kelvin, `brightness`, `contrast`,
   `saturation` and `sharpness` as the camera counts them, and `torch` as 0 or 1.
   `exposure_time`, `focus` and `white_balance` carry `auto` when the camera has both a
   continuous and a manual mode for them. Only the session that feeds the source may
   report. The engine keeps the list while that feed lasts. `camera.controls` reads it,
   and `camera.controls_changed` carries each change, including the empty list when the
   feed ends.
3. **The phone follows the setting.** `camera.attach`'s answer carries the setting. After
   each edit, the engine compares each fed source's setting with what it last gave that
   feed. If they differ, it emits `camera.apply_controls` with the whole setting for that
   feed's channel. The page applies each control as a constraint set of its own, so a
   control the camera refuses leaves the others set.
4. **A change on the phone is an edit.** The page's controls panel shows only what the
   camera offers. Moving a control applies it to the camera at once. A moment after the
   last move, the page writes the setting with an ordinary `source.set_settings`. The
   phone is a paired device and may already edit the collection. JStream's Properties
   and the phone then show the same values. While a control is moving on the phone, the
   page ignores an `apply_controls` value for it, so a slow round trip can't pull the
   slider back.
5. **A home-screen shortcut.** The camera page links a web app manifest at
   `/camera/<source id>/manifest.webmanifest`. It is served behind the same gate as the
   page, and fetched with the device cookie. It starts at the page's own link, with the
   UI's app icon, in standalone display. Chrome's "Add to Home screen" then saves a
   shortcut that opens the same camera. With the network listener's self-signed
   certificate, Chrome saves a shortcut rather than installing an app. The shortcut stays
   paired for as long as the device cookie lasts.

<a id="consequences"></a>
## Consequences
- The controls live in one place, the source's setting. JStream and the phone each set
  them, and a later connection restores them.
- A phone's edit enters the undo history like any other client's.
- A UI shows a phone's controls only while a phone feeds the source. Without one, there
  are no ranges to show.
- The units are fixed by this ADR. A newer page may report other names, which pass the
  setting's check and are kept. An older UI shows the setting read-only (`Unknown`).
- Safari exposes few of these capabilities, so an iPhone shows few or no controls. The
  maintainer targets Android.
