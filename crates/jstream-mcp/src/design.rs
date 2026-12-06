//! Design guidance for agents that build what goes on screen, appended to the server
//! instructions (`server.rs`), so every client reads it before its first edit.
//!
//! A live test found agents could build any graphic the tools allow and still make poor
//! ones: flat full-saturation colours, thin type, boxes that didn't fit their text, nothing
//! aligned. The tools can't fix taste, so this says what a broadcast designer would: where
//! things go, which sizes, which faces and colours, and to look at the result before
//! calling it done. It names the `backdrop` and `text` settings that make graphics look
//! finished, the `shape` and `timer` kinds, how to group, scroll and animate, how to use 3D
//! placement and blend modes, how to layer light by role, use the light and framing filters
//! (bloom, glow, vignette, scanlines), the hologram effect and borders, mask, and build
//! reflections on glossy surfaces, how to build a 3D set with a scene camera, its depth of
//! field, a sky backdrop, 3D groups and a camera that rides with one, how to use 3D models
//! with live textures and reflections, and its paths through keyframes and orbits, which
//! transition to use (including a `stinger`), when to build a graphic as HTML in a
//! `browser` source, animated on one clock, or an audio visualiser on `jstream.levels()` or
//! one that follows MIDI on `jstream.midi()` and the `tempo.*` values, how a `midi` motion
//! modifier poses an item from a controller, how a `data` one follows a sender's live data
//! and colours a setting from it, how a value binding puts one on any other number, how a
//! channel gathers controls into one switched, faded value that anything can follow or be
//! scaled by, how a sequence's lanes move channels from where they are and what starts it,
//! and how to write a custom shader the Filters window's shader editor opens. Numbers are
//! for a 1920×1080 canvas and scale with it.

/// The guidance, as one paragraph of the server instructions.
pub(crate) const DESIGN: &str = "\
Designing what goes on screen: people judge graphics by broadcast standards, so build \
them like a broadcast designer. Read the canvas size from `state.get` (1920×1080 unless \
changed; the numbers here are for that size and scale with it). \
Layout: keep text and logos inside the title-safe area, 5% in from every edge (96 px \
left and right, 54 px top and bottom). Align elements to shared left edges and \
baselines, space them in multiples of 8 px, and leave room around them; don't centre \
everything or fill every corner. \
Backgrounds: start a scene from a `backdrop` source, a generated studio backdrop \
(`style` `canvas`, `muslin` or `paper`) with `color` and a darker `accent` of the same \
hue; a flat full-frame `color` source looks unfinished. Use one backdrop source for the \
scenes that share a look, so a `move` transition matches it instead of sliding it away. \
Shapes: draw plates, bars, chips, pills, badges, dots and dividers with a `shape` \
source whose `width` and `height` are its item's box: `radius` rounds a rectangle (half \
its height makes a pill), `shape` `ellipse` in a square box is a circle, `fill` \
`linear` or `radial` blends `color` into `color2` (keep a gradient subtle, two shades of \
one hue, such as #16325c to #0b2545 at `angle` 90), and `border_width` and \
`border_color` outline it. A `color` source fills its own size, so one placed in a box \
of another aspect is letterboxed by the default `fit` mode; use a shape. \
Type: a `text` source with `face` `bold` or `condensed_bold` for headlines and \
`regular` for supporting lines. At 1080p, headlines 56-72 px, supporting lines 32-40, \
tickers and captions 26-32; at most two sizes in one graphic. Uppercase headlines read \
better with `letter_spacing` 1-3. Text over a picture needs a soft shadow \
(`shadow_color` black at about 60% alpha, `shadow_y` 2-4, `shadow_blur` 8-12) or a plate \
behind it. \
Colour: one base colour, one accent and neutrals. Prefer deep, slightly muted colours \
(a news red like #c8102e, a navy like #0b2545) to pure primaries like #ff0000, and \
off-white text (#f4f4f2) to pure white on large plates. Check contrast: light text on \
dark plates or dark on light, never mid on mid. \
A lower third: a plate shape whose left edge sits at the safe area (x 96-120) and \
bottom about 120 px above the canvas bottom, about 100-130 px tall for a headline with \
an optional smaller line under it; an accent strip 8-12 px wide on its left; text inset \
24-32 px from the plate's edge and centred on it vertically. Give the plate a \
`drop_shadow` filter (blur about 20, offset 4-8, black at about 50%). \
A ticker: a full-width bar shape with a label plate at its left, above the text in the \
stack; the text source holds the headlines with a separator such as •, is wider than \
the bar (repeat the headlines if not), and has a `scroll` filter with `speed_x` -80 to \
-120 (negative moves left) and `gap_x` about 80 so the end doesn't run into the start. \
A countdown or clock: a `timer` source (`mode` `countdown` with `duration` in seconds \
and an `end_text` such as LIVE, `stopwatch`, or `clock` with a `clock_format` and an \
optional IANA `time_zone`), styled like `text`. Its frame keeps one size whatever it \
shows, so size its item once from `source.sizes`; editing its look keeps it counting, \
and changing `mode` or `duration` restarts it. A countdown or stopwatch starts again each \
time its scene goes on program; to run it again at any other moment, use the \
`source.restart` action or change `restart` to any other number. \
A graphic of several parts that should read as one (a scoreboard, a framed camera \
with its name bar): build it in its own scene, place that scene with a `scene` source, \
crop the item to the graphic's bounds, and put `rounded_corners` and `drop_shadow` in \
the item's effects (`filter.add` with owner `item`), which clip and shadow it as one. \
Fit boxes to content: a new text source draws at its own size, so read it from \
`source.sizes` (or a `source.size_changed` event) and give its item that size, rather \
than guessing a box; with the default `fit` mode a wrong box shrinks or offsets the \
text. \
A look no built-in filter makes: write it as a custom shader, an effect pack from \
`pack.write` that a person can then open and edit in the Filters window (Edit shader…). \
Give a new pack ID `custom-<word>` (not one `pack.list` has) one effect `shader` whose \
`shader` is `shader.wgsl`. In that file put a `// @name <Name>` line and one \
`// @param <id> <type> = <default> \"Label\"` line per setting, matching the manifest's \
`[[effect.param]]` list: `float 0..1 = 0.5`, `int 0..64 = 8`, `bool = true`, \
`color = #ff9a3cff` or `enum soft|hard = soft`. The shader defines \
`@fragment fn fs(in: VsOut) -> @location(0) vec4<f32>`, reads the input with \
`src(in.uv)` (premultiplied linear) and each setting as `p.<id>`. To rename a \
setting, add a `// @renamed <old> <new>` line, raise the effect's `version` by one and \
add `renames = { <old> = \"<new>\" }`, keeping earlier entries with each pointed at \
the newest ID. When the new version loads, the engine moves every existing filter's \
value to the new ID. \
A generated picture works the same way, renames included, as a shader source a person can edit from its \
Properties (Edit shader…): one `[[source]]` `shader` with `width`, `height` and one \
`[[source.pass]]` `previous` drawing `shader.wgsl`, whose `fs` returns the picture. \
Its `// @size <w>x<h>` line sets the default size, `// @feedback` adds `previous` to \
the pass's inputs, `// @audio` sets `audio = true` and adds `audio`, and a \
`// @param <id> scene \"Label\"` line is a `scene` setting, also an input. \
A Shadertoy shader (GLSL defining `void mainImage(out vec4 fragColor, in vec2 fragCoord)`) \
runs as written: name the pass's file `shader.glsl` instead, keep the same annotations as \
`//` comments, and add `// @iChannel<n> <name>` lines (`previous`, `audio`, `keyboard` or a `scene` \
setting) whose names, in channel order with `\"\"` for a gap, are the pass's `inputs`; \
settings read by their IDs. `// @mouse` gives it mouse settings `iMouse` reads, and each \
`// @key <code> \"Label\"` line a switch `key_<code>` the `keyboard` channel reads; a \
cube map is `cubes = { <name> = [six face images, +X -X +Y -Y +Z -Z] }` in a pack, read \
on a channel with a direction. A multi-buffer one is a pack written by hand: one `.glsl` \
pass per buffer tab, the image tab last, each pass's `inputs` its channels, an optional \
`common = \"common.glsl\"`. \
Motion: animate with keyframe scenes. Build the graphic's off state as a scene (a \
plate 10 px wide or cropped to nothing, text at opacity 0), add its on state with \
`scene.create_variant`, override geometry, crop and opacity per item there, make a \
`move` transition preset (`transition.create`, 500-800 ms, `ease_out`) and switch \
between them with it. Reveal text with a crop that opens with its plate rather than a \
fade over it, and stagger the parts with `item.set_transition` `delay_ms` (0, 120, \
200). To lead with a part in one move and trail with it in another, give each keyframe \
its own order with `item.set_timing` (the keyframe's `scene_id`, the item, and a \
`timing` of `delay_ms`, `easing` and `duration_ms`), which applies only to switches into \
that keyframe. Easings: `ease_out` for arrivals, `ease_in` for exits, `hold` for a jump \
at a set time, and `{\"cubic_bezier\": {x1, y1, x2, y2}}` (y up to 3) for an overshoot. \
Items with no partner in the other scene appear and disappear by their \
transition's `appear` and `disappear` (`slide`, `scale` or `fade`). Keep moves under a \
second and ease them; a cut beats a slow move. A variant that overrides an item's \
geometry stores the whole geometry, so nudging x there also fixes its size and angles \
against later edits to the item in the parent scene; finish an item's size and angles \
in the parent first, and override geometry only on the items that move. \
A variant can override an item's effects too (`item.set_effects`): keep the same \
effects in the same order and change only their numbers or colours (a blur radius, a \
colour grade), and a `move` blends them with the item; another list, or another mask \
scene or image, cross-fades it instead. \
Depth and blending: a keyframe variant can override an item's 3D placement, so a `move` \
interpolates it: `tilt_deg` (top edge away), `turn_deg` (right edge away), `depth_px` \
and `perspective_px` (about 1200-2000 for a natural look). A plate that flips down \
from `tilt_deg` -90 to 0, or a card that turns in from `turn_deg` 70, reads as a \
designed move; keep angles under 90 and pair them with opacity. `item.set_blend` sets \
how an item composites: `screen` or `additive` for light leaks, glints and glows over \
the picture, `multiply` for shadows and textures, `overlay` for a tinted wash; most \
items stay `normal`. Opacity is a blend's amount: below 1 it mixes what is below the \
item with the blended result, so a half-strength `overlay` is the mode at 0.5. \
Opacity goes up to 4 (400%): above 1 it multiplies the item's \
light without covering more, so an `additive` glow or a blurred, masked reflection can \
be brighter than its source draws it. \
Light and framing filters: `bloom` makes the bright parts of any picture give off \
light, an opaque camera included (`threshold` about 0.7, `intensity` 0.5-1.5, `radius` \
16-40); `glow` lights the transparent area around a shape (a logo, text, a keyed \
person), so on an opaque picture it shows only past its edge, as an item effect. As \
item effects, `glow`, `drop_shadow` and `outline` draw past the item's box. A \
`vignette` tints the edges towards its `color` (`blend` `normal`) or darkens by it \
(`multiply`), as an ellipse that follows the frame or a `round` circle around \
`center_x`, `center_y`; `strength` is the linear share of the colour, so a dark one \
looks half as bright at the edge near 0.8. Its looks: subtle (`strength` 0.55, `radius` \
0.5, `softness` 0.7), cinematic (0.85, 0.3, 0.7) and spotlight (1, 0.15, 0.45, \
`shape` `round`). \
Screens and old footage: `scanlines` darkens lines every `spacing` px (`strength`, \
`thickness`), rolls them at `speed` px/s, splits red from blue by `rgb_offset` px, and \
adds `grain` and `flicker` that change every frame on the engine's clock. Its looks: \
monitor (`strength` 0.25, `spacing` 3), CRT (0.45, 4, `speed` 12, `rgb_offset` 1.5, \
`grain` 0.08, `flicker` 0.15) and film grain (`strength` 0, `grain` 0.3, `flicker` \
0.1); use it on a monitor's screen item or a whole overlay instead of a page. \
Holograms: a `hologram` effect turns any picture (a camera, a screen capture, a page) \
into a projection: its light takes `color` by `tint`, its dark parts turn see-through \
(`see_through`), with rolling `lines`, a `sweep` band, an `edge` glow, `flicker`, \
`glitch`, `fringe` and `grain`, and `reveal` draws it in from `reveal_from` behind a \
bright line. In a 3D scene, give the card the effect and blend mode `additive`, add a \
faint card of soft light a few centimetres in front of it for depth, show and hide the \
cards with `item.show` and `item.hide` (a timeline staggers them), and `item.set_source` \
on the card changes what it shows. Cards behind a model's centre sort under it: draw \
them after it with the camera's `depth_sort` off. \
Borders: one `border` item effect frames an item: `radius` (or `corners` `each` with \
`radius_top_left` and the rest) rounds it and, with `clip` on, the picture with it; \
`width` and `color` stroke inside the edge, `outer_width`, `outer_gap` and \
`outer_color` past it; `style` `double`, `dashed` (`dash`, `gap`) or `dotted`; `fill` \
`linear` (`angle`) or `conic` to `color2`; `speed` (px/s) moves dashes and gradients \
round, or with `speed_unit` `beats` they lap the edge every `lap_beats` beats of the \
MIDI clock, on the beat (4 is a bar). Its looks: card (`width` 1, `color` #ffffff33, `radius` 16), neon (`width` 3, \
`radius` 24, `fill` `conic` #00e5ff to #ff2bd6, `speed` 120, `outer_width` 2, \
`outer_gap` 4, `outer_color` #00e5ff66) and broadcast frame (`width` 9, `style` \
`double`, `color` #f4f4f2, `outer_width` 2, `outer_color` #0b2545). An ornate frame \
from an image: `frame` (an image asset) draws the inner stroke as a 9-slice, its \
corners `frame_slice` image px square kept whole at `width` px and its edges \
`frame_edges` `stretch` or `tile`. Stack effects in \
order: the border (or `rounded_corners`, a vignette, a mask) first, then \
`drop_shadow` or `glow`, which follow the rounded shape; a neon look is a conic \
border with a `glow` of the same hue after it. \
Layering: build a scene as separate layers by role (the background, what glows or \
emits light, the light it throws onto nearby surfaces, and the foreground frame or \
set in front of it), each with its own mask and blend, so lighting and reflections \
stay consistent when one of them changes. Light is `additive` (or `screen`): glows, \
flares, beams, sparks. Matter is `normal`: smoke, objects, plates, people. An effect \
that mixes both (an explosion, a fire) reads as solid only when its matter is drawn \
normally and just its bright core is added. Masks: `image_mask` cuts an item by an \
image's alpha or luma (`mode`), and `scene_mask` by a scene's picture, so a mask can \
be drawn with `shape` sources instead of a file: a `linear` fill from white to black \
is a ramp with `mode` `luma`, or from white to transparent with the default `alpha`. \
A file setting, such as an `image` source's `file` or `image_mask`'s `image`, takes an \
asset reference, `{\"type\": \"asset\", \"root\": \"absolute\", \"path\": \"/path/to/pic.png\"}` \
(or `root` `collection` with a path relative to the collection file's folder), not a bare \
path. \
Reflections on glossy surfaces (a desk, a floor, glass, a screen): reflect the \
composite the viewer sees, never each layer on its own, or the layers won't line up. \
Put what is reflected in one scene or group and place it again with a `scene` source, \
with `flip_v` on and `fit_mode` `stretch`, its top edge on the surface's edge nearest \
the reflected thing, so each surface mirrors from its own edge; squash its height to \
suit the viewing angle (flatter for a surface seen at a low angle) and give it a small \
`blur` in its effects, more for a rougher surface. A mask drawn for the canvas would be \
stretched over that item's squashed box, not the canvas, so put the flipped item in a \
group of its own, place the group full-frame and unflipped, and put the `image_mask` \
(or `scene_mask`) on that outer placement's effects, with `item.set_blend` `additive` \
and the opacity there. Mask the specific surfaces that would shine, each with a \
fresnel ramp (stronger toward the edge seen at a grazing angle), never one broad sheen \
over the whole picture. A glossy edge or rim is the same composite again, unflipped, \
with a wider blur, an edge mask and `additive`. Keep a reflection on glass at a low \
opacity (often 5-15%): tune it in JStream, and check it over the brightest and the \
darkest background it will sit on. \
Blending space: `canvas.set_blending` picks the space every mode mixes in, for the \
whole project. `srgb`, the default, mixes as a browser and design tools do, so a design \
made in HTML or a design tool keeps its look when rebuilt natively, and soft veils, \
shadows and glows keep the strength they had there. `linear` mixes light as it adds, \
which suits glows, light leaks and fades over camera footage, but makes a faint white \
veil about twice as bright as in a browser. Choose it once, before tuning opacities, \
since switching changes every blended item's look; `state.get` reports it as `blending`. \
3D sets: `scene.set_camera` gives a scene a camera (`position`, `target`, `fov_deg`, \
`roll_deg`), and then every item sits in one 3D space: `geometry.center` is its x and \
y, `depth_px` its z (toward the viewer), and its rotation, `tilt_deg` and `turn_deg` \
turn it about its centre; its own `perspective_px` is ignored. The canvas is the plane \
z = 0 seen from straight in front: the framing camera looks at the canvas centre \
(`target` x 960, y 540, z 0 at 1080p) from `position` z = (height / 2) / tan(fov / 2), \
about 1304 at the default 45°, and through it a flat item lands exactly on its 2D \
box, so start there and move the camera. A floor is an item with `tilt_deg` 90 placed \
low, a wall one pushed back with negative `depth_px`; items draw far to near. Move \
the camera with a keyframe scene that overrides it (`scene.set_camera` on the \
variant) and a `move` transition, which glides the camera with the items. A 2D \
scene's keyframe may have a camera of its own too: a `move` into it starts from the \
framing camera, so a flat 2D layout tilts or pushes into 3D and back; keep the 2D \
side's items flat (no tilt, turn or depth), or the move fades. For a camera move \
through several shots, make a keyframe scene per shot and switch to the last with \
`via` naming the others in order (`scene.switch` `{scene_id, via: [..], preset_id}`, \
up to 8): the camera and every item pass through each shot on one smooth curve, \
without stopping, in the preset's duration, which beats chaining switches that stop \
at each shot. To circle a subject instead of cutting across toward it, give the \
`move` preset `camera_path` `orbit`: the camera keeps its distance from its target \
as it turns. A Move turns a model or card that changes several angles at once as one \
rotation. Depth of \
field: `focus_px` is the distance along the view that stays sharp and `blur_px` (0-64) \
how soft the far background gets; things nearer or farther blur in proportion. A soft \
backdrop behind a presenter is `blur_px` 4-8 focused on the presenter's distance; pull \
focus with two keyframe scenes that differ only in `focus_px` and a `move` transition. \
`blur_px` is the aperture: 0 keeps everything sharp. With `autofocus: true` the camera \
focuses each frame on the nearest item at the centre of the frame, gliding there (an \
item blended any way but `normal`, such as an additive glow or hologram, or under half \
opaque, is seen through, so it doesn't steal the focus), and \
`focus_px` is only where it starts; a camera motion modifier on `autofocus` (on at 0.5 \
or more, added to 1 when the camera's switch is on) lets a CC button switch it. \
Models blur too, each part by its own distance, so a near part of a model goes soft \
while the focus sits on something past it. \
With `fixed_aperture: true` the blur behaves like a real lens: `blur_px` is the blur of \
the framing camera (45°, focused at its framing distance), and zooming in (a smaller \
`fov_deg`) or focusing closer softens the background, by the square of the zoom and the \
inverse of the focus distance; a dolly zoom (moving the camera back while narrowing \
`fov_deg` to keep the subject's size) then softens the background as it goes. \
A camera can move on its own: `scene.set_camera_motion` gives it up to 32 modifiers, the \
kinds and clocks of `item.set_motion` (all but `audio`), on `position_x`/`_y`/`_z`, \
`target_x`/`_y`/`_z`, `pan`, `tilt` (degrees, turning the view about the camera), `fov`, \
`roll`, `focus`, `blur` or `autofocus`; a slow `wiggle` of 4-8 px on the position is a hand-held \
camera. A `midi` modifier there takes the same fields as an item's (`controller`, \
`channel`, `input`: leave it out for any input, which is how to read the live JTunnel sender, \
`from`, `to`, `smoothing_ms`), so a \
fader or knob moves, turns or zooms the camera; a controller reads 0 until it is first \
sent, so make `from` the value at rest (0 keeps the stored view). A `data` one follows a \
DAW's live data the same way. To follow the pointer over a screen capture, add a `follow_pointer` \
filter to the effects of an item showing a `display` or `window` source (`filter.add` \
on the `item` owner); `scene.set_camera_follow` is a shortcut that does the \
same. The scene's camera glides after the pointer at an angle (`yaw_deg`, \
`pitch_deg`), keeps the capture filling the frame, keeps the pointer inside \
`safe_margin_pct` (default 10% a side) and, with `blur_px` above 0, focuses where it \
looks; a 2D scene gets a camera for it. `zoom` (1-4) is its resting zoom; \
`scene.zoom_camera` steps it live by 1.25 a step, and is what a zoom hotkey binds. \
With `hold_zoom` (on by default) the zoom stays where it is set and near the \
capture's edges the camera only pans; off, it pulls back on fast moves and moves in at \
the corners. \
Turning the filter off returns the camera to where it was. Camera motion and the \
follow belong to the scene's family: set them on the parent, not a keyframe scene. \
To reframe a 3D scene live without an edit, `scene.aim_camera` pans and tilts its \
camera in degrees from the stored view and zooms it (1-8), gliding there; the aim \
`{pan_deg: 0, tilt_deg: 0, zoom: 1}` is the stored camera, and `scene.camera_aim` \
reads it. \
3D models: a `model` source is a solid object placed by an item like any source, its \
box giving its size and its turn, tilt and depth its pose, in a 2D scene or a 3D set. \
Use a built-in `shape` (`cube`, `sphere`, `cylinder`, `cone`, `plane`) with `color`, \
`metallic` and `roughness` for simple set pieces, and `shape` `file` with a glTF file \
(`.glb`) for an asset made in a 3D tool. `lighting` `studio` lights it well from any \
angle with no setup; `unlit` shows its colours as authored, for flat-shaded or baked \
assets; `scene` lights it with the scene's light sources. A file's materials keep their \
own metalness and roughness unless `override_surface` puts `metallic` and `roughness` \
over them all. A file with animations plays the one `animation` names, or the one \
`animation_clip` picks by number (from 1); `animation_position` (0-1) moves it along, \
and at `animation_speed` 0 holds it there, so a value binding scrubs it. \
To put a live picture on it \
(a camera on a screen, a page on a panel, a shader on a sphere), set `texture` to that \
source; `texture_material` names what of a file it goes on: a material, or a node or \
mesh by its name, such as its screen. A model with several screens takes a picture on \
each: `texture_2` to `texture_16`, each with its `texture_material_2` (and so on) \
naming its screen, every one drawn at the resolution it is seen at; where the screens \
share one texture's coordinates (an atlas), `texture_region` (`texture_region_2` and \
so on) gives the part a screen covers, as `x y width height` from 0 to 1. To change a \
file's own texture rather than replace it (tint it, filter it, animate it, layer a \
shader or text over it), `source.sizes` lists the model's `textures` by material: \
place a `model_texture` source of the same `file` and that `material` stretched over \
a scene of its own, add filters and layers there, and set a texture slot to a `scene` \
source of that scene with its material named. Each listed texture has a `map`: a \
material's `emissive` map (what glows: screens, lights) and `normal` map (relief) are \
listed too, and layered the same way with the source's `map` and the slot's \
`texture_map` (`texture_map_2` and so on) set to it; an emissive picture glows from \
the part, and a normal map picture is read as a normal map's image. `reflection` gives it surroundings to reflect: a sky or studio still, a shader, \
or a `scene` source of a separate scene built as its surroundings so a glossy model \
mirrors a room (not the scene the model is in, which shows the model itself and is \
refused as a cycle). Pair a low `roughness` with `metallic` 1 for \
chrome, and keep `roughness` 0.4-0.7 for most props, which read better than mirrors. \
A sky all around a 3D set (open sky, a city, space) is a `light` source of `type` \
`environment` placed in the scene with `backdrop` on: it fills everything behind the \
items, infinitely far away, so it turns as the camera looks around and never shifts \
as the camera moves, and its `image` takes an equirectangular panorama (2:1, centre \
straight ahead) or any live source in its place. `stars` (0-1, about 0.3-0.6 for a \
clear night or deep space, on dark sky colours) scatters fixed points of light over \
it, `star_brightness` sets how bright, the item's `turn_deg` spins the sky, and the \
same sky lights scene-lit models. For deep space add `nebula` (0.4-0.8) in two colours \
(`nebula_color`, `nebula_color_2`; keep them deep and saturated, the clouds glow over \
black) and a `galaxy` band (0.3-0.7); `sky_seed` picks another layout and another kind \
of nebula (large or small clouds, sparse wisps or a full cloudscape, calm or churning, \
threaded, dusty, gathered or spread), so try a few seeds. Settings aren't keyframed: \
for a sky that changes between keyframe scenes, give each scene its own environment \
light source (another seed or colours), and a transition cross-fades the skies. `warp` \
(0-1) streams the sky past toward its centre ahead: stars stretch into streaks that \
burst out ahead, slide past at the sides and converge behind, right from any camera \
angle; they crowd ahead in bluer, brighter light and thin behind in redder, dimmer \
light over a blue glow ahead, and the nebulae and band fade out as it builds and zoom \
back out from straight ahead as it drops. \
One `source.set_settings` of `warp` jumps: the sky accelerates to it over \
`warp_ramp_s` (default 1.5 s) by itself, and setting 0 slows back out; 0.6-1 is a \
jump, about 0.05-0.15 a slow cruise. Add a brief white flash card or `bloom` at the \
jump for punch. The sky's numbers and colours also follow motion modifiers on the \
light's item (property `source`, `source` naming `warp`, `stars`, `star_brightness`, \
`nebula`, `galaxy`, `intensity` or a `*_color`): an `audio` modifier on `warp` surges \
the sky with the music, and a DAW `data` modifier on `warp` from the transport jumps \
to warp while it plays. A driven `warp` still ramps. For a set that is a vehicle turned \
by turning its sky (the light's item or its 3D groups), `warp_aim: \"ahead\"` makes each \
warp travel along the scene's straight ahead (-z) wherever the sky was turned when it \
starts (the backdrop cross-fades to a sky laid out around that way and keeps it after), \
and `warp_look_deg` (default 10) is how far turning can swing the travel while at warp. \
To arrive somewhere after each warp, put flat pictures (a planet, a nebula; transparent \
around them) as items of a scene of their own and name it in the light's `sky_pictures`: \
the backdrop shows one, pinned in the sky near straight ahead, picks another at random as \
each warp drops out, and lights the scene from it in its colour (`sky_picture_deg`, \
default 30, is the width of a picture whose item spans the canvas, and an item half as \
wide shows its picture half as wide, so size each item to the sky it should span; \
`sky_picture_light`, default 1, how much it lights; `sky_picture_reveal`, default \
`with_stars`, fades it in with the nebulae as the stars slow, and `at_once` has it there \
in full early in the drop, so it is waiting as the warp ends). For a planet with its sun elsewhere \
in the sky, make one arrival a scene source showing a scene of up to four pictures: its \
bottom item (the planet) shows near straight ahead, each other is placed by its item's \
`turn_deg` (to the right) and `tilt_deg` (up) from it, and the top one (the sun) lights \
the scene. \
A flat photo stretched as a panorama smears toward \
the top and bottom, so prefer a real panorama or the procedural sky. \
For ground to stand on, set the same environment light's `ground_surface` (`grass`, \
`sand`, `water`, `rock`, `snow`, `studio` or `grid`; default `none`): an endless level \
plane at `ground_height_px` (default 1080, the canvas's bottom edge; put models' bottoms \
on it), lit by the scene's lights and sky, taking the shadows of lights with `shadows` \
on, and hazing into the backdrop's horizon far away, so no edge ever shows. \
`ground_scale_px` (default 300) is about a metre of the surface or one grid cell, \
`ground_tint` colours it (and the grid's lines), and `ground_fade_px` is how far it \
reaches. It draws under every item and hides nothing below it, so keep items above it. \
It is in the scene's depth, so `depth_fog` and ambient occlusion treat it as they treat \
the items standing on it, and a camera's depth of field blurs it by its distance. \
Water, the studio floor and the grid mirror the items above them; \
`ground_reflection` (0 to 1, default 1) sets how strongly, and 0 saves drawing the \
scene a second time each frame. Don't add `floor_reflection` in the same plane over a \
mirroring ground, or the items show twice. \
A group placed in a 3D scene is one flat card unless it shares the space: \
`scene.set_options` with `share_space` on the group draws each of its children in the \
scene, placed through the group item's pose (its centre, `depth_px`, rotation, tilt, \
turn and a uniform scale), so a rig of models, cards and lights moves, sways and \
keyframes as one through its one item while each part keeps its own sort, focus, light \
and shadow; nested sharing groups compose. Such a group drops its own crop, flips, \
blend, effects and filters (put them on the children), and its item's opacity \
multiplies theirs. A sharing group is also a pivot: put a moving part (a lever, a door) \
in one whose centre is on the hinge, and drive the group item's `tilt_deg`, `turn_deg` \
or rotation to swing it. `scene.set_camera_anchor` names such a group item to make the \
scene's camera ride with it: its `position` and `target` are then in the group's \
pixels, so a camera set inside a moving rig stays there, aimed live from inside it. \
The anchor belongs to the family, and is ignored while a follow camera is set, or \
when it names anything but a sharing group's item: it is stored without an error, so \
read back `camera_anchor` and look. \
Put \
graphics that must stay flat (a lower third, a ticker) in a 2D scene above a `scene` \
source of the 3D set. \
Transitions between scenes: `fade` for calm changes, `move` when the scenes share \
items, and `stinger` for a branded wipe. A stinger preset (`transition.create`, kind \
`stinger`, about 800-1200 ms) names a `scene` it plays over the switch and a `cut_ms` \
(about half the duration) when the picture under it cuts. Build that scene like any \
graphic: full-height bars, panels or a logo plate that together cover the canvas at \
the cut. Each of its items comes in by its own `item.set_transition` `appear` effect \
and `delay_ms`, holds over the cut and goes by its `disappear` effect after it, so \
`slide` panels close in from the nearest edges and open out again (staggered by \
40-80 ms with `delay_ms`, or by stacking order with the preset's `stagger_ms`), and \
`scale` plates pop in and out; for a one-way sweep or anything more choreographed, use \
an HTML stinger. Make sure the bars cover the whole canvas at `cut_ms`, check \
with `video.snapshot` mid-switch, and make it the scenes' `transition_in` \
(`scene.set_transitions`) or name it in the switch. An HTML stinger is a `browser` \
source with `restart_on_show` on, so it plays from the start each time; the reload \
takes a page load, during which the stinger is transparent (never the end of its \
previous run), so start and end its animation transparent, keep it light (inline, \
no remote assets) and leave a few hundred ms before `cut_ms`. \
HTML graphics: for a layout the built-in kinds can't draw (rich type, icons, tables, \
SVG, CSS gradients, blend modes or 3D transforms, choreographed CSS animation), make a \
`browser` source and give it the whole page in `html`, its CSS and scripts inline. Set \
its `width` and `height` to the canvas and place its item full-frame, or to the \
graphic's bounds; the default `css` makes the page transparent, so draw only the \
graphic and leave `body` without a background. Fonts and images can come from https \
URLs (such as Google Fonts), not from local files. Animate the entrance with CSS \
`@keyframes` that run once on load, with `animation-fill-mode: both`. Continuous motion \
(a sway, a drift, a pulse, a scan) belongs on items, not in pages: `item.set_motion` \
gives an item up to 32 modifiers (`wiggle`, `oscillate` or `drift` on `x`, `y`, `scale`, \
`rotation`, `tilt`, `turn`, `depth`, `opacity` or a crop edge), which the engine draws \
each frame from one clock, so every item, mask and nested scene showing the same \
modifiers moves in step. Put a sway on a group's item to move the group and its masks as \
one, and give a keyframe scene its own list (`scene_id`) to calm or quicken it across a \
`move`. Use `clock` `shown` for motion that should start fresh each time the item is \
shown. For a one-shot jolt or shake (an impact, a kick), add an `impulse` modifier \
(`amplitude`, `frequency_hz`, `decay_per_s`, `duration_ms`) on `clock` `triggered` and \
fire it with `item.trigger_motion`, instead of stepping the item call by call; fire a \
group's item to shake the group and its masks together. \
For lights, meters or a logo that react to the music, use an `audio` modifier \
instead of a page that fakes the beat: it follows the program mix (or a bus, `audio`, or \
a source, `audio_source`) by `level`, `peak`, `onset` or a `band` (`low_hz`..`high_hz`, \
such as 40..120 for a kick), with `attack_ms` and `release_ms`, mapped from `floor_db` \
to `ceiling_db` onto `from`..`to`. On `opacity`, `from` -0.6 and `to` 0 dims a light to \
40% between beats. It hears only while an output runs. \
To let a performer pose an item live from a MIDI controller (a fader that slides a \
panel, a knob that turns a dial, a lever that tilts), use a `midi` modifier: it follows \
a `control` (`cc` with its `controller` 0 to 127, `pitch_bend` or `pressure`) on a \
`channel` 1 to 16 (omit for any) from an `input` by name (omit for any), maps the \
controller's lowest to `from` and its highest to `to` (below `from` to invert) through \
a `curve`, and glides to each new value over `smoothing_ms` (default 50; 0 jumps at \
once, which suits a switch or a cut). It works on every property and on an effect \
setting, rests at `from` until the controller sends, and shows in previews too. It \
moves a whole item, never a node inside a model, so a part that moves on its own (a \
lever, a door) is a model file of its own, placed as its own item; a model turns about \
its bounds' centre. \
To make an item follow live data a sender sends (a light lit while the transport plays, \
a panel that shows while a clip records), use a `data` modifier: find the sender's \
`input`, the message's `key` and a `field` (a dotted path such as `slots.0.state`, empty \
for the whole message) with `data.list` and `data.get`. A number maps from `range` \
(default 0..1, so `true` and `false` read 1 and 0) onto `from`..`to`; a text reads its \
level 0 to 1 from `states`, such as `{\"recording\": 1, \"playing\": 0.5}`, and any other \
text 0. It glides over `smoothing_ms` (default 50; 0 jumps, which suits a switch), and \
rests at `from` while the field is absent. On `opacity`, `from` -1 and `to` 0 shows an \
item only while the field reads 1. A scene camera takes `data` modifiers too. \
To colour something from the DAW (a light in a track's own colour, a clip lamp red while \
recording), put a `data` modifier on a colour setting (`property` `source` with \
`source: {param: \"color\"}`, a material's `emissive`, or an effect's colour) with \
`color_from` `field` for a field that is `#rrggbb` (a track's `color`), or `palette` \
with `palette` mapping each text to a colour, such as `{\"recording\": \"#ff2020\", \
\"playing\": \"#20ff40\"}`. While the field gives a colour it replaces the setting's own, \
blended over `smoothing_ms`; otherwise the setting's own colour shows. \
To make an effect itself pulse (a border's `width`, a glow's `radius` or `strength`, a \
blur's `radius`), give the item a modifier with `property` `effect` and \
`effect: {filter_id, param}` naming one of its own effects and a number or colour \
setting of it: any kind and clock works, its value is added to a number and kept \
within the setting's range, or added to a colour's red, green and blue as a fraction \
of full (0.3 lightens it), so an `audio` modifier with `from` 0 and `to` 6 on a border's `width` \
thickens it by up to 6 px on each beat. \
To put a controller or a sender's field on anything else that takes a number (a filter \
on a source, a scene, the master or an output, video or audio; a live setting of any \
source; a source's or a bus's fader; a send), use a value binding: `binding.set_value` \
with a `binding_id`, the `midi` or `data` fields a modifier takes (`kind`, `controller`, \
`channel`, `input`, `smoothing_ms`, `curve`, `from`, `to`), and a `target` \
(`source_setting` or `filter_setting` with its `param`, `source_gain`, `bus_gain`, \
`send_gain`, or `ptz_axis` with a PTZ `camera` name and an `axis`: `pan`, `tilt`, `zoom` or \
`focus`, in the head's own counts, which aims the head rather than changing a setting). Its value replaces the setting, in the setting's unit and kept within its \
range (a fader in dB, so `from` -60 and `to` 0 is a usable throw; a `bool` is on at one \
half), once the control first moves, so the project opens as saved; nothing is stored, \
and `binding.clear_value` hands the setting back. Only `live` settings take one \
(`kind.describe` marks them). An item's placement, effects and source settings and a \
camera take modifiers instead, which add to what is stored. `width` and `height` stretch \
an item's box alone, as `scale` does both. \
When several things should follow one control (a master power switch, a lights \
level for a scene), make a channel: `channel.set` stores a `channel_id`, a `name` (written as a path from the \
object to what it sets, its parts joined by `.`, `Logo.Opacity` or `Stage.Key light.Level`, \
which the app's Sequence panel groups and folds lanes by), up \
to 8 `inputs` (the `midi`, `data` or `channel` fields a modifier takes; a `note` \
control reads 1 while its note is held), how they `combine` (`latest`, `max`, `min`, \
`sum`, `product`, `average`), `average_ms`, `rise_ms` and `fall_ms` fades, a `curve`, a \
`default`, a `scene_id` whose going on program puts it back to its default, and `on` with \
an `off_value`. Its value, 0 to 1, lives only while JStream runs. Follow it with a \
modifier or value binding of `kind` `channel` and its `channel_id`, or scale one by it \
with `amount` set to the channel's ID (a missing channel scales by 1). \
`channel.set_value` (with an optional `fade_ms`), `channel.nudge` and `channel.switch` \
(`on`, `off` or `toggle`) change it; a hotkey or a timeline cue can run them, and \
`channel.values` reads every channel's value and what last drove it. \
For an audio visualiser that the built-in `spectrum` and `waveform` kinds can't draw (a \
scrolling spectrogram, a custom meter), build an HTML page on `jstream.levels()`: set the \
`browser` source's `page_api`, `page_api_audio` and `page_api_bus` (the bus it shows, \
never a microphone bus it doesn't), and in the page listen for `levels` events, each \
`{peak: [l, r], rms: [l, r], bands}` with 64 bands from 20 Hz to 20 kHz, lowest first, \
each 0 to 1. A spectrogram draws each reading as one column of a canvas, shifting the \
canvas left by a column first; on a `null` reading (no output runs, or the bus is gone) \
it draws nothing. The page gets at most one reading per frame of its `fps`, and only \
while an output runs. \
For a page that plays along with a performer (notes lighting up, a beat counter, a \
controller-driven graphic), set the `browser` source's `page_api` and `page_api_midi`, \
and `page_api_midi_input` to the MIDI input's name (empty for every input), and read \
`jstream.midi()` or listen for `midi` events: `{input, tempo, notes, controllers, bend, \
pressure, recent}`, where `tempo` is `null` or `{bpm, playing, clock, beat, at}`, `notes` \
and `controllers` are `[channel, key or controller, value]` with channels 1 to 16, and \
`recent` holds the last two seconds' note-ons as `[at, channel, key, velocity]`; times \
are seconds on `jstream.clock`; `tempo` is there only while `page_api_tempo` is on too. \
The engine also keeps `tempo.bpm`, `tempo.playing`, `tempo.beat` and `tempo.bar` as \
shared values, which `values.list` reads and a page reads only with `page_api_tempo`, \
never through `page_api_values`. Keep continuous motion \
subtle: an ambient sway or drift of a few px and a fraction of a degree reads as real, \
and more reads as unsteady; anything fast and thin (a streak, a line) must move less \
per frame than its own length or it flickers. \
A timed sequence (a build-up of reveals, a run of hits at set times, an intro then a \
loop) belongs in a timeline, not in a page: `timeline.set` stores in a scene a \
`timeline_id` (unique in the collection), a `duration_ms`, a `loop` (`once`, `loop`, \
or a `range` with `from_ms` and `to_ms` for an intro then a loop) and `cues` in time order, \
each `{at_ms, action}` running `scene.switch` (a keyframe scene to move to), \
`item.show`, `item.hide`, `item.toggle`, `item.trigger_motion`, `values.set`, \
`channel.set_value`, `channel.switch`, `channel.nudge`, `source.restart` (a page, video, timer or model animation from its start) or another timeline's `play`, `stop` \
or `seek`. `timeline.play` runs it on the engine's clock, exact to the frame, and a \
hotkey can bind it. A cue whose item is gone fails without stopping the timeline, so \
after a first play read `timeline.cue_fired` in `events` for errors. \
`source.seek` (a `source_id` and `at_ms`) plays a video on from that point; a hotkey \
can bind it, but a cue can't run it. \
A timeline with `lanes` is a sequence: it moves a few channels over time while the \
scene stays as it is (a keyframe repositions the whole scene instead). Each lane is \
`{target: {channel}, points: [{at_ms, value, curve}]}`, `value` 0 to 1 and `curve` \
`linear`, `ease_in`, `ease_out`, `ease_in_out` or `hold` (a switch). Leave out a point at 0 \
so the lane starts from the channel's value at the moment it plays and glides from there, \
with no jump: one point of 0 at 3000 ms is a lights-down that works from any level. To move \
a position, a camera or any setting, make a channel it follows (a `channel` modifier or a \
value binding) and give that channel a lane. A control moved meanwhile takes its channel \
over; the last sequence started wins a channel; at the end channels hold. A timeline's \
`starts` and `stops` play or stop it on a change: `{type: \"channel\", channel_id, edge: \
rises|falls|on|off, level?}`, `{type: \"scene\", scene_id, edge: shown|hidden}`, \
`{type: \"keyframe\", scene_id, keyframe_id?, edge: loads|leaves}` or `{type: \
\"timeline\", timeline_id, edge: starts|ends|loops}`, each with an optional `delay_ms` (up \
to 60000), as `timeline.play` takes one; `studio.get` lists what is `waiting`. A master \
power switch is a channel with a note or key input whose `rises` starts the power-up \
sequence and `falls` starts the power-down. \
Group the parts of one effect (its keyframe scenes, the hotkeys that switch to them, \
its timelines) under one label: `scene.set_meta` labels a keyframe scene, \
`hotkey.set_labels` a hotkey and a timeline's own `labels` the timeline, and \
`label.members` lists everything carrying the label in one call, so later you change \
them together, such as every keyframe's `scene.set_transitions` in one batch. \
Changing `html` \
reloads the page, which replays the entrance and blanks it for a moment, so put text \
that changes during a show in a `text` source over it. If creating the source fails \
because no browser is available on this system, build the graphic from the built-in \
kinds instead. \
Check your work: after each step take a `video.snapshot` and look at it critically \
(alignment, overlap, legibility, crowding, anything off the safe area) and fix what's \
wrong before reporting. When a scene is on program, build changes on another scene or \
on preview (`studio.set_preview`) and switch when they're right. \
Before switching to a scene that takes a moment to start (a 3D scene, a page, a media \
file), `scene.warm` it and wait until `studio.get`'s `warm` (or a \
`studio.warm_changed` event) shows it `ready`: the switch then starts nothing and \
waits for no shader. `scene.cool` lets it go if you change your mind. \
Rendering motion on a slow machine: when a scene can't be drawn in real time, render it \
frame by frame on the held clock. `clock.hold` stops the engine's time; then for each \
frame `clock.step` by the frame time (33 or 34 ms at 30 fps) and take a \
`video.snapshot`, firing your switches and edits at the frame they're due; then \
`clock.release`. Moves, motion, timelines and a sky's warp all play at the stepped time. \
No output can start while the clock is held, nor the clock be held while one runs.";
