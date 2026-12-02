<!-- @doc
id = "CRATE-jstream-render"
title = "jstream-render"
kind = "normative"
status = "active"
review_every = "90d"
-->

# jstream-render

The one-scene GPU compositor. It owns a wgpu device, or uses the platform's, and draws
a single canvas.

<a id="purpose"></a>
## Purpose
<!-- @section
covers = ["crates/jstream-render/src/**", "crates/jstream-render/Cargo.toml"]
depends_on = ["docs/ARCHITECTURE.md#crate-map/jstream-render", "docs/ARCHITECTURE.md#gpu-pipeline", "docs/adr/0004-wgpu-with-native-interop.md", "docs/adr/0022-item-transform-and-canvas.md", "docs/adr/0073-sources-drawn-at-their-shown-size.md", "docs/adr/0264-the-shared-3d-pass-is-multisampled.md", "docs/adr/0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md", "crates/jstream-platform/README.md#gpu-frames"]
-->

One scene, composited on the GPU with wgpu
([ADR-0004](../../docs/adr/0004-wgpu-with-native-interop.md)). This is the M1a
compositor in [ROADMAP › M1](../../ROADMAP.md#m1): a single canvas and a stack of
items, not the full mix graph. Layer 2, no `unsafe`
([ARCH › Crate map](../../docs/ARCHITECTURE.md#crate-map)).

**Why its own crate.** The crate map already places the device, the compositor and
snapshot readback here. `jstream-graph` is the same layer and stays free of GPU code,
so the two cannot depend on each other. `jstream-platform` holds the `unsafe` interop
and must not contain WGSL. `jstream-core` (layer 5) is what builds a render snapshot
and calls this crate.

**What one scene means.**

- A canvas size (`jstream-media`'s `FrameSize`: both dimensions non-zero) and a
  straight-alpha sRGB clear colour.
- Items in stacking order, bottom first, matching `Scene::items`.
- An item may carry a **camera** (`Item.camera`, a `SceneCamera`,
  [ADR-0094](../../docs/adr/0094-scene-cameras.md)): it then sits in its scene's 3D
  space by its geometry and is seen through that camera, always by the 3D path, its own
  `perspective_px` ignored. A legacy placement under a camera is drawn as before and
  sorts at the canvas centre's depth. Items sort together only within one
  `Item.depth_run` (`0` but for a stinger's items).
- A **3D model** ([ADR-0107](../../docs/adr/0107-3d-models.md)) is not an item of its
  own: `Compositor::upload_model` puts a `jstream-media` `Model` on the GPU once per
  version (or its `ModelUploader` does, on another thread,
  [ADR-0177](../../docs/adr/0177-models-upload-off-the-render-thread.md)), and `Compositor::draw_model` draws one placement of it (`ModelDraw`: the
  item's geometry, the scene's camera, the lighting, and for a scene-lit model the
  scene's lights, [ADR-0143](../../docs/adr/0143-scene-lights-and-depth-aware-scene-filters.md),
  and their shadow maps, ADR-0151, maybe another source's picture as its texture (or
  emissive or normal map, ADR-0309) and one it reflects, `LiveTexture` and `reflection`,
  ADR-0107 decision 5, and how this
  placement changes its materials, `ModelDraw::materials`)
  into a canvas-sized layer with its own depth test, blurred by its own depth when the
  camera has a depth of field ([ADR-0165](../../docs/adr/0165-depth-of-field-on-models.md)).
  The layer may have fewer pixels than the canvas it stands for, its extent
  ([ADR-0197](../../docs/adr/0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md)):
  the model is placed on the extent's canvas and the layer holds the same picture, less sharp.
  It is drawn multisampled, with the samples `Compositor::set_model_antialiasing` last
  set (1, none, until set; a count the device can't draw steps down to the most it can,
  `model/msaa.rs`), its colour resolved into the layer as the pass ends and a surface
  buffer drawn with it resolved to the nearest sample of each texel
  (`surface_resolve.wgsl`); a lit card's quad is drawn with one sample
  ([ADR-0242](../../docs/adr/0242-3d-models-are-drawn-multisampled.md)).
  The engine runs filters over that layer and places it with
  `Placement::Layer`, which draws it flat over the canvas and sorts it, in a 3D scene,
  at the model's centre, or over the part of the canvas the layer holds
  ([ADR-0251](../../docs/adr/0251-a-models-layer-holds-only-its-part-of-the-canvas.md)).
  When another model in the scene is drawn the same way, those models are not drawn into
  their layers: they share the scene's colour and depth
  ([ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md)).
  `Compositor::set_model_clip` cuts each shared pass after it to a box of its target
  (a scissor on each of its render passes, `a_clipped_shared_pass_draws_only_inside_its_clip`):
  the rest is cleared and drawn nothing, for a reader that looks at none of it, as a
  floor's mirror is drawn only over the floor
  ([ADR-0314](../../docs/adr/0314-a-floor-mirror-is-drawn-only-over-the-floor.md)).
  One that keeps
  the layer is tested when the scene composites it, as that record describes. The shared
  pass is drawn at the same samples: its steps draw into one multisampled colour and depth
  of the scene's size (`ModelRuntime::begin_shared_multi`, over a copy of
  what the target held, `msaa_seed.wgsl`, unless the pass draws its sky itself:
  `draw_shared_models_under_sky` clears the samples and draws the sky's layers after
  the opaque models' depth, a triangle at the far plane where no model covers a sample,
  `sky_fill.wgsl`, #1989; a temporal pass still composites its sky first),
  resolved once after the last step (when `draw_shared_models_with_cards` draws the
  scene's cards between the transparent steps, ADR-0303 decision 5, those steps come
  after the resolve, at one sample), the depth
  into the scene depth as the farthest of each texel's samples (`fs_scene` in
  `depth_resolve.wgsl`)
  ([ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md)). The engine
  asks it for a surface buffer only when it draws single-sampled
  (`Compositor::shared_pass_samples`); above that it draws the models' surfaces after
  it, single-sampled
  ([ADR-0286](../../docs/adr/0286-a-multisampled-scene-pass-leaves-its-surface-buffer-to-a-batch.md)).
  `Compositor::set_model_post_antialiasing` adds a post-process pass after either
  (`PostAntialiasing::Fxaa`, `model/fxaa.wgsl`, `model/smooth.rs`): the shared pass's
  colour resolves into a scratch target the pass reads back into the scene target before
  the cards, and a model's own layer is copied there and smoothed back before its
  filters; off by default, and off for a probe's faces
  ([ADR-0265](../../docs/adr/0265-post-process-anti-aliasing-of-3d-models.md)).
  `PostAntialiasing::Temporal { history }` instead draws a shared pass drawn over its
  target (`draw_shared_models_over`, with or without a surface buffer) with one sample,
  its clip transform moved by the frame's Halton (2, 3) offset, and its depth prepass
  writing each texel's screen motion into a motion buffer (`fs_velocity`, `Rg16Float`)
  from the model's clip transform now and on the frame before (kept by its place in the
  pass, the model and the target); then `model/taa.wgsl` blends the picture into the
  target's history (two pictures, read and written in turn, for 4 targets at most) along
  that motion, a neighbour's where the texel has none, clipped to the neighbourhood's
  colours. A texel that moved less than a pixel keeps at least 98% of its history and is
  clipped to its neighbourhood's whole range and a margin, and a history's first frames
  are their running mean, so a still scene settles rather than shimmering
  (`a_still_scene_under_the_temporal_pass_does_not_shimmer`). A texel of this frame or
  the history that isn't a finite number reads as nothing, so it can't turn its
  neighbourhood's clip, and from there the history, to NaN. A model not drawn on its target's pass
  before (new, or left out while off the target) keeps no history at its texels that
  frame (`a_model_back_on_its_target_starts_its_texels_again`). Each target counts its own passes, which pick its offset and say which pass
  is its frame before, so two 3D scenes in one frame each keep their motion
  (`temporal_motion_holds_with_two_targets_a_frame`). A model's own layer, a mirror and a
  probe's faces are not temporal; setting another pass keeps the histories, so a probe's
  capture doesn't start them again, and a target not drawn on the compositor tick before
  (`Compositor::end_tick`) starts its history and its models' motion again
  (`a_temporal_target_skipped_a_while_starts_again`)
  ([ADR-0284](../../docs/adr/0284-temporal-anti-aliasing-steadies-still-texels-and-multisamples-what-it-leaves.md)).
- A **sky backdrop** ([ADR-0167](../../docs/adr/0167-a-sky-backdrop-for-3d-scenes.md)):
  `Compositor::draw_sky(sky, target)` draws a scene's environment sky (`SkyDraw`: the
  `Environment`, the camera, the stars, the deep sky, the warp and travel, and an opacity) into a canvas-sized layer, every
  texel written by one triangle (`sky.wgsl`). A fully opaque sky may go in a **packed
  layer** (`Compositor::packed_layer`, `ResourceCache::layer_packed`): `Rg11b10Ufloat`,
  half a layer's memory and no alpha, where the device can draw one, else a plain layer;
  a sky under full opacity drawn into a packed layer is `RenderError::Invalid`
  ([ADR-0311](../../docs/adr/0311-3d-render-target-formats.md),
  `an_opaque_sky_draws_packed_as_it_does_plain`). A layer that still holds the sky asked for is
  left as it is: the compositor remembers, for the last 4 layers it drew a sky into, the
  shader's values, the layer's change count after the draw and the picture's, and draws only
  when one of them differs, so a camera that holds still pays for its sky once
  (`a_layer_that_holds_the_sky_is_not_drawn_again`). Each pixel looks along its ray from the
  camera (its axes, principal point and focal length, never its position) into the
  gradient or the panorama, oriented by the light's turn, tilt and roll: `Environment::sky_axes`
  takes the camera's axes back through that rotation on the CPU, so the shaders, and a
  scene-lit model's reads of the sky, need no turn of their own
  ([ADR-0182](../../docs/adr/0182-a-sky-follows-its-items-tilt-and-roll.md)). Over it go nebulae and a galaxy band
  (`DeepSky`: warped fractal value noise on the direction, baked once per seed into two
  cube maps of 1024² faces by `sky_deep.wgsl` and read along the direction,
  [ADR-0174](../../docs/adr/0174-a-sky-backdrops-nebulae-and-galaxy-band-are-baked-once-per-seed.md);
  a bake holds shapes only, four weights for the nebulae and one for the band, which the
  colours, amounts and intensity scale, so only another seed bakes again; a compact
  compositor's bake packs the nebulae into `Rg11b10Ufloat`, each colour's light and its
  heart, from which `sky.wgsl` makes the four weights, half the memory, where the device
  can draw into it, [ADR-0270](../../docs/adr/0270-frame-textures-are-held-compact.md),
  `golden_sky_a_packed_bake_draws_the_same_sky`) and stars hashed per cell of a
  grid about the direction of travel (`-z`): columns around it by the log-tan of half the
  angle from it, so cells are square and a star moving away from it at any angle moves at
  one speed. The seed also picks the nebulae's style (`Style`: size, cover, churn,
  wisps, dust, gathering) and tilts the band. At `warp` each star streaks behind it over
  up to 64 cells, the deep sky blurs over 5 reads of its bake and fades out, and the stars are
  aberrated (a shift in log-tan by the rapidity of `warp` × 0.9 of light's speed) and
  Doppler shifted (bluer and brighter ahead, redder and dimmer behind, leaning cool),
  over a blue background-radiation glow ahead (`radiation`). While the warp is
  `dropping` (0 to 1, easing out over the last 0.15 toward its setting, [ADR-0186](../../docs/adr/0186-the-sky-eases-out-of-warp-toward-rest.md)) the deep sky returns early, squeezed ahead, and zooms back out to its
  place; `travel`, which the engine accumulates at
  `SkyDraw::travel_rate`, is passed as whole cells and a fraction. A star is a Gaussian
  about 0.6 px wide. A pixel looks at the cells of its column and the columns either side
  from six star widths behind it to six ahead (at most two cells each way), so a star's
  glow isn't cut off at its cell's edges. A cell keeps its star while its share of the
  sky, which changes as the cells stream past, is above the star's dice roll, and the
  star fades in over the last 20% of that share (`star_weight`). So at a slow warp no
  star or streak pops in as the stars stream past
  (`golden_sky_a_slow_warp_fades_its_stars_in_and_out`). Up to `MAX_SKY_PICTURES` (4) `SkyPicture`s are drawn over all of
  it, bottom first, each read through the tangent plane at its centre (`pinned`, one
  texture binding each, 7 to 10), covering what is behind it and fading as the deep sky
  does at warp, times its own `opacity` ([ADR-0188](../../docs/adr/0188-a-backdrop-arrives-at-pictures-pinned-in-its-sky.md),
  [ADR-0198](../../docs/adr/0198-an-arrival-can-be-a-planet-with-its-sun.md),
  `golden_sky_a_pinned_picture_covers_the_sky_where_it_is`). The engine places the layer under the scene's items with no camera.
  Its two pipelines (the frame's and the bright stars' table's) are made on the first
  draw, and the bake's on the first sky with nebulae or a band, unless `warm_3d` made
  them first (`golden_sky_the_deep_sky_is_baked_once_per_seed`,
  `golden_sky_a_bakes_faces_meet_without_a_seam`,
  `golden_sky_bakes_are_kept_for_the_seeds_in_use`). A pixel looks for a star only
  within six star widths of where its column can hold one. Which cells of the bright
  layer hold a star depends on the column and row alone, so a sky with stars first
  writes that as a table (`fs_stars`, a pass of 281 by 64 `R32Uint` texels: a column
  across, 32 rows to a texel, a bit a row), and a pixel reads two or three texels and
  visits only the cells with a star, where a streak at warp would have it hash up to
  65 cells. The faint layer's streaks are at most 6 cells, and its chance varies with
  the band a pixel is in, so it still looks at each cell.
- A **ground** ([ADR-0308](../../docs/adr/0308-a-3d-scenes-environment-can-lay-a-ground.md)):
  `Compositor::draw_ground(ground, target)` draws a 3D scene's ground (`GroundDraw`: a
  `GroundSurface`, its height, pattern size, fade distance, tint and opacity, the time
  its water moves by, whether it hazes into a backdrop, and the scene's camera, lights,
  shadow maps and `Environment`, and the scene mirrored in its plane with how strongly it
  shows) into a canvas-sized layer, every texel written by one
  triangle (`ground.wgsl`). Each pixel's ray meets the plane `y = height_px`; where it
  doesn't, or the camera is below the plane, the texel is transparent. The surface is
  worked out from where on the plane the ray lands: value noise with its gradient, cells
  and lines, each octave faded to its average by the pixel's footprint, giving a colour,
  roughness, reflectance and a normal from the relief. It is shaded as `model.wgsl`
  shades a scene-lit surface (the lights packed by `SceneLighting`, the maps by
  `shadow_view`, the sky by `environment_values`). Where `GroundSurface::mirrors` (water,
  studio, grid), the scene's items mirrored in the plane cover the sky it reflects
  ([ADR-0312](../../docs/adr/0312-a-glossy-ground-mirrors-the-scene.md)): the
  mirrored picture is read at the pixel's mirror pixel (`2 cx - x`, as `floor_reflection`
  reads it), moved by the relief's tilt and spread over a five-tap disc by the roughness,
  both shrinking with distance (`golden_ground_mirrors_the_scene_on_glossy_surfaces`). It
  is then hazed toward the sky just above
  the horizon and faded out over the last part of the fade distance. As the sky's, a
  layer that still holds the ground asked for (the same values, shadow maps, sky picture
  and mirrored picture) is left as it is; only water's values move with the time
  (`golden_ground_a_still_ground_is_drawn_once`). `Compositor::draw_ground_depth(ground,
  target)` max-blends the same plane's `1 / w` into a depth layer wherever the ground is
  at least half opaque (after its fade and opacity), with a second pipeline of the same
  shader (`fs_depth`), so a scene's view depth holds the ground
  ([ADR-0313](../../docs/adr/0313-the-ground-is-in-the-view-depth.md)). Through a
  camera with depth of field, `draw_ground` draws the ground and its depth into the
  layers a focused model is drawn into first and blurs them into `target` with ADR-0165's
  passes (`focus_into`, shared with `draw_model`), so the far ground softens as a model
  does (`golden_ground_is_blurred_by_the_cameras_depth_of_field`); that redraws it each
  frame. The pipelines
  are made on the first draw. `ground_previews` (ignored) writes each surface to `target/ground-previews/`.
- A **reflection probe's capture**
  ([ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)
  decision 3): `Compositor::resample_probe(faces, target)` turns six square faces
  (`ProbeFace`: a layer and the right, down and forward axes of the 90° camera it was
  drawn through, in the scene's space) into one equirectangular panorama four faces wide
  and two high, every texel written by one triangle (`probe.wgsl`): each texel's
  direction, laid out as the model shader's `panorama` reads one (its centre along -z,
  up at its top), picks the face it is most ahead of and reads it there bilinear,
  clamped, keeping premultiplied linear light and its alpha, so where no face saw
  anything stays transparent. A face of another size, or a target that isn't four by
  two of them, is refused. The pipeline is made on the first resample.
- A **view depth** (ADR-0143 decision 4): `Compositor::render_view_depth(scene, target)`
  draws a scene's depth into a canvas-sized depth layer, red holding `1 / w` (`f / D`) of the
  nearest thing and 0 where nothing is. A **depth layer** (`Compositor::depth_layer`,
  `ResourceCache::depth_layer`) is a layer of one channel (`R16Float`, the half float a
  colour layer's red held, at a quarter of its memory): a view depth, a model's own depth
  and a shadow map are each one. Only `render_view_depth`, `draw_model_depth` and the depth
  `draw_model_and_depth` replaces draw into one, and they draw into nothing else: a depth draw given a colour layer, or any
  other draw given a depth layer, is `RenderError::Invalid`. It is read as any image
  (green and blue read 0 and alpha 1, which no reader uses). A depth layer whose content
  is known is emptied only there before the scene's cards are drawn, as a colour layer is
  (#1449), and afterwards its content is the cards' reach. It reuses the composite's prepared vertices and
  mips, drawing each visible card seen through a camera with `fs_depth`
  (`composite.wgsl`), which discards where the sampled alpha times opacity times the
  sharp edge coverage is under one half; the pipeline blends with `Max`, so the
  nearest card wins in any order and depth of field doesn't blur it. A
  `Placement::Layer` that carries its model's depth layer (`Item::depth`) writes that
  layer's `1 / w` where the model covers (`fs_copy_depth`, over the layer's own
  triangles and with `Max` too), so a model already drawn with its depth isn't drawn
  again; one without writes nothing, and so does one under half opacity (a model its
  group has faded), as a card that faded adds no depth. `draw_model_depth(draw, target)` adds a model's
  own per-fragment `1 / w` the same way (`model.wgsl`'s `fs_depth`: both faces, masked
  and blended materials under half alpha discarded), and nothing without a camera.
  `draw_model_blended_depth(draw, target)` adds only the model's blended primitives, for
  a fully drawn model of a shared pass: its opaque and masked primitives are in the scene
  depth that `blend_scene_depth` folds into the same target (ADR-0264 decision 5), and its
  blended fragments at half alpha or more are in the view depth as a private layer's are
  ([ADR-0279](../../docs/adr/0279-fog-sees-a-shared-models-blended-fragment-at-half-alpha.md)), less
  the back faces of one-sided surfaces, which that pass culls
  (`a_blended_depth_draw_leaves_out_the_opaque_primitives`).
  `draw_models_depth(models, target)` adds many models' depth at once, each a
  `ModelDepth` (its draw, whether only its blended primitives are drawn, and its
  `DepthAlpha`: which see-through fragments it keeps), in one
  render pass of one submit, each with its own slot of the frame uniform, so a view depth
  or a shadow map of many models is one submit, not one a model (#1983); more models
  than the frame uniform's slots take a pass and a submit a slotful. The draws in that
  pass (and `draw_model_depth`'s, which is it with one model) test a 16-bit depth buffer
  of their own, kept per size like the layers' depth, so a fragment behind one already
  drawn is rejected before it blends; the `Max` blend still decides what is written, so a
  tie the buffer can't tell apart is resolved as before, and the result is the same as
  one model at a time (`many_models_depth_draws_in_one_submit_as_one_at_a_time`). An
  opaque material's `fs_depth` samples no texture, as its alpha is 1 whatever it holds.
  `DepthAlpha::Half` keeps a blended fragment at half alpha or more, as a view depth does.
  A `DepthAlpha::Hashed` model is drawn into a light's shadow map: a fragment is kept where
  its alpha (a blended material's, else 1) times its item's opacity, held to 1, is above
  the map texel's interleaved gradient noise, so the map's filtered lookup shades about
  that fraction of a receiver: a faint window casts a light shadow and a faded model part
  of its own ([ADR-0303](../../docs/adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md)
  decision 4, [ADR-0315](../../docs/adr/0315-a-faded-model-casts-part-of-a-shadow-and-faint-glass-is-mirrored.md) decision 1,
  `a_shadow_map_keeps_a_faint_caster_in_part`, `a_shadow_map_keeps_a_faded_caster_in_part`).
  `DepthAlpha::Seen`, a floor mirror's view depth, keeps every fragment of at least 1/255
  alpha, so the floor filter finds a depth under faint glass ([ADR-0315](../../docs/adr/0315-a-faded-model-casts-part-of-a-shadow-and-faint-glass-is-mirrored.md) decision 2,
  `a_mirror_depth_keeps_faint_glass`).
  `draw_model_and_depth(draw, target, surface, depth)` draws the model's layer and
  replaces `depth` with the same view depth without drawing the model again
  (`model/depth_resolve.rs`): the layer's pass keeps the depth it tested, whose clip
  depth with a camera is `NEAR_W / w`, and a full-screen pass in the same encoder writes
  it over `NEAR_W` (multisampled, the mean of the samples the model covers, its centre's
  depth on a plane as the shading sees it, and none where it covers under three quarters
  of them, so its soft edge doesn't hide what is behind), then only the blended
  primitives are drawn with `fs_depth` over it, since the layer's pass writes no depth for
  them. A back face of a one-sided surface, which the layer doesn't show, holds no depth
  there (`a_view_depth_read_from_the_layer_is_the_one_drawn_again`). A
  scene with no camera leaves the target all 0. Depth-aware filters read it
  (**Filters › Depth-aware kinds**).
  `draw_model_and_depth_behind(draw, target, (surface, depth), nearer)` does the same
  behind `nearer`, the other models of its 3D scene: their opaque and masked view depth,
  drawn at the layer's size and part of the canvas, seeds the layer's depth, so the layer
  and its view depth hold only what is in front of them
  ([ADR-0291](../../docs/adr/0291-a-models-own-layer-is-drawn-behind-the-other-models.md),
  *Design*).
- Each item places one image with one of
  [ADR-0022](../../docs/adr/0022-item-transform-and-canvas.md)'s two placement forms:
  - a **geometry** (decisions 2 and 3): a box on the canvas. The image is cropped in
    source pixels, fitted into the box by its fit mode (`stretch`, `fit` or `fill`,
    which is clipped to the box), mirrored inside the box by `flip_h` and `flip_v`, and
    rotated clockwise about the box's centre;
  - a **legacy 0.3 placement** (decision 5): crop in source pixels, then scale the
    remaining rectangle by `scale` relative to the source's current size, put its
    top-left at `position` in canvas pixels, and rotate clockwise about that corner.
  - or a **layer** (`Placement::Layer`, ADR-0107): an image already in the canvas's own
    pixels, such as a model's, drawn flat at its size from the canvas's top-left whatever
    the camera, sorting as an item with its geometry would. Crop is ignored. A layer that
    holds only a part of its canvas (`Image::window`, a `Window`) is drawn over that part
    ([ADR-0251](../../docs/adr/0251-a-models-layer-holds-only-its-part-of-the-canvas.md)).

  Both depend on the image's size, which is runtime state, so the compositor evaluates
  the placement on every `render`. That size is the image's **extent**
  (`Image::extent`): its pixel size, unless the caller set another with
  `Image::set_extent` or `ResourceCache::set_extent`, for an image drawn with more
  pixels than the size it stands for, such as a text source drawn sharp for an
  enlarged item
  ([ADR-0073](../../docs/adr/0073-sources-drawn-at-their-shown-size.md)). Crops, a
  legacy scale and a fit mode's aspect ratio all count in the extent, and the texture
  is sampled across it.
- `visible == false`, a crop that leaves no pixels, a scale of zero, a box with neutral
  3D so large its content overflows `f32`, or a legacy scale so large that its size or
  a corner overflows `f32` draws nothing.
- Opacity is a straight-alpha multiplier in `[0, 1]`, default 1, and above 1, up to
  `MAX_OPACITY` (4), a gain on the item's light: the shader multiplies its premultiplied
  colour by the opacity and its alpha by at most 1 (#1101). `jstream-core` passes
  an item's stored opacity, or during a transition its track's sampled one
  ([ARCH › Data model](../../docs/ARCHITECTURE.md#data-model)).
- `Item.blend` is its `BlendMode` (re-exported), drawn per
  [ADR-0082](../../docs/adr/0082-blend-modes-drawn.md) (`blend.rs`): `normal`,
  `additive`, `screen` and `multiply` (two draws) with fixed-function blend states;
  `darken`, `lighten`, `overlay`, `difference` and `exclusion` by reading a backdrop, a
  copy of the target's texels under the item. A layer blends with its own texels only.
- `Compositor::set_blending` picks the space every mode mixes in
  ([ADR-0126](../../docs/adr/0126-one-set-of-blend-modes-and-a-blending-space.md)). In
  `linear`, a new compositor's, the target holds premultiplied linear light, and
  overlay, difference and exclusion mix sRGB-encoded values. In `srgb` the target holds
  premultiplied sRGB-encoded colour while the items draw: each item encodes its colour
  (the shader's `ENCODED` override), the same blend states then give a browser's
  composite, and the backdrop modes mix the encoded values as they are. One decode pass
  after the last item of a layer (`resolve.wgsl`'s `fs_decode`, from a backdrop copy of
  the target, or over a transparent background of the box the items reached alone) leaves
  premultiplied linear light, so a layer is linear either way; a frame's own target is
  decoded by its resolve instead.
- Nested scenes are not walked here. The caller composites the inner scene into a
  layer, an `Image` on this compositor, and places that image in the outer scene:
  `render_image` makes a new layer, and `render_into` redraws one the caller keeps
  (from `layer`). The depth bound and cycle handling are the caller's
  ([jstream-core › Snapshots](../jstream-core/README.md#design)).
- `ResourceCache` keeps what a caller draws every frame (uploads, imports of GPU
  frames, layers and depth layers), keyed by the caller's IDs, so a frame that shows what the last
  one showed allocates no texture. `upload_drawn`, on a cache that
  `draw_uploads_small` allows it, holds an upload only items draw at the size they draw
  it, not its frame's (#1139), and `upload_frame_drawn` does the same for a CPU video
  frame (a capture's). `layer_drawn` holds a layer for a picture only items place (a
  nested 2D scene) at the size they draw it, placed at the picture's size
  ([ADR-0249](../../docs/adr/0249-a-nested-scene-is-drawn-at-the-size-it-is-shown.md)),
  and `share` puts one key's image under another, placed at another extent, for a
  nested scene that only shows that picture. An import keeps its frame's `FrameSync` hold only
  for the frame that draws it, so the platform can reuse the texture afterwards. An image no frame references is freed only after the GPU has finished the
  last frame that used it, and the cache hands it back as `Reclaimed` so the caller
  picks the thread that drops it
  ([ARCH › Threads](../../docs/ARCHITECTURE.md#threading)). `bytes` says about how much GPU memory its
  textures take, live and retired, for the GPU memory log.

- **Transitions** (`transition.rs`, [ADR-0029](../../docs/adr/0029-transitions.md)):
  a `Track` is one item's part in a transition: a `Pair` that interpolates between two
  `Endpoint`s (a geometry, a crop and an opacity), an `Appear` or a `Disappear` with
  its effect (`Fade`, `Scale` to 65 %, `Slide` to the nearest canvas edge, or `None`),
  each with its `Timing` (delay, duration and easing), or a `Through` (a stinger's
  overlay item) that samples as its `Appear` half until its `leave` timing starts and as
  its `Disappear` half from then on; `None` waits for the delay,
  then shows or hides the item at once. `Track::sample` gives the
  endpoint at a time since the start, or nothing once the item is invisible; it is a
  pure function, so the render thread and the control thread that retargets a running
  transition get the same answer. Angles take the shortest way round: one that changes
  alone on its own angle, and more than one as one rotation along the shortest arc
  between the two orientations (`turn.rs`, unit quaternions in ADR-0022's order, turned
  back into the angle triple nearest the per-axis path, and a billboard, which draws only
  its rotation, keeping the per-axis way;
  [ADR-0166](../../docs/adr/0166-moves-curve-through-keyframes-turn-as-one-and-may-orbit.md)
  decision 1). A pair with stops on the way (`Stops`, a shared list of at most
  `MAX_VIA` endpoints, ADR-0166 decision 2) follows one curve through all of them
  instead: `catmull`, the uniform Catmull-Rom curve in its pyramidal form, for every
  number, and the same with slerps for the orientation (`turn::path_angles`), each stop
  at an equal share of the eased progress and the ends taking the one-sided tangent, so
  no stop gives the straight Move. `move_camera` moves a scene camera the same way
  through a path's cameras (`Via`, inline so the caller's camera list stays `Copy`), and
  with `orbit` turns its direction from the target along the sphere
  (`turn::slerp_direction`) while its distance follows its own curve. Discrete fields
  (fit mode, the flips, a perspective present at one end) switch halfway, and after easing the
  opacity is clamped to `[0, 1]`, the crop to the source, the size to `≥ 0` and the
  perspective to `≥ 1`. Pairing items and drawing the sampled endpoints are
  `jstream-core`'s. A paired item's effects may differ only in their settings
  ([ADR-0127](../../docs/adr/0127-moves-interpolate-effect-settings.md)):
  `settings_blend` says whether two settings maps can blend (no reference or `null`
  differs), and `blend_settings` gives them `k` of the way, numbers and colours
  linearly (rounded for the kind's `int` parameters, which the caller names), every other differing value switching at one half, `k` clamped to `[0, 1]`.

**Where it sits on the existing APIs.**

- It does **not** open the media adapter. When platform interop works, the engine
  constructs the compositor on `GpuContext`'s device, queue and adapter
  ([jstream-platform › GPU frames](../jstream-platform/README.md#gpu-frames)), so
  capture, composite and encode share one device. The engine opens that context once
  and builds every compositor it needs on it (`Compositor::on_context`: the program
  stage's, the preview's, the snapshot thread's), and they share one device-loss watch
  (`GpuContext::watch`), so each sees the loss whichever was opened last;
  `context_lost` asks the same watch without a compositor. They share the render
  pipelines made on the device too (`pipelines.rs`, kept in the context beside the
  watch): making a pipeline compiles its shaders for the backend, for seconds in all on
  Direct3D 12 for a 3D scene, so a compositor asks first for one made already and
  compiles only what no compositor on the device has. A pipeline is found by everything
  it was made from: its descriptor's fields, its shader's source, and what its caller
  says its bind group layouts are (each compositor makes its own layouts, and wgpu
  treats two with the same entries as one). One that another thread is making is waited
  for, not made twice. So an output's second start compiles nothing, a scene the
  preview or a snapshot drew is compiled for the program stage, and a caller may
  compile ahead of time on a thread of its own: by drawing what will be drawn on any
  compositor of the context, and with `Compositor::warm_3d` for what a 3D scene alone
  draws with (the sky's two pipelines, its bake's, the scene passes' depth pipelines and
  a model layer's at the samples `set_model_antialiasing` set and at one, for every
  `Cull`, side by side on a thread each, otherwise made at the first draw that needs
  them, and the panorama blur's and probe resampling's;
  `warming_3d_makes_the_model_layers_pipelines_at_its_samples`,
  `warming_3d_makes_the_mirrored_and_double_sided_pipelines`,
  `warming_3d_makes_the_probe_and_blur_pipelines_for_the_device`). This covers the blend, depth,
  model, sky, sky bake, panorama blur, probe resampling and filter pipelines; the mip,
  resolve, wipe, NV12 and ingest ones are still each compositor's own, all made with it. At most 1024 are kept, the oldest let go first (a pack's shader
  edited over and over keeps only the versions a compositor still holds, 4 a filter). `Compositor::pipelines_made` counts the
  ones made on the device, so a draw that leaves it as it was waited for no compile, and
  `pipeline_waits_on_this_thread` (a `PipelineWaits`) what the calling thread spent on
  pipelines none had ready: how many it made, how many it waited for while another
  thread made them, and the time both took (`the_thread_counts_what_it_made_and_waited_for`).
  A drawer reads it after each frame to log the frames that stalled on a compile.
  `Compositor::open` is the other
  path: no interop (the fakes, CI, a headless machine). It opens a device itself,
  a hardware adapter first by default (`OpenOptions::hardware`), with the software
  adapter as the fallback, so ARCH principle 7's "runs with a software adapter" still
  holds on a machine with no GPU. `OpenOptions::headless` asks for software first.
  On Linux that software adapter is Mesa's lavapipe Vulkan driver: without it there is
  no adapter at all, and `RenderError::NoAdapter` ends with `NO_ADAPTER_HINT`, which
  names the package to install. `adapter_available` checks for any adapter without
  opening a device, for a host's startup warning (#1073).
- A source image is either straight-alpha sRGB RGBA8 bytes or a CPU video frame
  (RGBA8, BGRA8 or NV12, read as opaque) the compositor uploads, or a `GpuFrame` /
  `wgpu::Texture` already on this device. An upload is premultiplied in linear light on
  the GPU and stored as `Rgba16Float`, or as `Rgba8UnormSrgb` (the same light encoded as
  sRGB) once `set_compact_textures` is on, so filtering cannot darken transparent
  edges ([Passes](#design)). An imported texture (`import`) must be `Rgba8UnormSrgb` or
  `Bgra8UnormSrgb`, so the sampler decodes it to linear, and is read as straight
  alpha: exact for an opaque capture, a fringe at partly transparent edges. A browser
  page's texture holds sRGB code values already multiplied by alpha (CEF's layout), so
  `import_premultiplied` takes `Rgba8Unorm` or `Bgra8Unorm` and reads it that way, with
  no fringe. `import_opaque` takes what `import` takes and reads every texel's alpha as
  1: for a captured frame, whose alpha means nothing, as the CPU capture path treats it
  (#451). A compositor opened `on_context` reports that context's `ContextKey`
  (`Compositor::context`), so a caller can tell a texture from that context from one
  it can't sample. A
  `GpuFrame` keeps its `FrameSync`; `render` calls `stage` once per distinct hold
  before the submit that samples it, holding the context's `SubmitLock` from the stage
  through that submit, and ends that submit by moving each staged texture to
  `PRESENT`, as `stage` requires. Staging stays the safe method on
  `jstream-platform`. This crate never calls wgpu-hal.
- An `Image` draws only in the `Compositor` that made it. It carries that
  compositor's identity, and `render` refuses an item whose image came from another
  one with `RenderError::Invalid` before any GPU work, instead of reaching wgpu's panic
  on a foreign bind group.
- The public scene types are `Placement` and `Crop`. `Placement::Geometry` holds the
  protocol's own `ItemGeometry`, and `Placement::Legacy` a `LegacyTransform` with the
  same fields as the protocol's `ItemTransform` (top-left `position`, `scale`,
  clockwise `rotation_deg`); `Crop` has the protocol's insets in source pixels. So the
  engine's mapping is field by field, and `place` evaluates both with the protocol's
  shared functions ([Placement math](#design)). A geometry with non-neutral 3D draws
  [ADR-0050](../../docs/adr/0050-3d-transforms-rendering.md)'s drawn polygon,
  perspective-correct, with antialiased edges, and sampled from a mip chain of its
  cropped source with 16× anisotropic filtering. The engine accepts any 3D it can draw
  from protocol 0.34.
- Readback is an owned tightly packed RGBA8 buffer, straight alpha, sRGB transfer,
  BT.709 primaries. `jstream-core` encodes it as the `video.snapshot` PNG. It
  is not the encoder's NV12 texture.
- `Nv12Converter` turns that sRGB output into NV12 for the encoders
  ([ARCH › GPU pipeline](../../docs/ARCHITECTURE.md#gpu-pipeline) step 4). The target
  is the plane views of a native `NV12` texture (`Nv12Target::nv12_texture`), two
  plane textures the platform made over one surface (`Nv12Target::plane_textures`, an
  `R8Unorm` Y and a half-size `Rg8Unorm` CbCr, where wgpu has no NV12 format, as on
  Metal), or `Nv12Planes`, an `R8Unorm` Y texture and an `Rg8Unorm` CbCr texture at
  half size, which every adapter can render to and which `Nv12Planes::read` copies back
  as packed NV12 for the CPU fallback. `Nv12Target::gpu_frame` picks the first or the
  second for the platform's `encode_target`, by whether the `GpuFrame` is two-plane. The colour is
  `jstream-media`'s `ColorInfo`: BT.709 only, limited range (the default) or full.
  `Nv12Converter::submit` runs a pass into a platform `GpuFrame` in a submit of its
  own on a compositor's queue, which is how `jstream-core`'s render thread feeds an
  encoder that takes GPU frames.
- `Downscaler` scales a frame the compositor drew down to a smaller size on the GPU
  (`downscale.rs`), so a consumer that wants a smaller picture of what was already drawn
  (a preview stream of the program) gets it without a second composite. One fullscreen
  pass writes each target texel as the exact box average of the source texels it
  covers, each weighted by how much of it is covered, read with `textureLoad` (which the
  sRGB view decodes to linear) and averaged premultiplied, then written back as straight
  alpha. A target (`Downscaler::target`, a `Downscaled`) is the output's format and
  usages, `Rgba8UnormSrgb` with `RENDER_ATTACHMENT | COPY_SRC | TEXTURE_BINDING`, so a
  readback ring or `Nv12Converter` reads the returned `Output` as it would the
  compositor's. `Downscaler::submit` runs the pass in a submit of its own; the caller
  submits it before anything draws into the source again, since the compositor reuses
  its output texture for its next frame of that size
  (`a_scaled_texel_averages_what_it_covers`).
- **A lost device** (a driver reset after a hang, Windows' TDR, a removed GPU; #349).
  Every compositor sets wgpu's device-lost callback and uncaptured-error handler on its
  device, its own or the context's (wgpu keeps one of each per device, and the program
  stage opens one compositor on the context). `Compositor::lost` says why the device is
  gone, polling it once because wgpu reports the loss on a poll. Nothing on a lost
  device comes back: the caller opens a new compositor
  ([jstream-core › Design](../jstream-core/README.md#design) does). wgpu's default
  handler panics on every uncaptured error, and a lost device's invalid resources raise
  them on each later call, sometimes before wgpu reports the loss. So the handler keeps
  the first error instead (`Compositor::take_error`, logged as
  `uncaptured wgpu error` before a loss), and `render` fails with
  `RenderError::Uncaptured` when one is pending, before any readback.
  The next poll of a lost device, on any thread, frees every buffer made on it, mapped
  ones too, so a read of a mapped buffer (a ring's copier, a snapshot on the shared
  context) holds a per-device lock and reads nothing once the device is lost, and
  recording the loss waits for the reads under way (#1454). A driver's loss still leaves
  a gap: wgpu marks the device invalid and only then calls the device-lost callback,
  which records it, so while a copy under way finishes a poll on another thread (the
  preview's or the snapshot thread's compositor on the shared context) can free the
  buffer under it. Closing it would mean serialising every poll against the reads, or
  the copier holding wgpu's own lock through `unsafe`; neither is done (#1457). A
  deliberate loss goes through `Compositor::destroy_device`, which records it and then
  destroys the device, so it has no gap, never `wgpu::Device::destroy` alone, whose
  callback comes only after the buffers are freed (a test of the callback itself is the
  one exception). A copy the loss caught leaves its buffer mapped: unmapping a lost
  device's buffer only raises another error.
  `Nv12Converter::bind` returns `RenderError::Uncaptured` too when its parameter
  buffer can't be mapped, as on a lost device, where wgpu's `create_buffer_init`
  would panic. `render` empties
  the slot, so an error that recurs every frame is logged once per frame until the caller
  gives up. The handler is per device, so on the shared context an error that a
  browser or capture thread raised is taken by whichever compositor's `render` comes
  next and counts against its frames. A compositor that shares the context with one
  rendering on another thread can keep its own errors instead
  (`Compositor::keeping_own_errors`, #1268; the preview's and the snapshot thread's do):
  each of its calls pushes wgpu's error scopes (validation, internal, out of memory) on
  the calling thread and returns what they caught as `RenderError::Uncaptured`, and its
  `render` no longer takes the shared slot. wgpu's scopes are per thread, so another
  thread's errors still reach the slot, for the program stage's next `render`, and
  neither compositor's errors fail the other's frames.

**Not in this cut.** The render thread and its snapshots are `jstream-core`'s
(`runtime/`), not this crate's, and so is the choice of encode target each tick. Also
not here: P010 conversion, BT.601 and BT.2020 matrices, encode-target allocation,
loading WGSL effect packs and shader-source programs (`jstream-effects`; this crate
only draws them), the video
filter chain runtime (`jstream-core`'s; the built-in filters' passes are here, see
[Filters](#filters)) and the master chain. The GPU pipeline's encode
steps stay in
[ARCH › GPU pipeline](../../docs/ARCHITECTURE.md#gpu-pipeline).

<a id="design"></a>
## Design
<!-- @section
covers = ["crates/jstream-render/src/**"]
depends_on = ["docs/RULES.md#R-RT-002", "docs/adr/0004-wgpu-with-native-interop.md", "docs/adr/0264-the-shared-3d-pass-is-multisampled.md"]
-->

`render` does not wait on the control plane and does no file or network I/O
([R-RT-002](../../docs/RULES.md#R-RT-002)). This crate has no render thread: calling
`render` is the caller's tick, on `jstream-core`'s render thread. The one thread it
starts is a `Copier`'s `jstream-readback`, which only copies mapped readback buffers out
for the rings the caller makes with it (**Readback**). `ResourceCache`
returns what it frees as `Reclaimed`, so that thread can hand it to a collector
([R-RT-003](../../docs/RULES.md#R-RT-003)). The images this crate drops itself are a
multi-pass filter's scratch layers that a call replaces at a new size or no longer asks
for, a video delay's held frames when its delay goes to 0, its input size changes or
its memory cap shrinks, and a shader-source program's feedback layers when its size
changes (**Filters**; a restart on a show clears them and keeps them), so only when a
filter's size or settings change; the
same goes for a filter draw's two small uniform buffers, which hold no texture. GPU
calls may allocate inside the driver; this crate does not allocate per item on the
steady path.

### Passes

Working space is linear light in an `Rgba16Float` colour target, as ARCH's data model
requires. The output the caller can sample or read back is `Rgba8UnormSrgb`.

1. **Upload** (when the image or its version is new: once, for a still, and once per
   new frame for a changing source such as a CPU capture or a media file). The bytes
   are converted on the GPU ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md)
   §2, `ingest.rs`): the uploading thread copies them as they are, behind a 16-word
   header, into a storage buffer the compositor keeps (it only grows) and records one
   compute dispatch in a submit of its own, under the `SubmitLock`; it does no per-pixel
   work. The shader writes premultiplied linear `Rgba16Float` into the image's texture
   (`TEXTURE_BINDING | STORAGE_BINDING | COPY_SRC`). Tightly packed straight RGBA8 sRGB
   (`upload_rgba8`, `rewrite_rgba8`) has each RGB byte decoded with the sRGB transfer and
   multiplied by alpha; a CPU video frame (`upload_frame`, `rewrite_frame`: packed RGBA8
   or BGRA8, or NV12 with its matrix and range, rows of any stride) is read as opaque, NV12
   in the 16.16 fixed point `jstream-core`'s capture path used. The sRGB decode and the
   alpha come from tables built on the CPU with the same functions as before, so only the
   rounding to binary16 is the GPU's: a texel is within one half step of the CPU
   conversion it replaced, which tests check for every channel byte at every alpha and
   for NV12 in each matrix and range. The pipeline is built on the first upload. The
   bind group (texture + linear sampler) and the conversion's own bind group are created
   once and stored on `Image`.

   A **compact upload** ([ADR-0270](../../docs/adr/0270-frame-textures-are-held-compact.md),
   made while `Compositor::set_compact_textures` is on) is `Rgba8UnormSrgb`
   (`TEXTURE_BINDING | RENDER_ATTACHMENT | COPY_SRC`): the same conversion runs as a
   fragment shader over one triangle (`ingest.wgsl`'s `fs_compact`), and the target
   encodes each texel as sRGB, since an sRGB format can't be a storage texture. The
   sampler decodes it before it filters, so every pass reads the light it read before,
   in half the memory. A texel at alpha 255 holds the byte it was given, and every other
   one is within a code value of the CPU's encode of its light, which a test checks for
   every channel byte at every alpha. The image keeps its view to draw into (`Written`)
   for a rewrite. `ResourceCache` uploads an image again, rather than rewriting it, once
   it is held the other way from what the compositor makes now
   (`Compositor::holds_upload_now`).

   An upload's texture can also be **smaller than its frame** (`upload_rgba8_into`, for
   `ResourceCache::upload_drawn`, and `upload_frame_into`, for
   `ResourceCache::upload_frame_drawn`, #1139): the dispatch then covers the smaller texture,
   and each texel is the mean of the frame's texels under it (integer bounds, at least
   one each way), averaged in premultiplied linear light, as a box filter draws them. A
   rewrite of such an upload converts the frame into the same smaller texture.
   `Image::full` keeps the frame's size, and the image is placed at it (its extent), so
   only how many texels it holds changes.

   **Why premultiply first.** The linear filter averages neighbouring texels. Averaging
   straight alpha mixes a transparent texel's RGB into its opaque neighbour, so a
   scaled, rotated or off-pixel edge darkens: half-way between opaque red and
   transparent black resolves to red about 188 at alpha 128 instead of 255. Premultiplied
   texels average correctly. `Rgba16Float` keeps the linear, premultiplied values
   without the banding 8 bits of linear light would give in the darks; it costs 8 bytes
   per texel instead of 4, and the conversion is one GPU dispatch at upload time only.
   A compact upload's 8 bits hold sRGB, not linear light, so its darks keep the steps the
   picture's own bytes had.

   **Imported textures** (`import`, `import_frame`, `import_premultiplied`,
   `import_opaque`) are not
   converted: a capture changes every frame while its `Image` lives, so a conversion
   would be a per-frame pass. A straight import is sampled as straight alpha and
   premultiplied after the filter. For an opaque texture, such as a captured frame,
   that is exact and costs nothing extra; a partly transparent one fringes at its
   edges. A premultiplied import (a browser page) is sampled raw, with no sRGB decode,
   so the filter averages premultiplied code values and transparent edges stay clean;
   the shader then divides by alpha, decodes sRGB and multiplies by alpha again.
   Averaging code values rather than linear light differs from an upload only where
   the filter mixes texels of different colour. An opaque import (a capture) is decoded
   by the sampler and its alpha replaced by 1, in the composite shader and in a
   filter's input alike.
2. **Mips** (ADR-0050 decision 5). Before the composite pass, each source a visible 3D
   item, or a visible 2D item drawn small, draws gets its mip chain rebuilt if its image
   changed: an `Rgba16Float` texture (`MipFormat::Full`), or with
   `set_compact_textures` on an `Rgba8UnormSrgb` one (`MipFormat::Compact`, ADR-0270),
   with every level down to 1×1, premultiplied linear. A compact chain is written by
   the same passes and decoded as each level reads the one above; it holds light past 1
   as 1, so a reflected panorama's chain is always full. An image's chains are told
   apart by their format as well as their region and skip. A level below the first
   reads the one above through a group with its texture alone, no sampler. A chain is of the item's crop,
   not the whole source: level 0 holds the cropped texels (a `Region`, the
   crop's whole texels carried as integers from the item's crop, never recovered from
   its texture coordinates, in the pass's uniform with the level's size), converting
   each import texel as the composite shader would before it is averaged. So no coarser level averages a texel past the crop into
   the item, and clamping to the chain's edge keeps the anisotropic footprint inside the
   crop too (#641). The crop counts in the image's extent, so for an image drawn with
   more pixels than its extent (ADR-0073) it is scaled to texels and widened outwards to
   whole ones (`Region::in_texels`). The item's UVs and UV bounds are mapped into the
   chain's. An image
   keeps a chain per crop it is drawn with, the four most recently used. Each further
   level is one pass over the level above. Every pass, level 0's too, writes each texel
   as the exact box average of the input texels it covers, read with `textureLoad` and
   weighted by how much of each is covered (`mip.wgsl`): one texel when level 0 is at
   the region's size, 2×2 between even levels, and up to 3 per axis where a level's
   size is odd (1080 → 540 → 270 → 135 → 67). One linear tap at the texel centre only
   half covered the edge texels of such a level, so a 1080² source drawn at 1 / 20
   measured a mean error of 17 against 2.7 for a 512² one; it is now 2.7 too. Each `Image` counts its changes (its clones share
   the count and the chains, as they share the texture), and a chain is
   rebuilt when the count moved since its last build: `rewrite_rgba8` marks an upload,
   `render_into` the layer it drew into, a filter every layer it drew into (its output,
   which is one layer for as long as its chain lives, included, so a filter's new
   settings over an unchanged input reach a 3D card), and
   `ResourceCache::import` an import it hands
   a new frame (one whose hold or info, its presentation time included, differs from
   the last one's, since a platform may reuse a hold for every frame it writes into a
   texture), not the same frame shown again. `Image::mark_changed` marks an import the
   caller keeps outside the cache, whose texture the platform rewrites. `Image::seen`
   gives a caller that count with which image it is (`Seen`); `Image::outline` the same
   without the count for an opaque image (`Outline`, `Image::is_opaque`: an
   `import_opaque` import, or an upload last written from a CPU video frame), whose
   coverage a new frame can't change; and `GpuModel::seen` which
   upload a model is (`SeenModel`), neither keeping it alive, to tell later whether what
   it drew from has changed (the engine keeps its shadow maps by them). So a source
   drawn in 3D by several items or calls (two mixes, a nested scene) is rebuilt once per
   change, and not at all while it is unchanged. A 3D item samples its chain, which is
   always premultiplied linear (mode 0), with trilinear filtering and `anisotropy_clamp`
   16; wgpu clamps that to 1 on an adapter without anisotropic filtering. A 2D item
   samples one the same way when a canvas pixel spans more than `MINIFIED`, 1.15,
   texels along either axis of its quad (`Shape::minification`, counted in the image's
   texels, so a density counts), which one bilinear tap would skip texels at (#1217).
   When it spans `2^k` or more along both axes the sampler never reads the levels finer
   than `k`, so that item's chain starts `k` levels down (`Mips::skip`, at most
   `MAX_SKIP`, 3): level 0 is the region at `1 / 2^k` of its size, each of its texels
   the box average of about `2^k` source texels per axis (a few more where the region's
   size isn't a multiple of `2^k`), and the chain holds `1 / 4^k` of the
   texels. A 1080p camera drawn at an eighth of its size keeps a 240×135 chain. An image keeps that chain apart from a full one of the same crop. A
   source drawn only at about its size or larger, and never in 3D, gets no chain.
3. **Composite.** One render pass clears the FP16 target to the background converted
   to premultiplied linear (sRGB transfer on RGB, alpha unchanged, then RGB multiplied
   by alpha). A layer drawn again over a transparent background whose content is known
   is loaded instead, and made transparent over that content alone (`Wipe`, #1449):
   a clear writes every texel, which on a software renderer costs about 2 ms a 1080p
   layer. Each visible item is a convex polygon drawn as a triangle fan: a 2D item
   is its quad (two triangles), a 3D item three to five vertices (up to three
   triangles). The vertex buffer holds clip-space positions, UVs, opacity, the image's
   alpha mode, ADR-0050's `w`, the item's five edge lines and its UV bounds (26
   `f32`s, 104 bytes).
   The vertex shader writes `(pos · w, 0, w)`, so the GPU interpolates UVs
   perspective-correctly; a 2D item has `w = 1`, the plain affine path. The fragment
   shader clamps its UV to the item's bounds (a 3D item's content before the one-pixel
   push, so a fringe pixel never samples past the crop or what `fill` clips; a 2D item's
   bounds never clamp) and samples at the clamped UV (a 3D item from its
   source's mip chain, step 2); for a straight import it multiplies RGB by the sampled
   alpha, for a premultiplied import it divides RGB by alpha (zero where alpha is
   0), decodes sRGB and multiplies by alpha, and for an opaque import (a capture) it
   reads alpha as 1; then it multiplies all four channels by
   opacity and by its edge coverage, `clamp(d + 0.5, 0, 1)` for the distance `d` in
   pixels to the nearest edge line (ADR-0050 decision 6), and outputs premultiplied
   linear. A 2D item's edge lines are never crossed, so its coverage is 1 and its edges
   are drawn as before. The pipeline is the item's blend mode's: `One, OneMinusSrcAlpha`
   on colour and alpha for `normal`. A mode that reads the backdrop ends the pass: the
   texels its polygon's bounding box covers (a texel of margin, clipped) are copied
   into the backdrop, an `Rgba16Float` texture that grows to the largest target that
   reads it and is let go once idle (below), and a new pass draws the item,
   whose `fs_<mode>` loads the backdrop at its own pixel and writes the W3C composite
   with blending off, and the items after it (ADR-0082).    No depth buffer, unless an
   item carries a model's depth (`Item::depth`, ADR-0107 decision 7), or the pass resumes
   over models drawn into the scene depth (ADR-0264): then `load` sets
   `depth_on`, makes the scene depth target (`Depth32Float`, kept for the last two sizes drawn, so a
   frame that draws its canvas and a probe's face doesn't make it again for each) and,
   the first time, `DepthPipelines` (every blend pipeline in both spaces again, tested
   `GreaterEqual` or `Always`, the same again as `fs_model` for a model layer that shares
   the depth, writing it or only testing, and `depth_writer`). A pass that starts the
   target clears the depth to 0. One that resumes over models already drawn into it
   (`Compositor::render_over`) loads the colour and the depth. Models that share the scene
   were drawn into both by `Compositor::draw_shared_models` before that resume (ADR-0264):
   opaque primitives of every one, then transparent primitives far to near. A scene's own
   pass and its cards are drawn together by `Compositor::draw_shared_models_with_cards`
   ([ADR-0303](../../docs/adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md)
   decision 5): the cards of the first run seen through the camera that sorts are keyed
   by `place::depth` (an occluding model layer first, `card_order`), and the pass's
   transparent steps by how far in front of the camera their centres are
   (`SharedPrepared::transparent`). The pass draws its opaque steps and sky and is
   resolved. Then runs of transparent steps (`transparent_steps`, drawn at one sample
   into the target with the resolved scene depth loaded, `SharedPass::clear_depth`
   false) and runs of cards (`render_over`) alternate, far to near, and the items after
   that run follow (`cards_are_drawn_between_the_transparent_primitives`). Under the
   temporal pass, or with no card or no transparent step, the pass is drawn whole and
   the cards after it. A model the
   target can't show is left out of every step (`model::off_target`): the box of its
   bounds' corners, projected as its draw projects them, lies wholly off the target, or
   every corner is at or behind the viewer. A 2D placement or a rigged model is always
   drawn, and with every model left out one empty step, on a model left out, still
   clears what the first step would have. A model left out records no size its live
   textures are needed at on that target
   ([ADR-0249](../../docs/adr/0249-a-nested-scene-is-drawn-at-the-size-it-is-shown.md)),
   so its first frame back may draw a picture sized for a smaller need
   (`a_model_off_the_target_is_told`,
   `the_shared_pass_leaves_out_a_model_off_its_target`). The layer
   then names no content box (`Image::mark_everywhere`): the models can cover any texel,
   so a filter reads the whole picture rather than the cards drawn over them. A model that
   kept its layer was drawn behind its scene's other models
   (`Compositor::draw_model_and_depth_behind`, below), so the composite draws it untested,
   then, where it occludes with the `normal` blend at half opacity or more, writes its view
   depth into the scene depth (the `writer` pipeline, `fs_write_depth`) for the cards after
   it ([ADR-0291](../../docs/adr/0291-a-models-own-layer-is-drawn-behind-the-other-models.md)).
   Every other item seen through a camera (an item with no
   camera is on the screen, outside the models' space, and draws untested) tests its own
   `NEAR_W / w` (the vertex shader's clip z, `min(NEAR_W, w)`) against the scene depth
   without writing
   (`a_shared_model_hides_a_farther_card`,
   `models_in_one_scene_occlude_each_other_per_pixel`). Otherwise
   stacking order is draw order, except that `prepare` sorts each run of consecutive
   items that share one camera with `depth_sort` on and one `Item.depth_run` (a
   transition gives a stinger's items their own), far to near by the depth of their
   box centre along the viewing axis (`CameraView::depth_of`), stacking order breaking
   ties (ADR-0094 decision 4). No cull, so a negative scale still draws (it flips
   the quad). The viewport clips to the canvas.
   With `Blending::Srgb` (ADR-0126) the same pass runs on encoded values: the clear is
   the background premultiplied without the transfer, each fragment's premultiplied
   linear colour is encoded straight and premultiplied again (pipelines built with the
   `ENCODED` override), and the backdrop modes mix the encoded colours directly. After
   the last item of a layer (`render_into`, `render_image`) the whole target is copied
   into the backdrop and one fullscreen draw (`resolve.wgsl`'s `fs_decode`) writes it
   back as premultiplied linear, so a layer's reader sees linear light. `render`'s own
   target is left encoded, and step 4 decodes it. Over a transparent background the copy
   and the draw cover only the box the items could reach (the one a layer keeps as its
   content, #1070), and a pass that drew nothing has neither: every other texel is zero,
   which is zero in both spaces (`a_browser_style_layer_is_decoded_only_where_it_drew`). The curves are written so that 1 encodes
   and decodes to exactly 1, so white survives nested scenes' round trips.
4. **Resolve.** A second pass draws one fullscreen triangle into the sRGB target with
   blending off. It samples the FP16 texel at its centre with a nearest sampler (the
   value a `textureLoad` gives, at about half the cost on llvmpipe, #1449),
   un-premultiplies (zero RGB where alpha is 0) and writes straight linear RGB. With
   `Blending::Srgb` the texel is premultiplied sRGB-encoded colour, as step 3 left it,
   and the pass (`fs_encoded`) decodes the un-premultiplied colour before it writes it:
   the decode and the resolve in one, with no copy of the target and no linear pass
   between (`a_browser_style_frame_is_resolved_from_its_encoded_target`). The sRGB format encodes RGB on store;
   alpha is stored as-is. The triangle writes every texel, so a GPU starts the pass
   cleared (cheap there, and a tiled GPU then reads nothing in), and a software
   adapter starts it loaded, sparing a clear that costs about 0.5 ms a 1080p frame on
   llvmpipe (#1449). The output usage is `RENDER_ATTACHMENT | COPY_SRC |
   TEXTURE_BINDING`, so a snapshot or a later consumer can use it.

   **One whole layer.** A scene whose only drawn item is a premultiplied linear image
   of the canvas's size, laid over the whole canvas texel for texel at opacity 1 in
   `normal` (what a scene's, a master's or an output's filter chain hands back), skips
   step 3: one pass (`resolve.wgsl`'s `fs_layer`) reads the layer itself and writes the
   sRGB target. Per texel it does what steps 3 and 4 would: lays the texel over the
   background in the blending space (encoding first and decoding after in `srgb`),
   then un-premultiplies. The FP16 target is not drawn, copied or decoded: one
   fullscreen pass fewer in `linear`, and in `srgb` two and the backdrop copy. The
   pixels match the long way's within one step of 8 bits
   (`a_scene_of_one_whole_layer_is_resolved_straight_from_it`,
   `a_layer_that_is_not_the_whole_scene_is_composited`).

   **`render_image`** (a nested scene) stops after step 3. It composites into a new
   `Rgba16Float` texture (`RENDER_ATTACHMENT | TEXTURE_BINDING`) of the canvas size
   and returns it as an `Image` read as premultiplied, the same as an upload. So
   placing it filters exactly at partly transparent edges, and nothing is quantised
   to 8 bits between nesting levels. It is one submit, ordered before the submit of
   the outer scene that samples it. The texture belongs to the `Image`, not the
   compositor, so a later `render` cannot overwrite it. **`render_into`** is the same
   pass into a layer the caller already has (`layer` makes one; the `Image` keeps its
   render-target view, so a redraw creates no view either). The layer must be this
   compositor's, the canvas size (a caller drawing a picture into a smaller layer from
   `layer_drawn` passes a canvas of the layer's size, ADR-0249), and not placed by the scene being drawn into it,
   or the call is `RenderError::Invalid` before any GPU work. Submits that placed the
   layer earlier are ordered before the redraw, so they keep the old contents.
   A layer that still holds the very draw it is asked for is left as it is
   ([ADR-0194](../../docs/adr/0194-a-layer-is-drawn-again-only-when-what-it-draws-has-changed.md)):
   the layer keeps what its last `render_into` drew (`Drawn`: the vertices byte for
   byte, each drawn image with its count of writes, its blend mode, mip chain and
   backdrop box, the background and the blending space), and when the scene readied
   for a redraw matches that, and nothing has written to the layer since
   (`Compositor::holds`), nothing is recorded or submitted and the layer is not marked
   as changed, so a scene that places it matches too. A scene with a model's depth is
   always drawn. So every write into an image's texels has to mark it
   (`Image::mark_changed`), as mip chains already needed
   (`a_layer_is_drawn_again_only_when_what_it_draws_has_changed`,
   `a_parent_is_kept_while_the_layers_it_places_are`).
   When the scene does not match but the layer still holds its last draw, over a
   transparent background in the same space with as many draws, only what changed is
   drawn (`Compositor::changed`,
   [ADR-0201](../../docs/adr/0201-a-layer-is-redrawn-only-over-the-boxes-of-the-items-that-changed.md)): each draw that differs
   from the one last drawn in its place (its vertices' bytes, its image and that
   image's count of writes, its mode or mip chain) gives the box it could touch then
   and the one it can touch now, boxes that share a texel are joined, and
   `record_patches` makes each box transparent, draws every draw that reaches it
   clipped to it, and decodes it in `srgb`. More than 8 boxes, boxes over more than
   half the layer, a draw that reads its backdrop, a model's depth, a draw added or
   removed or a background draw the layer whole. The pixels are a whole redraw's bit
   for bit (`a_layer_is_redrawn_only_where_its_items_changed`).
   A layer drawn over a transparent background also keeps what its scene could have
   drawn into: the bounding box of every drawn polygon, a texel of margin, clipped
   (the backdrop copy's box), unioned (#1070). The bounds hold for the layer's current
   change count only, so any later write forgets them. `apply_filter_into` counts its
   write of each layer it drew into, then sets that layer's bounds: for its output, a
   bounded filter's reach past its input's, or unknown ([Filters](#filters)).
   `draw_model` sets its layer's too: the box, on the layer, of the eight corners of
   the model's bounds (`drawn_box`, a texel of margin), `draw_model_and_depth` sets the
   same box on the depth it replaces, and `draw_model_depth` adds
   that box to what its target held, which `render_view_depth` set to its cards' reach
   (nothing, for the empty scene that clears a model's depth). So a small model's layer, its depth and its
   effects cost the model's box, not the canvas. A rigged model, whose pose can leave
   its bounds, and a model whose bounds reach behind the viewer have no box and are
   drawn whole (`a_models_layer_is_bounded_by_its_models_box`).
   A model's layer that still holds the very draw it is asked for is left as it is too
   ([ADR-0246](../../docs/adr/0246-a-models-layer-is-drawn-again-only-when-its-draw-has-changed.md)):
   the model pass keeps, by the layer it drew into (`Kept`), the model and its pose
   count, the frame uniform's bytes, each material's drive, the live texture's picture
   and material, each shadow map, sky and probe picture with its count of writes and
   whether a mip chain read it, the sample count, and the counts of writes of the
   layer, its view depth and its surface layers once drawn. A `draw_model`,
   `draw_model_with_surface` or `draw_model_and_depth` that matches records and submits
   nothing and marks none of them changed
   (`a_layer_still_holding_the_same_model_draw_is_kept`); a layer drawn behind other
   models (ADR-0291), a lit card, a surface drawn
   on its own, a depth-only draw and a shadow map are always drawn. A scene placing the layer as a 2D item
   in `normal`, `additive` or `screen`, at a size that needs no chain, draws only the
   part of its quad whose UVs are inside those bounds (`Shape::trim_to`, the same
   affine map cut down). Outside them every bilinear tap reads only transparent
   texels, which those modes leave the backdrop under unchanged, so the pixels are the
   same and fewer are shaded. A chain spreads texels past the margin and the other
   modes read the backdrop, so those draw the whole quad.
   **`rewrite_rgba8`** refills an upload in place the same way (pass 1 into the
   existing texture).
5. **Readback**, only when asked. `copy_texture_to_buffer` into a map-read buffer,
   rows padded to 256 bytes, then a map and a pack into tightly packed RGBA8. This
   waits on the GPU. The tick that feeds an encoder does not call it. Snapshots and
   tests do. `Compositor::readback_wait` says how long the last `render`'s readback
   waited for the map, which `profile.get` counts in the finish phase rather than in a
   scene's own time. A **`ReadbackRing`** reads outputs back without waiting
   ([ADR-0117](../../docs/adr/0117-real-time-video-thread-model.md) §4): `record`
   copies the output into one of up to `READBACK_DEPTH` (three) map-read buffers in a
   submit of its own and starts its map, tagged by the caller; `collect` polls the
   device without blocking and hands back, oldest first, every frame whose map has
   finished, as tightly packed RGBA8, in the order they were recorded, each in the
   caller's buffer, which the caller may swap out to keep the frame, so a call that
   hands two keeps both. With every
   buffer still on its way (`is_full`) `record` returns `false` for the caller to
   count, and a new size waits until none is out. A ring made `with_copier` leaves the
   copy out of each mapped buffer to a `Copier`'s `jstream-readback` thread: `collect`
   hands it the buffers that have mapped and takes back the frames it has copied, each
   swapped into the caller's buffer, whose old one is reused for a later copy, so the
   caller's thread copies no pixels and a steady size allocates nothing. A buffer stays
   busy until its copy is back, a call or two after its map finished. A copy on a lost
   device reads nothing and hands nothing back (see the lost device above). `record_nv12`
   records into the same ring an output converted by an `Nv12Pass` into `Nv12Planes`
   (step 6), in the same submit: both planes are copied into one buffer, Y then CbCr,
   each row padded, and handed back as tight NV12 (`width × height` Y bytes, then
   `width × height / 2` of interleaved CbCr), the ring's `format()` saying which it
   holds. A change of format is a change of size: it waits until no buffer is out. The source buffer of the ingest pass
   is held to one storage binding (`max_storage_buffer_binding_size`) as well as one
   buffer: a larger frame is `TooLarge` before any buffer is made for it.

6. **NV12** (`convert/`), when the caller records it. `Nv12Converter::bind` ties a
   source (`Rgba8UnormSrgb` or `Bgra8UnormSrgb`, the compositor's output) to a target
   once: it makes the bind group and a 16-byte uniform with the range constants, so
   `Nv12Pass::encode` allocates nothing per frame. Bind again when either texture is
   replaced. `encode` records two fullscreen passes. The Y pass `textureLoad`s each
   texel, which the sRGB view decodes to linear; multiplies RGB by alpha, because NV12
   has no alpha and a transparent canvas should encode as black; applies the sRGB
   transfer to get R'G'B'; and writes `Y' = 0.2126 R' + 0.7152 G' + 0.0722 B'`. The
   CbCr pass writes one texel per 2x2 block, `Cb = (B' − Y') / 1.8556` and
   `Cr = (R' − Y') / 1.5748`. Its chroma is **left-sited**, the H.264 default and the
   same as Windows capture's CPU path: a `[1 2 1]` tap across the block's left column
   and its neighbours on each side, averaged over the block's two rows, with the
   border texel repeated at the edges. Values are quantised as in ITU-T H.273, in
   8-bit codes: limited `16 + 219 Y'` and `128 + 224 C`, full `255 Y'` and
   `128 + 255 C`. The shader rounds to the code and writes `code / 255`, so the unorm
   store is exact everywhere. Odd sizes are `RenderError::Invalid`: NV12 needs even
   dimensions, and dropping a row or column is the caller's choice to make. The caller
   records the pass into its own encoder, after the composite, and stages a shared
   target's `FrameSync` before that submit. `Nv12Converter::submit` does that for a
   platform `GpuFrame`: it stages the frame, records the pass, transitions the frame's
   texture (both plane textures of a two-plane frame) to `PRESENT` as the composite
   does with the frames it samples, and submits,
   holding the compositor's `SubmitLock` from the stage through the submit as `render`
   does.

The composite and resolve passes are one command buffer and one `queue.submit`. `FrameSync::stage` runs
before that submit, for every distinct hold the scene samples, and the command buffer
ends by transitioning each of those textures to `PRESENT` (on D3D12 the `COMMON` state
the platform's other APIs read a shared texture in), which `stage` requires of the
submit. `render_into` does the same. Staging comes after every other step that can
fail (targets, vertex buffer, readback buffer), so a refused canvas or readback stages
nothing. From the first stage through the submit, the compositor holds the queue's
`SubmitLock`. On a platform context that is the context's lock, which the platform's
other submitters on that queue take too, so none of their submits takes the staged
wait and signal. The lock is let go before the readback's wait. The compositor lets go of the holds after the submit, so it keeps no platform
texture busy between frames. The output texture is the
compositor's own, not a shared encode target, so nothing transitions it; an encode
target the NV12 pass writes is transitioned by `Nv12Converter::submit`.

### Resources kept across frames

| Resource | Lifetime |
|---|---|
| Device, queue, pipelines, sampler, layouts | Compositor |
| The blend, depth, model, sky, sky bake and filter pipelines, once made | Every compositor on the device holds its own clone; the device's shared pipelines keep one too (`pipelines.rs`, in the `GpuContext`, or with the compositor for a device of its own), up to 1024, so a later compositor makes none of them again ([Scope](#purpose)) |
| FP16 target, sRGB target, resolve bind group | One set for each size `render` is given. The set of the size last rendered at is used again; those of up to 3 other sizes are kept aside for 240 renders after their last, so a tick that renders an output's picture and a preview's of another size makes no texture (`renders_at_alternating_sizes_keep_their_targets`). A 1920 × 1080 set is about 25 MB |
| Vertex buffer | Grown when the scene needs more vertices, never shrunk; `queue.write_buffer` otherwise |
| Scratch vertex `Vec<u8>` | Cleared and refilled each frame; capacity kept |
| Staged-hold scratch | Refilled for each submit and cleared after it; capacity kept |
| Per-image texture and bind group | `Image`, shared by its clones and dropped with the last |
| Mip chains (one per crop and starting level, at most four), their level views, region uniform and bind groups | Made the first time the `Image` is drawn in 3D or small with that crop; shared by its clones and dropped with the last, or when four newer crops pushed it out. So a crop that changes every frame, or five or more crops of one source, makes and builds a chain per draw |
| A reflected panorama's blurred levels (`panorama_blur.rs`): a texture the size of its mip chain with as many levels, a level uniform and bind group each, and the blur pipeline | With the chain, made the first time a model reflects the sky picture or probe capture it was built from, made again when the chain is rebuilt; the pipeline with the first such chain, or by `warm_3d` |
| What each model layer was last drawn of (`Kept`, ADR-0246): its frame uniform's and drives' bytes, what each of its live textures is on, and weak references to the layer, the model and the pictures it read | Compositor, refilled in place each draw; an entry goes when its layer has been dropped, at the next model draw that keeps one |
| `render_image` texture | The returned `Image`, allocated per call |
| `layer` texture and its render-target view | The returned `Image`; `render_into` reuses it |
| `depth_layer` texture (`R16Float`) and its render-target view | The returned `Image`; `render_view_depth` and `draw_model_depth` reuse it |
| The backdrop (`Rgba16Float`, ADR-0082) and the scene depth target (`Depth32Float`) | Compositor, made by a composite that needs them (an sRGB blending space or a mode that reads the backdrop; a model's depth): the backdrop grows to the largest target composited and goes once no draw over `IDLE_TICKS` needed all of it (ADR-0272), and the scene depth is kept for the last two sizes drawn with one and let go once idle (below). A view depth (`render_view_depth`, a light's shadow map among them) composites nothing and makes neither, so a 2048-texel shadow map neither grows the backdrop (which would then be let go and made again around each map drawn) nor takes a scene depth of its size (#1896) |
| Model pipelines (depth prepass, opaque, blended and faded, each for the three `Cull`s), samplers (one for each pair of a texture's wrap modes, base colour and detail, ADR-0305), frame uniform (`FRAME_SLOTS` slots, one for each model of a batched shared pass), 1x1 stand-in textures | Compositor |
| The in-pass sky's bind-group layout, shader (`sky_fill.wgsl`) and one pipeline for each sample count and surface buffer drawn with (`SkyFill`, warmed with the model pipelines); a bind group for each sky layer each frame it draws | Compositor |
| The model frame bind group of the last draw with shadow maps or reflected pictures, with those textures | Compositor, made again when the maps change; it keeps the maps alive, so it is let go once idle (below) |
| Sky pipelines (the frame's and the bright stars' table's), sampler, 1x1 stand-in picture, and the star table (281 by 64 `R32Uint`) with its 1x1 stand-in | Compositor, made on its first `draw_sky` or by `warm_3d`; a uniform and one or two bind groups per sky drawn (none for a call whose layer already holds the sky); the table rewritten by each draw of a sky with stars |
| Probe resampling pipeline and clamping sampler | Compositor, made on its first `resample_probe` or by `warm_3d`, the pipeline from the device's shared ones (`pipelines.rs`); a uniform, six views and a bind group per resample |
| Sky bake pipelines (full and packed), and each seed's two cube maps (1024² faces, `Rgba16Float` and `R16Float`, about 63 MB, or packed, ADR-0270, `Rg11b10Ufloat` and `R16Float`, about 38 MB) | Compositor: the pipeline made on the first sky with nebulae or a band, or by `warm_3d`; a seed's maps on its first such sky, kept for the 4 seeds drawn last and dropped when no sky has read them for 900 draws of any sky; a compositor that draws no sky at all keeps what it has |
| Surface pipelines (a model drawn into a surface buffer, the layer pipelines with a surface beside the layer, which a shared scene pass uses too, the merge, and its depth-only seed) and the buffer's depth (`Depth32Float`) | Compositor; the depth kept at the size of the last surface buffer cleared, made again for another, and let go once idle (below); a bind group per merge |
| Model depth targets (`Depth32Float`, sampled too, for a view depth read from them), and the view-depth resolve pipelines (single and multisampled) with a bind group per draw that reads one | The sizes of the last four layers a model was drawn into (a model drawn with fewer pixels than its canvas, ADR-0197, or over a part of it, ADR-0251, alternates with draws of other sizes); a layer of a fifth size replaces the one used longest ago, since a pass's attachments must match; each let go once idle (below) |
| Multisampled model targets (ADR-0242): colour (`Rgba16Float`) and depth (`Depth32Float`) at the count `set_model_antialiasing` set, shared by the private layers and the shared scene pass (ADR-0264), and a surface buffer's three with their resolve bind group once a private layer is drawn with one (the shared pass draws none, ADR-0286); the surface resolve pipeline, the shared pass's seed pipeline (one per sample count) and its scene-depth resolve pipeline | The size of the last four multisampled draws at the count set (`model/msaa.rs`), made again for another; a new count lets the others go as the tick ends (a count changed and back within one, as a probe's capture does, keeps them), and each set, and its surface buffer's apart, goes once idle (below); none while models draw with one sample; the pipeline with the compositor |
| A faded item's copy of the scene depth (`Depth32Float`, the shared pass's size and samples; ADR-0303 decision 3) | `ModelRuntime`, made by the first faded item a shared pass draws, made again for another size or sample count, counted with the model targets, and let go once idle (`a_faded_items_depth_copy_is_counted_and_let_go_once_idle`) |
| Post-process anti-aliasing (ADR-0265): the FXAA pipeline, its sampler, and one scratch target (`Rgba16Float`) with its bind group | `model/smooth.rs`, made on the first smoothed draw; the scratch target kept at the size drawn last, made again for another, and let go once idle (below) |
| Temporal anti-aliasing (ADR-0284): the pass's pipeline and parameter buffer, one motion buffer (`Rg16Float`), two history pictures (`Rgba16Float`) for each of up to 4 targets, the prepass-with-motion pipeline at each sample count, and each model's last two clip transforms | `model/smooth.rs` and the model runtime, made on the first temporal pass; the motion buffer at the size drawn last; the history of the target used longest ago makes way for a fifth; histories and the motion buffer let go once idle (below), and kept while another pass is set; transforms forgotten 600 temporal passes after their last |
| Depth of field on models: the model's colour and view-depth layers, the layer a scene's shared models are blurred into (ADR-0287), and the passes' filter with its scratch layers (two tile-sized, one canvas-sized, two of half the canvas) | Compositor, made the first time a model is drawn with depth of field; the layers made again for a layer of another size; layers and filter let go once idle (below) |
| `GpuModel` vertex and index buffers, textures with their mips (BC1, BC3 or BC5 as the loader compressed them where the device samples BC, else RGBA8), material uniforms and bind groups | The returned `GpuModel`, shared by its clones; made once per `Model` version |
| `Nv12Converter` pipelines and layout | The converter |
| `Nv12Pass` bind group, source view, uniform and plane views | The pass; made again by `bind` when the source or target is replaced |
| `Nv12Planes` textures | The planes value |
| `Downscaler` pipeline and layout | The downscaler |
| `Downscaled` texture, view and uniform, and the bind group of the source it last read | The target; the bind group made again when the source texture changes |
| A video delay filter's held frames | Its `VideoFilter`: reused as the ring turns; dropped when the input size changes or the delay is set to 0 ([Filters](#filters)) |
| A multi-pass filter's scratch layers | Its `VideoFilter`: reused by the next call at the same size; replaced for a new size, and dropped when a call asks for fewer ([Filters](#filters)) |
| A filter draw's uniform buffers | Its `VideoFilter`: rewritten by the next call's same draw; made again for another compositor or parameter size, and dropped when a call draws fewer times. They hold no texture ([Filters](#filters)) |
| `ResourceCache` entries | While a frame uses them; then retired until the GPU finishes the last frame that used them, and handed back as `Reclaimed` |

"Once idle" above means `Compositor::end_tick`, which the engine calls once after each
tick's last submit: what the compositor keeps for itself to draw models with (their
depth, multisampled and surface-depth targets, the frame bind group holding shadow maps
and reflected pictures, depth of field's layers and filter) and the scene depth targets
(both sizes kept, each stamped when a pass draws with it,
`a_scene_depth_of_a_size_no_longer_drawn_is_let_go`) go once no draw has used them for
`IDLE_TICKS` (240) ticks. Every `IDLE_TICKS` ticks it also lets go of the backdrop that
blend modes read if no draw since needed all of it, so one grown for a large draw shrinks
back to what the draws after it read
([ADR-0272](../../docs/adr/0272-gpu-memory-goes-back-once-a-large-draw-is-over.md),
`a_backdrop_grown_for_a_large_draw_shrinks_once_idle`). So turning anti-aliasing
down, screen-space reflections, shadows or depth of field off, or removing the last
model, frees what it held within a few seconds instead of keeping it until something of
another size pushes it out (`turning_model_options_off_frees_their_targets`). A model
whose layer is left as it is (ADR-0246) uses none of them, so after `IDLE_TICKS` of
that its next draw makes them again. A compositor that never ends a tick keeps them as
before.

The devices this crate and every platform open take `jstream_platform::memory_hints`:
allocator blocks of 8 to 16 MiB, so a target larger than that, a multisampled or surface
target among them, gets memory of its own, released when it is freed. Blocks freed by
the 3D extras' targets can still be kept by textures made meanwhile, but small blocks
keep little: in `cargo xtask perf3d` on a Radeon 780M at 1080p, wgpu's `MemoryUsage`
(blocks of up to 64 MiB) left about 1.4 GB more held after the extras went off, and
these blocks about 0.7 GB, with the same CPU and GPU time a frame
([ADR-0277](../../docs/adr/0277-gpu-allocator-blocks-of-8-to-16-mib.md), ADR-0272;
`the_device_suballocates_from_bounded_blocks`). Every `IDLE_TICKS` ticks `end_tick` logs the allocator's allocated
and reserved bytes at `info` (`gpu memory`) when the reserve moved by 64 MiB or more,
beside the bytes of the model targets the compositor keeps and of the caller's cache
(`note_cache_bytes`, from `ResourceCache::bytes`), so a profile can tell memory the
engine holds, and where, from memory the allocator keeps. With it goes `gpu memory by
allocation label`: the device's live allocations summed by the label each texture and
buffer was made with, the 16 largest as `label=MiB×count` and the rest as `other`, so
memory outside the cache and the model targets (a model's own textures and buffers, an
output's frames) is named too. `end_tick` returns whether it
logged, so a caller can log beside it; `ResourceCache::bytes_by` gives the cache's bytes
by kind of key, each image's own texture apart from what was made for it (its mip
chains and blurred panoramas, `Image::attached_bytes`), and
`VideoFilter::scratch_bytes` a filter's scratch layers. A compositor that draws now
and then (the engine's snapshot thread) calls `let_go_of_kept` once it goes idle, which
lets go of all of it at once.

**`ResourceCache`.** A frame runs `begin_frame`, `upload`, `import` or `layer` for each
image it draws, its passes, then `end_frame`. `upload` keyed by an ID reuses the entry when the
caller's version and the size are unchanged, rewrites the same texture for a new
version, and makes a new texture (retiring the old one) for a new size; `layer` reuses
a layer of the same size, and `depth_layer` a depth layer of the same size, each making
its own kind anew where the key held the other
(`the_cache_keeps_depth_layers_apart_from_layers`). `end_frame` retires every entry the frame did not use (but one `keep_while` keeps),
registers `Queue::on_submitted_work_done` for the frame (the frame fence: it records
the newest finished frame in an atomic), polls the device once without blocking, and
returns the retired images whose last frame has finished. A steady frame allocates
only that callback; a frame that fails before `end_frame` leaves its retirees to the
next frame's fence, which covers it. `frame` names the frame being built, so work that
several draws of one frame share (a source's video chain) can run once in it.
`set_extent` places a key's image as if it were another size (ADR-0073); a reused entry
keeps the extent it had, so a caller that sets one sets it on every frame, and a new
texture starts at its own size (an upload held small, at its frame's).

`upload_if_needed` and `upload_drawn_if_needed` are `upload` and `upload_drawn` of
pixels the caller reads only if the cache must upload: the closure is called only when
the entry doesn't hold that version at that size, and when it gives none the entry is
left as it was (marked used, so what it held is still drawn) and the call returns
`Ok(None)`. A caller that lets go of a still's pixels once uploaded (`jstream-core`'s
`still`, #1139) uploads through them, and calls `keep_while(key, alive)`: the entry is
kept while no frame uses it, for as long as the shared flag is true, so the still is
drawn at once when it is shown again. The entry keeps the flag's `Arc` until it is
replaced or retired and hands it back in `Reclaimed`, so the cache never drops the
last reference on its thread.

`upload_drawn` (#1139, ADR-0117 §2) is `upload` for a frame only items draw, so its
texels need be no finer than its draws sample them. `upload_frame_drawn` is the same for
`upload_frame`'s CPU video frame, choosing its size the same way, so a capture shown
small (a webcam in a small box) is converted from NV12 straight into the small texture. Each `render` notes on the image how
much of its frame's resolution each item needed (`Image::record_draw`: the texture's
share of the frame over the texels per canvas pixel along the item's less minified axis,
and all of it for a 3D placement of an upload; a layer placed in 3D records the texels
per pixel where its polygon is drawn largest, at the near end of each edge from the
ratio of the ends' `w`, `Shape::projected_minification`; and a model's draw records
for each live texture the densest texture coordinates of the parts that take it against
the most pixels a unit of each covers at a corner of that part's bounds (the model's, for
a rigged model),
`model::live_minification`). On a cache where `draw_uploads_small` is on (off by
default, so a deterministic render such as a snapshot draws every upload whole), the
first frame of a key holds the upload at what the caller's `planned` need says (whole
when it is 0), and each later frame reads what the draws needed over the frames since
(once a frame, so every mix of one frame draws the same texels), takes the larger of
that and `planned` (the caller plans over every mix, so a mix drawn only every other
tick, which records no draw on the ticks between, never makes the upload shrink and
grow again, and a cut to a larger placement is drawn sharp at once), and holds it at a
power-of-two fraction of the frame's size with a quarter of headroom over that, between
a sixteenth and the whole: the next larger size once a draw needs more than it holds,
a smaller one only once that size would be half or less of what it holds, and the same
texture otherwise, so a small change in size uploads nothing. A frame under 256 × 256
texels is always whole. On lavapipe, ten 1080p stills drawn at about 250 × 140 held
about 21 MB each whole (the `Rgba16Float` texture and the mip chain a small draw
samples) and about 3.5 MB each held at a quarter.
`layer_drawn` (ADR-0249) chooses a layer's size the same way, from the need its draws
recorded and the caller's `planned`, with `Image::full` the picture's size and its
extent set to it, so the scene that places it is unchanged; the caller lays its scene
out on the picture and scales it onto the layer's pixels
(`the_cache_holds_a_layer_at_the_size_it_is_drawn`).
`retire_filter` hands the cache a `VideoFilter` no frame runs any more: it may hold
textures of its own (a video delay's ring), so it waits for the same fence and comes
back in `Reclaimed` (`Reclaimed::filters` counts them) to be dropped with the images.
`retire_image` does the same for an image handle a caller stops holding (a shader
source's scene slot, when the scene's layer is remade), so a texture whose last handle it
was is freed with the images.

`import` keyed by an ID samples a `GpuFrame` with no copy (`import_premultiplied`
does the same for a premultiplied texture, and `import_opaque` for a capture, and each
replaces an entry the key imported another way, as a new import does). The entry's image carries
the frame's `FrameSync` hold, so each `render` that draws it stages it, until
`end_frame`, which drops every live entry's hold (as retiring does): a cached image
never keeps a platform texture from being reused. The import itself, texture view and
bind group, is kept: a frame in the texture the key showed recently swaps that
texture's import back in, so a platform ring of N textures costs N imports once, not
one per frame. At most eight such kept imports per key; a frame of a new size retires
the kept imports of the old size, which the platform has released. An upload or a
layer under the key replaces the import, which retires as any entry does.

A returned output texture is a clone of the cached sRGB target. The next `render`
overwrites those texels, including when the canvas size is unchanged. Readback bytes
are a separate owned copy.

### Placement math

Canvas coordinates: x right, y down, origin at the top left. Every quad comes from the
protocol's shared formula ([`geometry.rs`](../jstream-protocol/src/geometry.rs)), so
what the compositor draws and what a UI overlay computes cannot disagree.

**Geometry.** `ItemGeometry::content` gives the cropped image's rectangle in the box's
local frame (origin at the box centre, before rotation) and its UVs: the whole box for
`stretch`, the centred largest rectangle of the crop's aspect ratio for `fit`, the
centred smallest covering one for `fill`. `flip_h` and `flip_v` swap that rectangle's
`u` or `v` pair, which mirrors the cropped, fitted image about the box centre without
moving the box. `place` intersects that rectangle with the
box, which only changes `fill`, and cuts the UVs in proportion, so the clip needs no
scissor or shader change, and a flipped `fill` keeps the mirror of the same middle. Clipping in the local frame is exact for any in-plane
rotation. `ItemGeometry::place` then maps the four clipped corners: rotation about the
centre, then `center` added. With 3D neutral that mapping is affine, so linear UVs
across the quad are correct.

**3D.** With non-neutral 3D, `place` takes `ItemGeometry::drawn_polygon`: the content
clipped to the box and then by the near plane, three to five vertices with canvas
point, UV and `w`. Its edge lines (inward normal and offset, in canvas pixels, for
either winding) go to the shader for coverage. Each vertex is then pushed out one
pixel, to where its two edges moved out a pixel cross (capped at 4 pixels from the
corner for a sharp one), and that point is mapped back into the plane with
`unplace` and `drawn_vertex`, so its `w` and UV stay exact. A point that can't be
mapped back, past the near plane, keeps the unpushed vertex. An item seen edge-on or
wholly behind the viewer draws nothing.

**Through a camera.** An item with `camera` set takes this path whatever its angles:
`prepare` builds the camera's `CameraView` for the canvas, again only when the camera
changes from one item to the next, and `place` calls the `_seen` forms, `drawn_polygon_seen`, `unplace_seen` and
`drawn_vertex_seen`, which place the box by its pose in the scene's space
([ADR-0094](../../docs/adr/0094-scene-cameras.md)). The near plane, edge push and
coverage are the same. An item the camera can't place, such as a box far past the
drawable bound seen from close by, draws nothing rather than failing the frame, and a
vertex the edge push can't move stays where it was. A camera that `SceneCamera::view`
refuses makes the render `RenderError::Invalid` (`camera`), as a bad opacity does; the
engine only passes cameras the graph accepted.

**Depth of field.** A camera with `focus_px` and a `blur_px` above 0
([ADR-0108](../../docs/adr/0108-camera-depth-of-field.md)) blurs each fragment by its own
distance along the view: `Shape.dof` carries the focus as a `w` (`focus / f`), the far
blur (the view's, which a fixed-aperture camera scales by its zoom and focus,
[ADR-0223](../../docs/adr/0223-a-camera-with-a-fixed-aperture-blurs-like-a-real-lens.md)) and the shape's largest blur to every vertex, and `composite.wgsl`'s `source` works
out `r = blur · |w − focus| / w`, at most that largest blur and 64 px, from the
fragment's interpolated `w`. Under half a pixel it takes the
one sample as before. Otherwise it averages 16 taps on a golden-angle spiral over the
disc, turned per pixel, each read through `textureSampleGrad` at the mip level of the
taps' spacing (explicit gradients are allowed in the branch), and widens the edge
coverage to `clamp(d / 2r + 0.5)`. `place` pushes every vertex out by the larger of a
pixel and the largest blur radius of the shape's corners (`CameraView::blur_at`), the
largest on a plane; past the edge `w` runs on beyond the corners', so the cap keeps the
soft edge inside the push and it falls off whole. A vertex that blur pushes past the
horizon, where it can't be mapped back to the plane, is pushed by a pixel instead.
Colour is averaged in linear light, so a blur keeps the item's mean light. A 3D model's
layer (ADR-0107, below) is placed flat, so its `dof` is zero: the model is blurred as
its layer is drawn instead.

**Depth of field on models** ([ADR-0165](../../docs/adr/0165-depth-of-field-on-models.md)).
When a `ModelDraw`'s camera has a focus, `draw_model` draws the model and its view depth
(`1 / w`, read from the layer's tested depth as `draw_model_and_depth` does) into a layer
and a depth layer the compositor keeps, or the caller's own view depth when it gave one, then runs `model::focus::ModelFocus` from them into the target through
the filter runtime, as an internal filter no chain can hold. Its six passes, the first
five sharing `focus/common.wgsl`'s `coc`, the card's circle of confusion: `tiles.wgsl`
takes the largest radius in each 8 × 8 block, `reach.wgsl` the largest of the tiles whose
radius reaches each tile, and `pack.wgsl` puts each pixel's `1 / w` beside its tile's
reach `R`. The blur is then drawn as two layers
([ADR-0193](../../docs/adr/0193-depth-of-field-on-models-gathers-at-half-size.md)): a
pixel of radius `r` spreads in the wide one by the share `wide(r)`, 0 under 0.75 px and
1 from 2 px, and in the narrow one by the rest. `gather.wgsl` draws the wide layer at
half the layer's size, each texel for one pixel of its block of two by two, the corner
alternating. It reads 48 taps on a golden-angle spiral over a disc of radius `R`, turned
per pixel, from the full-size colour and depth, a tap past the layer's edge reading the
edge pixel. A tap adds its colour times `wide(r) / n(r)`, `n(r)` the spiral's taps within
`r` of its centre (about `48 r² / R²`, counted exactly so a surface of one blur adds up
to its whole colour), where its own radius `r` reaches the pixel, a tap farther than the
pixel reaching no farther than the pixel's own radius, so a soft near part spreads over
a sharp far one and never the reverse. Taps narrower than the spacing `R / √48` add
nothing; taps on a sharp nearer part scale a soft farther pixel's sum up by the share
left. Empty pixels are infinitely far, so a silhouette softens outward. `smooth.wgsl`,
at half size too, replaces each texel whose pixel's radius is 1.5 px or more by a mean of
its 5 × 5 neighbours, weighted by their own softness and by a cone one and a half tap
spacings wide (at most 0.4 of the radius), which evens out the gather's grain. Last,
`resolve.wgsl`, at the layer's size and drawn with the shader-source prelude for its
three textures, takes the wide layer from the 3 × 3 texels around the pixel, each
weighted by how near its pixel is and how alike that pixel's radius is to this one's,
and spreads the narrow layer itself: each of the 3 × 3 pixels around gives its share
`1 - wide(r)` (all of it under the tap spacing), over itself alone at radius 0 up to all
nine at about 1.8 px, a neighbour past the edge being the edge pixel. The narrow layer
goes under the wide one. Where 16 points on a spiral over the disc of radius `R` all hold
the model, the two are scaled up to the pixel's own opacity where they fall short of it:
the estimates run a percent or so short here and there, and over a layer placed on a
bright backdrop (ADR-0287) that let a sky's stars speckle an opaque out-of-focus surface
(`golden_model_depth_of_field_leaves_a_covered_layer_opaque`).
All three read colours through `finite`, NaN as 0 and infinity as the half-float maximum, so
one non-finite pixel isn't spread into a disc of dots.
Where `R`
is under half a pixel the pixel is copied, so a model in focus draws exactly as without
depth of field, and a camera without one skips all of it.
A scene's shared models are blurred once
([ADR-0287](../../docs/adr/0287-depth-of-field-blurs-a-scenes-shared-models-once.md)):
`Compositor::draw_shared_models_focused` draws the shared pass into the kept colour layer,
cleared to transparent, and writes the scene depth the cards test as before. It makes the
kept depth layer from the scene depth (`blend_scene_depth`), with each model's blended
primitives drawn into it, and each faded or additive model whole at half opacity or
more, as a scene's view depth is made. The same passes then blur that layer into a third
kept layer, which the caller places flat over the scene layer before the cards. Drawn
over no sky, that pass is multisampled rather than temporally smoothed
(`depth_of_field_blurs_shared_models_once`).
The blur and its 64-pixel cap count in canvas pixels. For a target with fewer pixels
than its extent ([ADR-0197](../../docs/adr/0197-3d-models-draw-with-fewer-pixels-when-the-gpu-is-short-of-time.md)),
the kept layers are the target's size and stand for the same canvas, and both are scaled
by the target's width over its extent's, so the blur covers as much of the picture
(`golden_model_drawn_with_fewer_pixels_is_as_soft_out_of_focus`).

**Models.** `draw_model` asks `ItemGeometry::solid` (in `jstream-protocol`) for the map
from the model's space to the viewing frame, composed in `f64` relative to the camera,
and for the model-to-clip matrix built from it. Into a layer with a `Window` (ADR-0251)
it draws the whole canvas's view cut to that part (`windowed`), which
`GpuModel::seen_box` gives a caller the box for
(`a_model_drawn_over_its_part_of_the_canvas_looks_the_same`). Only the product is
`f32`, so a far
camera doesn't jitter. Depth is reversed `Depth32Float`, cleared to 0 with `Greater`:
with perspective, clip `z` is `NEAR_W`, so `z / w = NEAR_W / w` and the GPU's own
`z ≤ w` clip is ADR-0050's near plane; without (a 2D scene with no `perspective_px`) it
is linear in the model's depth. Opaque and masked primitives draw twice in the one pass.
First a depth prepass (`fs_prepass`, which discards what `fs` discards: below the floor
cut, a masked texel under its cutoff; a back face of a single-sided material is culled
before it, below) writes
depth and no colour (in a temporal pass, ADR-0266, `fs_velocity` instead: the same
discards, and the texel's screen motion from the model's clip transform on the frame
before, kept in the frame uniform beside this frame's without its offset). Then their shading draws with an `Equal` test and no depth writes,
so a pixel that several surfaces cover is shaded once, at the nearest, and not once a
surface: the shading is by far the dearer part (up to five textures, eight lights, the
shadow taps and the sky), and a model seen from inside, such as a room or a cockpit, has
several surfaces behind most pixels. The clip position is `@invariant`, so both draws
place a fragment at the same depth. Drawn multisampled (ADR-0242), both draws and the depth
target have the layer's samples: the depth and the `Equal` test are per sample and the
shading still runs once a pixel, and the colour resolves into the layer as the pass ends. The shading draws the primitives last to first:
where two lie in one plane both pass the equal test and the later draw replaces the
earlier, so that order shows the first of them, as before (inside one primitive the
triangles still draw in index order, so of two of its own in one plane the later shows)
(`golden_model_opaque_primitives_show_the_nearest_in_any_order_and_the_first_in_a_plane`).
Blended primitives follow, far to near by their centres, testing without writing. Across
models that share a scene, that order is one list: every model's opaque primitives, then
every transparent primitive far to near, into the scene's colour and depth (ADR-0264).
How a see-through surface draws follows its kind of alpha
([ADR-0303](../../docs/adr/0303-see-through-3d-surfaces-are-drawn-by-their-kind-of-alpha.md)).
A cutout (`MASK`) primitive's prepass turns its alpha into a coverage that rises over
about one pixel around the cutoff (`cutout_coverage`). When the pipeline draws more
than one sample, that coverage becomes the samples it covers (alpha to coverage on the
prepass pipelines). At one sample, a pixel is kept where its coverage is above a fixed
noise (`pixel_noise`). The shader's `cutout_edge` override says which, and only the
prepass cuts: the opaque shading draws where the prepass left depth
(`a_cutout_edge_is_covered_in_part_when_multisampled`). A shared pass's item under full
opacity with the `normal` blend and an opaque or cutout material is one
`SharedStep::Faded`. That step is sorted by the model's centre among the transparent
primitives and drawn as a render pass of its own. First the scene depth is copied into
a depth the runtime keeps (`faded_depth`). Then the item's opaque prepass is drawn into
that copy, its shading where the depth is `Equal` (the `faded` pipelines, source-over at
its opacity) and its own blended primitives. So only its nearest surface shows and the
scene depth is left as it was (`a_faded_model_shows_only_its_nearest_surface`). A
double-sided primitive drawn blended draws its back faces, then its front faces, with the
pipelines that cull the other side (`Cull::passes`,
`a_double_sided_blended_material_draws_its_back_faces_first`); an additive one draws once.
Each model of the pass is made ready once (`ModelRuntime::prepare_shared`: its view,
clip transform, lighting, frame uniform, frame textures and live textures' groups), not
once a step, and its transparent primitives' order comes from the same view. The steps
are then drawn by `ModelRuntime::draw_shared`, apart from a model's own layer
(`draw_as`): every run of steps of one phase in one render pass, so a pass is three render
passes (prepass, shading, transparent) whatever its models, and one more for each item
faded as one picture (`a_shared_pass_draws_each_phase_in_one_render_pass`), or four when
it draws its scene's sky itself (`draw_shared_models_under_sky`): a `SharedStep::Sky`
render pass between shading and transparent
(`a_shared_pass_drawn_onto_its_sky_matches_the_sky_composited_first`; its pipeline
names the surface layers' own formats, ADR-0311, and a packed sky reads as opaque,
`a_shared_pass_onto_a_packed_sky_writes_its_surface_buffer`), recorded into one command buffer and
submitted together (`ModelRuntime::begin_batch` and `end_batch`, around
`paint_shared_models`'s call), not one submit a step: a submit is a fixed cost on the
drawing thread, in the driver and on the GPU, and a pass of 25 models took about 50, a
floor's mirror and each probe face as many again. Each model writes its frame uniform into
a slot of its own in the batch (`FRAME_SLOTS` of them, bound at a dynamic offset; slot 0
is a draw's that submits alone), so every write lands before the batch runs. A model's
material and live-texture uniforms are the model's, not the item's: an item that would
write them differently from an earlier item of the batch (two items of one model with
different drives) submits the batch first, and so does a full batch, ending the render
pass there and going on in a new one; any draw that isn't part of the batch submits it
first too (`a_shared_pass_submits_its_steps_together`).
Each draw of a model, in the shared pass, its own layer, a depth view (a shadow map, the
view depth) or behind other models, leaves out a primitive whose box lies wholly past one
side of the view's clip volume, or behind the viewer (`culled`, with 1 % of slack for a
temporal pass's jitter; #1986): the same test `off_target` makes of the whole model, made
of each primitive. A rigged or morphed primitive is always drawn, since its pose can take
it past its box (`a_primitive_is_left_out_only_when_its_box_is_wholly_off_the_view`).
A primitive of up to 65,536 vertices is uploaded with 16-bit indices, any other with
32-bit ones (`GpuPrimitive::index_format`). Its vertex buffer holds two streams
(`vertex_streams`): every vertex's 12-byte position, then the other 84 bytes of each,
bound to the first two vertex slots. A primitive whose depth needs only its position
(`GpuPrimitive::lean`: an opaque material, no vertex a rig weighs and no morph targets)
draws its prepass, its view depth, its shadow maps and its depth behind other models
from the first stream alone (`vs_position`, the same placement `vs` makes, so the
shading pass's equal test keeps what the prepass left;
`a_lean_primitive_draws_as_a_full_one`): an eighth of the vertex fetch.
A model that keeps a layer of its own still has this depth to itself. In a 3D scene with
other models it is drawn behind them
([ADR-0291](../../docs/adr/0291-a-models-own-layer-is-drawn-behind-the-other-models.md)):
`draw_model_and_depth_behind` leaves out each whose box on the layer misses the model's
(`seen_region`; `off_target` where a box can't be told) or that is wholly farther than the
model (`view_reach`), and draws the rest's opaque
and masked primitives' view depth (`ModelRuntime::draw_behind`: one pass, one submit, each
model at its own slot of the frame uniform, through the layer's window) into a depth layer
the compositor keeps at the layer's size. With none left the layer is drawn and kept as any
other. `depth_resolve.wgsl`'s `fs_seed` writes it, scissored to the model's box, into every
sample of the model's depth in place of the clear, and the model is drawn against it, so a
fragment they hide fails the nearer-wins test whatever its alpha. Its view depth is then
resolved by `fs_single_behind` or `fs_multi_behind`, which leave out every sample still at
the seed. A layer drawn behind models is drawn again every frame, never kept (ADR-0246)
(`a_model_layer_drawn_behind_the_other_models_hides_per_pixel_at_any_alpha`, whole at one
sample and windowed at half its pixels at four). The
pipeline culls a one-sided material's back faces, so they are never rasterized in any
pass that shades (the layer's prepass, shading and blended draws, and the surface
draw). A mirrored map (`Solid::mirrored`, or a model in a texture seen from behind)
swaps which face is the front, so each of those pipelines comes in three (`Cull`:
back, front, none). The back-culled set, which a one-sided model drawn as placed takes,
is made with its sample count; the front and none sets are made by `warm_3d`, or else
the first time a draw needs them (`RolePipelines::get`), so opening the renderer makes a
third of them, as it did before the cull moved into pipeline state, and a prime on a
thread of its own makes the rest before a double-sided or mirrored model's first draw. A primitive draws with the one its material's `double_sided`
and the draw's mirroring pick, set only when it changes from the primitive before, so
the draw order is as it was. `fs_depth`'s draws keep both faces. A back face of a
double-sided material turns its normal and tangent over together, so a normal map tilts
its back as the turned-over front would. The bitangent takes its sign from the raw
`front_facing`: a mirrored map reverses the cross product of normal and tangent, a back
face needs it turned over though that cross product isn't, and the raw flag is false with
either alone and true with both. A material with no normal map keeps the interpolated
normal as it is.
`upload_model` refuses a primitive whose vertex or index buffer would pass the
adapter's `max_buffer_size` (wgpu panics there rather than failing).
`Compositor::model_uploader` gives a `ModelUploader`, which makes the same upload on
whichever thread calls it
([ADR-0177](../../docs/adr/0177-models-upload-off-the-render-thread.md)): it holds
clones of the device's handles and of the model pipelines' layouts (`UploadKit`), and
submits nothing, so what it wrote goes with the queue's next submit, before any draw of
the model. Each texture level is written from the model's own bytes in bands of at most
4 MiB (`TEXTURE_BAND_BYTES`), since wgpu holds the queue's lock while a write is copied
in: a thread that submits meanwhile waits for one band
(`golden_model_one_uploaded_on_another_thread_draws_the_same`). A texture goes up as the
loader holds it ([ADR-0269](../../docs/adr/0269-model-textures-are-compressed-as-they-load.md)):
straight RGBA8, or block compressed as BC1 (opaque), BC3 (with alpha) or BC5 (a normal
map's red and green), an eighth or a quarter of RGBA8's memory (a 2048² texture with its
mips from 22 MB to 2.8 or 5.6 MB). The loader compresses (`jstream-media`'s
`model/bc.rs`), so an upload copies blocks and compresses nothing. On a device without
BC (`TEXTURE_COMPRESSION_BC`, which every desktop GPU has and the engine's devices ask
for), or when a retry short of memory leaves a level 0 that isn't whole blocks of 4
(wgpu takes a compressed texture only so), each level is decoded to RGBA8 as it is
uploaded, as a GPU would sample it
(`golden_model_textures_go_up_as_the_loader_compressed_them`). The shader reads a normal
map's red and green and makes its z, `sqrt(1 − x² − y²)`, since BC5 holds no blue; a
BC5 map lights as its RGBA8 one does
(`golden_model_a_normal_map_tilts_the_same_way_mirrored_and_from_behind`). A texture the GPU has no memory for (an
out-of-memory error from making it, caught in a scope of its own) is made again without
its largest level, then the next, until it fits, and a warning says so: the model draws
a little softer rather than not at all. When not even its 1 × 1 level fits, the upload
fails with that error
(`a_texture_short_of_memory_is_uploaded_without_its_largest_levels`). A vertex is 96
bytes: position, normal, tangent, UV and colour as `f32`s, then four joints as `u16`s,
four weights and the second UV. Each of a material's five textures reads the set its
`TextureRef` names through its transform: the material uniform's last ten `vec4`, two
a texture (`uv_values`, `tex_uv` in `model.wgsl`,
[ADR-0274](../../docs/adr/0274-a-model-reads-its-second-texture-coordinates-and-texture-transforms.md);
`golden_model_a_texture_reads_its_set_through_its_transform`).

**Skinning** ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md) decision
7). A rigged model's upload holds its palette in a storage buffer (bind group 2, read by
the vertex shader), its rest pose until `Compositor::pose_model` writes another (the
palette already written is not written again, nor counted as a new pose); a model
without a rig, and a lit card, bind one shared identity that no vertex weighs. In `vs` a
vertex with any weight stands at the weighted sum of its joints' matrices times its
position, its normal turned by that matrix's cofactors (its inverse transpose times its
determinant, whose sign keeps the normal outward) and its tangent by the matrix, so
every draw of it (its layer, a view depth, a shadow map) takes the same pose. A
blended primitive sorts by the middle of its rest pose
(`golden_model_a_pose_turns_a_rigged_model_on_the_gpu`). The palette holds a rig's
morph weights after its slots, sixteen to a matrix, and bind group 2 has a second
buffer of morph deltas ([ADR-0278](../../docs/adr/0278-a-model-plays-its-animated-morph-weights.md)):
a primitive whose targets a clip's weights blend in binds its own (a header of its
target count, vertex count and first weight, then each target's position, normal and
tangent deltas as three `vec4` a vertex), and every other draw binds one shared buffer
of no targets. Before skinning, `vs` adds each target's deltas times its weight to the
vertex (by `vertex_index`) and makes its normal and tangent unit again
(`golden_model_morph_weights_reshape_a_rigged_model_on_the_gpu`). `model.wgsl`
shades glTF's metallic-roughness model (GGX, Smith, Schlick; Karis's environment fit)
under the studio rig, fixed to the viewing frame, or unlit. Schlick's `1 - v·h` is held
to 0 or more, since with a light straight behind the viewer `v·h` rounds above 1 and a
GPU's `pow` of a negative base is NaN
(`a_sun_straight_behind_the_camera_shades_no_nan`). The roughness is widened by how far
the shading normal turns across the pixel (`filtered_roughness`, Tokuyoshi and
Kaplanyan's geometric specular anti-aliasing: a variance of 0.25, adding at most 0.18 to
GGX's alpha squared), so a highlight on detail finer than a pixel spreads over it rather
than landing on it one frame and missing it the next. The maps that shape a highlight,
the metallic-roughness and normal maps, are read a mip level softer than the picture
(`SHAPING_MIP_BIAS`, 1): a highlight is far from linear in them, so a smooth line or a
bump a texel wide, read at about a texel a pixel, glints on a pixel one frame and
between two the next, which the normal's turn across the pixel doesn't catch. A level
softer, each pixel takes in about two texels and the glint holds as the model turns
(`a_glint_on_detail_a_texel_wide_holds_as_the_model_turns`: on lavapipe, the light over
a bloom threshold of 2 jitters 2.5% a frame rather than 7.6%, and 2 pixels a frame
light for one frame rather than 6). A map magnified twice or more is still read
at its sharpest level. The base colour, occlusion and emissive maps keep the picture's
level, so lettering and lit strips stay as sharp. A fragment's light is held to
8192 (`MAX_RADIANCE`) and is none where it isn't a finite number, so the half-float
layer, its resolve and what blends over it stay finite.

**Live textures and reflections** (ADR-0107 decision 5). Each of `ModelDraw::textures`
replaces a map of the parts it is on with another image
([ADR-0250](../../docs/adr/0250-a-model-shows-a-live-texture-on-each-part-it-names.md)):
the base colour's, or by its `map` (`TextureMap`) the emissive map's or the normal
map's ([ADR-0309](../../docs/adr/0309-a-models-emissive-and-normal-maps-are-layers-too.md)).
For each map a part (a primitive) takes the first of that map's textures whose `on` is
its material's glTF name or its node's or mesh's (`Primitive::names`), else the first
with no `on` (`taken`, one slot a map), each read over its `region` of the part's first
texture coordinates, whatever set and transform the file's own texture had (for the base
colour the material uniform's sixth `vec4`; for the other two their own coordinate rows,
`live_values`, `a_live_texture_spans_its_region`). A live emissive map glows at full
strength where the material's emissive factor is zero
(`golden_model_a_live_emissive_map_glows`); a live normal map is marked (`card.z`) and
read back to a normal map image's values, unpremultiplied and encoded to sRGB again
(`live_normal`), with normal mapping on at full scale where the material has none
(`golden_model_a_live_normal_map_shapes_the_light`). `draw_model` samples each through a mip chain of the whole
image (`Region::whole`, kept on the image like a 3D item's and rebuilt only when the
image changed), bound with the material's own base-colour sampler. Each of a material's
five textures is read through a sampler of its `TextureRef`'s wrap modes (repeat, clamp
or mirror along each axis; a material with no base-colour texture of its own reads a live
picture clamped; `WrapSamplers`, made once, and `material_entries`,
[ADR-0305](../../docs/adr/0305-a-models-alpha-is-shown-as-its-material-says.md)): 16×
anisotropic for the base colour at binding 1, and 4× for the surface, normal, occlusion
and emissive maps at bindings 7 to 10
([ADR-0192](../../docs/adr/0192-cheaper-sampling-in-3d-scenes.md)), and the
material's uniform marks it a premultiplied linear picture (`card.y`), which the shader
divides by its alpha before multiplying. The material bind groups that carry it are
(`LiveSet`, one per material and set of slots some part takes) are kept on the `GpuModel` while
the chains' textures and what each is on stay the same, so a steady frame makes none. A texture with no image binds a transparent 1x1. A
`reflection` image takes the environment's slot (`reflection_values`: no gradient,
intensity 1, the camera's axes, or the viewing frame's in a 2D scene), so it is read as a
scene's sky picture is, blurred by roughness over the same ring of taps, with or
without scene lights; an unlit model ignores it
(`golden_model_a_live_texture_replaces_the_base_colour`,
`a_model_shows_a_live_texture_on_each_part_it_names`,
`golden_model_a_reflection_replaces_the_studio_environment`).

**Scene lights** (ADR-0143 decision 3). With `ModelDraw::lights` set and a camera, the
rig is replaced by the scene's lights. `SceneLight` holds a light in the scene's space
(position and aim, `f64`), and the draw takes each into the viewing frame through
`CameraView::in_view` and `direction_in_view`, so only light positions relative to the
camera reach the GPU as `f32`. Ambient lights sum into one linear colour that scales the
environment terms. The first `MAX_SCENE_LIGHTS` (8) other lights in the order given (the
caller's stacking order, before any depth sort) each take a slot, lit or not, so a light
fading to intensity 0 never lets a ninth on; any after them are dropped, and the caller
logs that. A slotted light is packed into the frame uniform, four `vec4` each, unless
its intensity isn't above 0, a value is non-finite, or a spot or directional light has
no aim. A caller passes lights only for a model its source lights by the scene. `scene_light` in `model.wgsl` fades a point
or spot light by `(1 − (d / range)²)²` (none at range 0) and a spot light by a
`smoothstep` across the outer `softness` of its cone (a hard edge at softness 0), and
shades each with the studio key light's `light`. Without a camera, or unlit, the lights
are ignored and the frame is the one ADR-0107 draws.

**Driven materials** ([ADR-0171](../../docs/adr/0171-live-data-from-a-daw-drives-scenes.md)
decision 4). `ModelDraw::materials` holds `MaterialDrive`s, each adding to every
material or to the file's materials of one name: to the base colour, lightened in sRGB;
to metallic and roughness, each within 0 and 1; to the glow's strength, a multiplier 1
at rest within 0 and `MAX_EMISSIVE_STRENGTH` (64); and by name to the glow's colour,
scaled by its own brightness. A drive can also set the base colour (`set_color`) or the
glow's colour at its own brightness (`set_emissive`) before the others add, the last
one that sets winning (ADR-0171 decision 5), and set the glow's strength
(`set_emissive_strength`, for a `replace` modifier,
[ADR-0260](../../docs/adr/0260-a-replace-sets-a-models-glow-strength.md)) the same way. The draw writes each changed material's uniform before it
encodes, and a later draw that doesn't change it restores it, so another placement of
the same model draws it as it is. A material with a live texture binds a uniform of its
own for each set of slots its parts take, which is driven the same way
(`golden_model_a_draw_drives_its_materials_by_name_and_only_for_itself`).

**Shadows** ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md) decision
3). `ModelDraw::shadows` holds up to `MAX_SHADOW_MAPS` (2) `ShadowMap`s: which of the
lights casts it, the map, the light's view (`SceneCamera`) it was drawn through, and its
softness. A map is a view depth drawn from the light, as `render_view_depth` draws cards
and `draw_models_depth` draws models (one pass for all of them), into a square depth layer (`SHADOW_MAP_PX`, 2048, as
the engine draws them: 8 MB a map), so its red is `1 / w` of the caster nearest the light. The draw
takes each map's view into the model's viewing frame (`shadow_view`: the light's
position and axes through `in_view` and `direction_in_view`, its focal length and
principal point, and a filter radius of 0.75 to 12 map pixels by softness) after the
lights in the frame uniform, and binds the maps beside it (the frame bind group's
bindings 1 and 2; white stand-ins without, and one bind group kept per pair of maps, so
a steady frame makes none). A map whose light isn't packed, or of another compositor, is
left out. A fragment reads a light's maps only where the light reaches it at all, facing
it, within its range and inside its cone: elsewhere the light adds nothing however lit
the map says the fragment is (#1984). `visibility` in `model.wgsl` pushes the fragment off its surface by a map
pixel's size there, projects it into the light's view (`map_point`), and averages 12 disc samples
(`map_disc`),
rotated per pixel. Each sample (`shadow_tap`) compares the four map texels around it,
each lit where its stored `1 / w` isn't nearer the light than the fragment's by more
than 0.2%, and blends the four by where the sample lies between their centres, so a
shadow's edge ramps across a texel; outside the map is lit. A sample whose four texels
are all on the map reads them with one `textureGather` at the corner they share, through
the frame bind group's binding 6 (a nearest, clamped sampler without anisotropy: the
model sampler's anisotropy gathered other texels on lavapipe); one reaching past the
edge reads them one by one. Every sample is read: a
first pass of five, the disc's middle and rim, missed a shadow narrower than the disc
lying between them, and left fully lit pixels beside darkened ones
([ADR-0294](../../docs/adr/0294-a-shadow-reads-every-filtered-tap-of-its-disc.md), replacing
[ADR-0192](../../docs/adr/0192-cheaper-sampling-in-3d-scenes.md) decision 1). A shadowed light's light is scaled by that share
(`golden_model_a_shadow_map_shadows_a_scene_lit_model`, a cube's and a card's map;
`golden_model_a_thin_soft_shadow_darkens_every_pixel_its_disc_crosses`, a thin bar's soft
shadow). A light with two maps, a lone sun's near map and its map of the whole scene
([ADR-0295](../../docs/adr/0295-a-lone-shadowed-sun-draws-a-sharper-map-near-the-camera.md)),
is read from the first that holds the fragment's whole disc (`map_covers`), and from its
last where neither does.

**Environment** ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
decision 9). `ModelDraw::environment` is the scene's sky (`Environment`: sky, horizon
and ground colours, an intensity, its turn, tilt and roll, and maybe a picture), used
only with `lights`. It is packed after the shadow maps (`environment_values`: the
colours as linear light times the intensity, how the picture stores alpha or -1 for
none, whether the lights hold an ambient one at any intensity
(`SceneLighting::has_ambient`), and the camera's axes with the sky's turn, tilt and roll
undone (`Environment::sky_axes`,
[ADR-0182](../../docs/adr/0182-a-sky-follows-its-items-tilt-and-roll.md)), which take a
viewing-frame direction to the sky's own axes), and the picture is bound beside the maps (binding
3, with the model's repeating sampler at 4; white without). In `model.wgsl` it replaces
the studio gradient for the ambient and reflected terms: `sky` turns the direction into
the sky's axes, then reads the gradient (horizon to sky by
the square root of the height up, horizon to ground over a quarter of the way down) or
the panorama (`panorama`: its centre ahead along -z, up at its top, decoded by the
filters' `to_premul_linear` from `filter/colour.wgsl`, which the model shader is built
with, so a page painted as premultiplied sRGB code values reads as an upload of the same
colour does, `golden_model_a_premultiplied_srgb_panorama_decodes_as_an_upload`), over a
ring of 8 taps around the direction for a spread: the reflection at the square of the
roughness. The diffuse light is one read (`sky_matte`) a level above the one a spread of
1 reads, where a filtered texel spans about what that ring's nine reads did
([ADR-0192](../../docs/adr/0192-cheaper-sampling-in-3d-scenes.md)); a gradient has no reads to save. Where the fragment is wholly its probe's and the capture saw
something all along the ray (its alpha at least 0.999, `probe_covers`), the sky's
reflection would be multiplied by nothing and is not read. `draw_model` and `light_card` read a sky picture of
this compositor through a mip chain of its whole picture (`Panoramas`, built as a live
texture's is and rebuilt only when the picture changed, premultiplied linear, so the
uniform's mode then says so), and a spread reads the level whose texels are about as
wide as the ring's taps are apart (`blur_level`: `log2` of the panorama's width times
`sin(atan(spread)) / 8`), each read kept half a texel of that level inside the top and
bottom rows (`panorama_uv`). A bright point then spreads into a soft glow rather than
one sharp copy per tap (`golden_model_a_rough_surface_blurs_a_starry_sky_smoothly`).
The ring is run once per build of the chain, not per fragment (`panorama_blur.rs`): the
chain's blurred levels (`Mips::blurred`, as many as it has, `Rgba16Float`), made with it
and made again only when it is rebuilt, hold at level `m` the ring at the spread whose
`blur_level` is `m` (taps `2^m` level-0 texels apart, capped at a spread of 1), read at
level `m`, and level 0 unblurred, so a mirror stays sharp. A model binds them in place of
the chain and reads one trilinear sample at the spread's level where it read nine (18
inside a probe); a picture bound without levels (not this compositor's) still runs the
ring. `sky_matte`'s level a step coarser then holds the widest ring too, so a matte
surface's sky is a little softer than one read of the chain
(`a_panoramas_blurred_levels_spread_its_light_and_keep_it`,
`a_panoramas_blurred_levels_are_made_again_only_when_it_changes`). An ambient light scales it; with none it lights the model on its
own (`golden_model_an_environment_lights_a_model_from_its_sky`).
A reflection probe's capture (`ModelDraw::probe` and `CardDraw::probe`, a
`ProbeLookup`: the panorama `resample_probe` drew, the box's centre and half size in the
scene's space and its edge fade, ADR-0170 decisions 3 and 5) is read only with `lights`,
a camera, `Lighting::Scene` and a panorama of this compositor; anything else draws as
without one. It is packed after the floor cut (`probe_values`: the centre in the viewing
frame, the scene's axes there with the half sizes, the fade and how the picture stores
alpha) and bound at binding 5 (a stand-in without, never read). `probed` replaces the
environment's reflected light for a fragment inside the box: its reflected direction is
corrected to the box (`probe_dir`, where the ray from the fragment leaves the box, seen
from the centre, so nearby walls line up), read with the sky's ring of taps at the same
spread, from a mip chain of the capture as the sky's is (`probe_light`), and where the capture saw nothing (its alpha) the environment
shows through. The box's weight rises from 0 at a face to 1 `fade` inside
(`probe_weight`) and mixes with the environment, which alone lights anything outside;
the diffuse light still comes from the environment, and the capture is not scaled by
the ambient light (`golden_model_a_probe_replaces_the_environment_inside_its_box`).
A scene's **surface buffer**, for its screen-space reflections (ADR-0170 decision 4):
`Compositor::clear_surface(targets)` clears three canvas-sized layers and a depth of
their size. The three are **surface layers** (`Compositor::surface_layer(width, height,
n)`, `ResourceCache::surface_layer`), each in its own format on the device
([ADR-0311](../../docs/adr/0311-3d-render-target-formats.md)): the first holds the
normal folded onto the octahedron (`oct_encode` in `model.wgsl`, two values in -1..1),
`1 / w` and the flag that the reflection may be replaced, in `Rgba16Float`; the second
the BRDF and the roughness in `Rgba8Unorm`; the third the environment's reflection in
`Rg11b10Ufloat`, or `Rgba16Float` on a device that can't draw and multisample into it.
That is 16 bytes a pixel (20 without), not 24, and the same for each sample of a
multisampled draw's three. Every pipeline that writes them names those formats, the
readers (`surface_resolve.wgsl`, `surface_merge.wgsl`, the screen-space reflection's
passes) read `1 / w` and the flag from the first layer and unfold its normal, and a
layer of another format given in their place is `RenderError::Invalid`. `Compositor::draw_model_with_surface(draw, target, surface)` draws a model's
layer and, from the same shading (`fs_with_surface`, its opaque primitives only), its
surface into three layers of the layer's size, cleared first (multisampled, the
surface is drawn at the layer's samples and `surface_resolve.wgsl` keeps each texel's
nearest sample, its largest `1 / w`, never a blend, ADR-0242 decision 3); then
`Compositor::merge_model_surface(layers, targets)` merges them into the buffer
([ADR-0185](../../docs/adr/0185-how-reflections-landed-off-by-default.md)) where
they are nearer than what it holds (`surface_merge.wgsl`, one full-screen triangle cut
to the box the model drew in, its depth `1 / w` squeezed into 0..1), so a model isn't
shaded twice for it. The layers may be smaller than the buffer, for a model drawn with
fewer pixels than its canvas (ADR-0197): each of the buffer's texels takes the layers'
texel it falls in, unfiltered, and the box is grown to the buffer's texels it covers. `Compositor::draw_model_surface(draw, targets)` draws a model
straight into the buffer instead (`fs_surface`, writing the same depth), for one whose
layer drew no surface. Between `Compositor::begin_model_surfaces` and
`end_model_surfaces` those draws are one batch, as a shared pass's steps are: one command
buffer, a frame-uniform slot each, one submit; a clear, seed or merge submits what the
batch holds first, so it runs in its place
(`a_batch_of_surface_draws_is_one_submit_and_draws_the_same`,
[ADR-0286](../../docs/adr/0286-a-multisampled-scene-pass-leaves-its-surface-buffer-to-a-batch.md)). `fs`, `fs_with_surface` and `fs_surface` share `shade`, so the
buffer holds what the model's layer was shaded with (`fs_surface` passes `shade` no direct
light, which the buffer doesn't hold, so its draw reads no shadow map): the shading normal in the viewing frame and `1 / w`;
the split-sum BRDF its environment's reflection was weighed by, times the occlusion,
and the roughness; and that reflection as `fs` added it (its probe's where it has one),
with 1 where a `scene`-lit, not blended surface may have it replaced. Where the
material's alpha is under one half nothing is drawn, as for its view depth
(`a_models_surface_marks_where_a_reflection_may_be_replaced`;
`a_surface_drawn_with_the_layer_merges_as_a_second_draw_would`).
`Compositor::draw_shared_models_over_with_surface(target, models, surface)` has a shared
scene pass write the buffer itself
([ADR-0264](../../docs/adr/0264-the-shared-3d-pass-is-multisampled.md) decision 9):
its pipelines carry the three targets beside the colour, cleared with the scene depth on
the pass's first step, and only the opaque shading (`fs_with_surface`) writes them, so the
nearest opaque fragment of all the sharing models wins. A model that isn't
`SharedModel::reflects` is drawn with the frame's `item.opacity.y` at 1, which makes
`surface_of` write zeros there, as a cleared buffer holds. The transparent and additive
pipelines leave the targets as they are. `Compositor::seed_surface(targets)` then sets
the buffer's depth from its own `1 / w` (`fs_depth` in `surface_merge.wgsl`, no colour
target) in place of `clear_surface`, so a model merged or drawn after the pass is kept
only where it is nearer.

**Lit cards** ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
decision 10). `Compositor::light_card` shades a flat picture by a scene's lights
(`CardDraw`: the picture, the card's geometry and camera, its roughness, metalness and
emissive strength, and the same lights, shadow maps and environment a model takes). It
shades in texture space: the target is the card's own picture size, and it draws the
unit quad `CARD_BOUNDS` with a clip matrix that spreads it over the whole target, while
the world matrix places it as the card stands in the scene, so each texel is lit where it
stands and the engine then places the lit picture as it would the plain one. The
material is built per call, with the picture as both base and emissive texture and
`card` set, so `model.wgsl` unpremultiplies the picture (it holds premultiplied linear
light) and emits the emissive strength times it; the card is double-sided, and lit from
whichever side the camera sees (`sees_front`).

**Legacy.** `place` asks [`legacy_quad`](../jstream-protocol/src/geometry.rs) for the
quad. For a source of size `(sw, sh)`, the image's extent, and crop `(left, top, right, bottom)` that
function:

- takes `cw = sw - left - right`, `ch = sh - top - bottom`, and skips when either is
  `<= 0` or the source size is zero;
- sets the destination size to `(cw * scale.x, ch * scale.y)`, and skips when either
  component is 0 (a negative component reflects that axis);
- covers the cropped texels with UVs `u0 = left/sw`, `u1 = (sw-right)/sw`, and the
  same for `v` with y down in the texture;
- puts the destination rectangle's top-left at `position`, then rotates clockwise
  about that corner by `rotation_deg`. In y-down coordinates that is
  `x' = px + dx·cos θ − dy·sin θ`, `y' = py + dx·sin θ + dy·cos θ`.

When finite fields overflow there (the destination size or a corner past `f32::MAX`),
`place` draws nothing rather than failing the frame: the graph keeps every finite
transform that 0.3 accepted, so a scale like `1e35` can be stored.

This crate then maps those canvas pixels into clip space:
`x_ndc = x/canvas_w·2 − 1`, `y_ndc = 1 − y/canvas_h·2`.

Opacity outside `[0, 1]` and any non-finite placement field, colour or opacity is
`RenderError::Invalid`, not a clamped draw. So is an item whose image another
compositor made, visible or not.

### Device selection

`Compositor::open` builds an instance with
`InstanceDescriptor::new_without_display_handle` and the backends this crate enables:
Vulkan, DX12 and Metal (one `wgpu` pin, ADR-0004; features are additive,
[R-RS-010](../../docs/RULES.md#R-RS-010)). No GLES backend: lavapipe covers Linux
without an EGL stack. Instance flags start empty and `with_env()`, so a debug build
does not require the Khronos validation layer; `WGPU_VALIDATION` still opts in.

Adapter order when `OpenOptions` asks for software (`OpenOptions::headless`):

1. `force_fallback_adapter: true`, which is a CPU adapter when the backend has one
   (lavapipe, WARP).
2. Any adapter, so a machine with a GPU and no software rasterizer still runs.
3. `RenderError::NoAdapter` when the instance has none.

When it asks for hardware (`OpenOptions::hardware`, the default, which the engine's
render, snapshot and preview threads, the tests and the benchmarks use; on WARP a 720p
program ran at about 10 fps, #433): on Windows, a D3D12 hardware adapter first, since
the platform's capture, interop and encoders are D3D11/D3D12 and wgpu's own pick on a
Radeon 780M was Vulkan (a D3D12 device that won't open is logged and skipped, and WARP,
which D3D12 offers when it has no GPU, is skipped too); then, everywhere, the
high-performance adapter without `force_fallback_adapter`, then the software adapter,
then `RenderError::NoAdapter`. The device asks for `TIMESTAMP_QUERY` and
`TIMESTAMP_QUERY_INSIDE_ENCODERS` when the adapter has them (the pack passes' and the
frame units' GPU time, the second so a timestamp is a bare write and not an empty
compute pass, [Filters](#filters)),
`TEXTURE_ADAPTER_SPECIFIC_FORMAT_FEATURES`, `TEXTURE_COMPRESSION_BC` (a model's
compressed textures uploaded as they are, **Models**) and `RG11B10UFLOAT_RENDERABLE` (a
compact sky's packed bake, ADR-0270) likewise, as the engine's devices
on Windows, Linux and macOS do too, and no other optional feature.
A hardware adapter whose device refuses to open (limits
below the defaults, a removed or hung GPU) falls back to the software adapter too, and
the error names both when that fails as well. When the pick already was the software
adapter (no GPU), its device error is returned without a second try. A machine with no
GPU still runs, on lavapipe or WARP.

`Compositor::on_context` does not search. It uses the `GpuContext` it is given.

Logging goes through `tracing` (adapter name at open). No `println!`.

<a id="filters"></a>
## Filters
<!-- @section
covers = ["crates/jstream-render/src/filter/**"]
depends_on = ["docs/adr/0025-typed-settings-kind-descriptors.md", "docs/adr/0026-source-filter-chains.md"]
-->

The built-in video filter kinds ([ADR-0025](../../docs/adr/0025-typed-settings-kind-descriptors.md)
descriptors for [ADR-0026](../../docs/adr/0026-source-filter-chains.md)'s video chain),
and the GPU passes that draw them. The kinds are grouped by roadmap item, one module
each under `src/filter/` (`pack`, `aspect`, `multipass`, `assets`, `depth`). Each kind has a
`video_filter` descriptor, the mapping from its settings (complete, as the graph stores
them) to shader values, and its WGSL. A test checks that every kind is unique, that its
defaults pass its descriptor, and that they build its pass.

**Where they run.** `jstream-core`'s chain runtime (roadmap V0,
[core › Design](../jstream-core/README.md#design)) keeps a `VideoFilter` per enabled
filter of a source's video chain and runs them in order before placement, of a
scene's over its composite, of an item's effects over its box, in a layer
grown by their summed outsets at the first effect that draws past its input
([ADR-0065](../../docs/adr/0065-scene-chains-and-item-effects.md), ADR-0125), and of the master
stage's and an output's over the mix an output draws
([ADR-0080](../../docs/adr/0080-program-master-and-output-chains-v2.md)), each into a
cached layer with `apply_filter_into`. `video_filter_descriptors()` is how its
`kind.list` gets these kinds, and `video_filter_outset(kind, settings)` how far a
drop shadow, outline, glow, bloom or border draws past its input at its settings, never
more than its `max_outset_px` (ADR-0136); core sizes an item's layer by it. A border
draws past it only with an outer stroke: its gap, its width and an antialiased pixel
(#1376).

**Pixel units** ([ADR-0211](../../docs/adr/0211-a-filters-pixel-settings-count-in-its-inputs-extent.md),
#1680). A built-in kind's `px` and `px/s` settings count in its input's extent, the size it
is placed at, not its texels, so a blur covers the same share of the picture on a model's
layer drawn at half size (ADR-0197) or a source drawn sharp at twice its size (ADR-0073).
Before a filter draws (`VideoFilter::fit`, from `apply_filter_into`), each is multiplied by
the input's texels per extent pixel (`filter::units`): along its axis for an `_x`, `_y` or
one-way setting (a scanline's spacing, a colour fringe), by the geometric mean of the two
for a radius or a width, rounded for an `int`. The pass reads them so and keeps its own
caps. They are worked out again only when the scale changes. A border's frame corner
counts in the frame image's pixels and is left alone, as are the depth-aware kinds (their
scene's pixels, over a canvas-sized composite) and pack effects and shader sources, whose
parameters the engine can't tell apart. A test fails on a pixel parameter that is neither
scaled nor named as counting in something else. So `Pass::reach` counts in texels, from
the scaled settings; `video_filter_outset` in extent pixels, as the settings do; and the
pad (`set_pad`) in texels, which only an item's effects layer has. Core places that layer
at its box's size, and one scaled down to fit the largest layer side at the box's canvas
size, so its texels per extent pixel are the scale core works the pad out at
([ADR-0219](../../docs/adr/0219-a-big-items-effects-layer-is-placed-at-its-boxs-size.md), #1720).

**The harness.**

- `VideoFilter::new(kind_id, settings)` builds a kind's pass; `set_settings` updates it
  in place, keeping its state; `output_size` is the size it draws for a given input,
  so a filter can change the source's reported size. Only aspect ratio does (its crop,
  pad and stretch reshape the frame); every other kind keeps its input's size
  (**Bounds** below).
- `Compositor::apply_filter(filter, input, clock)` draws the filter over `input` into a
  new layer of that size, in one submit. `apply_filter_into(filter, input, output,
  clock)` draws into a layer the caller keeps (a `ResourceCache` layer), so a chain
  that runs every frame allocates no output; it refuses an output of another size than
  the filter reports, the input itself, or an image that isn't a layer. `clock` is the media-clock time, for filters
  that move or hold frames, and the song on it: its position (`FilterClock::beat`,
  quarter notes from the engine's tempo, a MIDI clock or a DAW's clock over JTunnel, 0
  without one, ADR-0148), its tempo, the quarter notes in its bar and whether it plays
  ([ADR-0304](../../docs/adr/0304-shaders-read-the-song-and-a-daws-data.md)), for those
  that follow the tempo. `FilterClock::song` works out what a shader reads of it in
  `f64`: the beat wrapped to `SONG_WRAP_BEATS` (3,360), where it is in its beat and its
  bar, the bar count, the tempo and 1 while playing. An imported input's `FrameSync`, and that of any image the
  filter reads besides it (`Ctx::hold`), is staged once the pass has recorded, right
  before the submit, and the submit hands those textures back in `PRESENT`, as `render`
  does. The prelude's `frame.time` is that time wrapped
  to a day (better than 10 ms in an `f32`) and jumps back once a day, so a kind that
  moves with time computes its phase on the CPU in `f64` and passes it in its `Params`.
- A pass records fullscreen draws through `Ctx::draw`. Every filter shader is appended
  to one prelude (`prelude.wgsl`) that defines the fullscreen triangle, the bindings
  (input, a linear clamp sampler, a `Frame` uniform with the input, output and aux
  sizes, the time and the song (`beat`, `beat_phase`, `bar_phase`, `bar`, `bpm` and
  `playing`, from `FilterClock::song`), 64 bytes, an optional aux image, and the filter's `Params` uniform) and
  colour helpers. `src`, `texel` and `aux` always return premultiplied linear colour:
  a straight import is premultiplied after sampling, and a premultiplied import (a
  browser page) is divided by alpha, decoded from sRGB and multiplied again, and an
  opaque import (a capture) has its alpha read as 1, as the compositor's own draw does
  (`Frame`'s `alpha` and `aux_alpha` say which). A pipeline is built on first use and
  kept for the compositor's life, keyed by the shader's label and source (up to four
  sources per label, so a reloaded pack's old and new filters don't evict each other).
  It is taken from the device's shared pipelines when a compositor on it built the same
  one ([Scope](#purpose)), so only its shader module is made again.
  A shader wgpu refuses, by its own validation or a backend compiler's, is a
  `RenderError`, not a panic: error scopes for both catch the module and the build, and
  the refusal is cached, in the compositor and with the shared pipelines, so it isn't
  recompiled every frame or by the next compositor. A backend's internal error (its
  compiler out of memory, say) is cached in the compositor alone, so the next
  compositor tries the shader again. When a compositor drops a filter's old source to
  keep a newer one, the shared pipelines let go of it too. An external filter's uniform bytes that
  aren't a multiple of 16 (at least 16) are refused the same way.
- A multi-pass filter draws into `Ctx::scratch` layers first. A draw either replaces
  its target or blends premultiplied src-over it.
- **Bounded filters** (#1070). Some kinds draw transparent wherever they are far from
  their input's non-transparent texels, keep their input's size, and draw every pass
  over the whole frame at that pass's scale. Such a kind gives `Pass::reach`, how far
  past that content it can draw, in input texels (from its scaled settings):
  - A blur gives its span plus one working texel for its downsample and one for its
    read back.
  - `image_mask` and `scene_mask` multiply by coverage, so they give 0.
  - A drop shadow gives its offset plus that span. For its blur, it moves the bound
    into its grown shape frame (`Bound::placed`).
  - A glow gives its radius, the half pixel to its nearest shape pixel's centre and
    one more pixel, rounded up. Its nearest-seed passes run in the output's frame, and
    under a bound each pass clears what lies outside it, which holds no seed they need:
    the bound holds every seed within the reach of a pixel it shades, the two scans
    read along the row and the column between a pixel and its seed, and the flood's
    steps that carry a seed to a pixel stay in the rectangle between the two.

  Each reach is the kind's whole support, so outside the bound a whole-frame draw is
  transparent too. A kind that opts in joins the test that draws each kind both
  bounded and whole (`tests/content.rs`), because nothing else checks that promise.

  When the input's content is known (`Image::content`: a transparent scene's layer, or
  a bounded filter's output), `apply_filter_into` grows it by the padding, the reach
  and one pixel into a `Bound` on the output. Each `Ctx` draw shades only that bound,
  scaled to the target and grown by two texels: one for a scratch size that was
  rounded up, one for a filtered read. A target whose content is known isn't cleared
  whole first (#1449): it is loaded, and made transparent over that content when the
  draw doesn't replace all of it; any other is cleared. What each draw leaves becomes
  its target's content once the submit is made, the output's too, so the next filter
  of the chain is bounded, and so is the scene that places the result. An empty input draws nothing. Every other kind can
  draw anywhere (a held frame, a scroll, a program, a reshaped frame, a pack effect),
  so its output's content is unknown.
- Each `apply_filter` makes its output layer (`apply_filter_into` reuses the caller's).
  A multi-pass filter's `Ctx::scratch` layers (up to three, each at most the filter's
  output size, about 16.6 MB at 1080p) come from a pool its `VideoFilter` keeps (V0): a
  call's `n`th scratch layer is the call before's `n`th when the size is the same, so a
  filter at a steady size makes them once. A layer of another size replaces it, and one
  a call doesn't ask for is dropped at its end. A pass never keeps a scratch layer, or
  relies on its contents, past the call that takes it. A filter's draws keep their two
  small uniform buffers in that pool too (#369): a call's `n`th draw reuses the call
  before's `n`th, rewriting them with `queue.write_buffer` before the submit. They are
  made again for another compositor or when the parameter block changes size. Each draw
  still makes its bind group and two views: they hold the textures it reads, and a kept
  one could outlive the cache entry that owns those textures and free them on the
  drawing thread (R-RT-003). Besides its scratch layers and these buffers, a filter keeps
  between frames only the video delay's ring of held frames (its own layers,
  `Ctx::layer`, never scratch ones) and the reference image an asset or scene kind is
  given (`VideoFilter::set_reference`, see Assets and references below), and a
  shader-source program's images, slots and feedback layers (below).

**External kinds** (effect packs, ADR-0035). `ExternalFilter` is the seam for a kind
whose WGSL arrives at run time: a label (the kind ID), WGSL appended to the prelude
(exported as `FILTER_PRELUDE`, which packs validate against), and the `Params` bytes for
a settings map. `VideoFilter::external(kind_id, filter, settings)` draws it as one
replacing pass. [`jstream-effects`](../jstream-effects/README.md#purpose) implements it
for each pack effect.

**Shader-source programs** (ADR-0093, `src/filter/program/`). `ExternalProgram` is the
seam for a shader source's program: a label, 1 to `PROGRAM_MAX_PASSES` (8) passes, the
pack's decoded images, the `Params` bytes, and the picture's size for a settings map.
`VideoFilter::program(kind_id, program, settings)` draws it as a filter that ignores its
input (the source's stand-in frame) and reports the program's size as its output size,
so the chain runtime keeps, updates and retires it like any filter. Each pass is one
replacing draw of its WGSL appended to `PROGRAM_PRELUDE` (its own `prelude.wgsl`, then
the shared `colour.wgsl` helpers the filter prelude also ends with, then `noise.wgsl`'s
`hash12`, `hash22`, `noise` and `fbm`, then `sky.wgsl`'s `sky_dir` and `sky_uv`, which
take a pixel of an equirectangular panorama to the direction it shows and back, as the
sky backdrop and a model's reflections read one: a program drawn that way is a 3D
scene's sky when an environment light reads it as its picture, ADR-0307). Its bindings: the `sys` uniform at 0 (the
source's and the pass's sizes, `time` since the program last started, `clock` as
media-clock seconds wrapped to an hour, the frame count, the audio levels, each
input's alpha mode and the song as the filter prelude's `Frame` has it, 112 bytes,
`SYSTEM_BYTES`, which the built-in passes that share this prelude write too), a linear clamp sampler at 1, a linear repeating one at 2, `Params`
at `PROGRAM_PARAMS_BINDING` (3), and its inputs from `FIRST_INPUT_BINDING` (4) up, at
most `PROGRAM_MAX_INPUTS` (12). The runtime makes a bind group layout per input count
on first use, and caches pass pipelines as it caches filter shaders, under
`<label>#<pass>`. A pass draws at its `scale` of the program's size, the last one at the
whole size. An input reads another pass (listed earlier, this frame's picture; the pass
itself or one listed later, the frame before's), one of the program's images (uploaded
on the first draw, and again for another compositor), or a slot the chain runtime fills
(`VideoFilter::set_input`: a scene's composite), transparent while empty, or
`ProgramInput::Audio`, the audio data image: `PROGRAM_AUDIO_BANDS` (64) by 2 data texels,
row 0 the spectrum's bands and row 1 the waveform as `0.5 + 0.5 * sample`, made with the
program's images, silent until the first `VideoFilter::set_audio`, and rewritten in place
(`image::rewrite_unit_f16`, from a fixed array) when what it hears changes, or
`ProgramInput::Daw`, the DAW data image (ADR-0304): `PROGRAM_DAW_WIDTH` (128) by 3 data
texels laid out from a `ProgramDaw` (row 0 the `PROGRAM_DAW_MODS` (32) Mods, pitch bend
and pressure; row 1 each MIDI note's held velocity in red and hit in green; row 2 each
controller), all 0 until the first `VideoFilter::set_daw`, and rewritten in place only
when its bytes change. A pass read back as feedback draws into one of two layers it keeps (`Ctx::layer`)
and swaps every frame; they start transparent, are made again at a new size, and are
cleared on the next draw after `VideoFilter::restart`, which also starts `time` and the
frame count from 0 (kept, so a restart allocates nothing).
A feedback last pass is copied into the output. Every other pass draws into scratch
layers, and a non-feedback last pass straight into the output. `VideoFilter::set_audio`
hands over the levels, bands and waveform (`ProgramAudio`) for the next frame. A program whose layers at its size (one per
pass, two for a feedback pass, `Rgba16Float`) would take more than `MAX_PROGRAM_BYTES`
(512 MiB) fails to draw, so a live `width` and `height` can't take gigabytes, and each
side is held to 4096, so the output layer made before that check is at most 128 MiB.
A steady frame allocates no list: the passes' pictures, a pass's inputs, the `sys`
bytes and the bind group's entries live in kept or fixed-size storage, bounded by
`PROGRAM_MAX_PASSES` and `PROGRAM_MAX_INPUTS`. Tests draw programs of one and two passes,
feedback on the pass itself and on a later pass with a restart, images and slots, the
audio image, and
`sys`, and a program over the cap, on the test adapter; `jstream-effects` draws one that
reads the DAW data image and the song.

**GPU time of a frame's units** (ADR-0103, `profile.get`'s `gpu_ms`, `src/spans.rs`).
`Compositor::begin_gpu_frame` opens a timed frame (on a device with `TIMESTAMP_QUERY`,
while one of its 3 frame sets is free), `gpu_unit` names the unit the work that follows
belongs to, and while one is named each submit of the compositor's own work
(`Gpu::submit_work`: the model, sky, ingest and compositor passes) is bracketed by two
timestamp writes in the work's own command buffer: `Gpu::work_encoder` opens the encoder
with the first and `submit_work` closes it with the second. One dropped unsubmitted lets its span go (`Spans::abandon`), since
wgpu zero-fills only query slots never written and the frame sets are reused, so its slots
could hold an earlier frame's stamps. Each is a bare write on a
device with `TIMESTAMP_QUERY_INSIDE_ENCODERS`, else an empty compute pass. A pass costs
wgpu-core far more than the write, since it sizes its resource trackers by the most
buffers and textures the device has ever had alive at once, and a timed frame stamps
every submit twice (#1896). The stamps take no command buffers of their own because each
buffer takes an encoder, and wgpu keeps every encoder it made in a pool that never
shrinks, each holding the most commands it once recorded: on a Radeon 780M (DX12) that
pool, not the GPU allocator, is most of what stays resident once the 3D extras are off
(#1916). A command buffer runs in order, so the span is the GPU running that work, not
the time it sat waiting for the drawing thread. `end_gpu_frame` resolves the frame's
timestamps (at most 256 spans) and maps them, and `gpu_units` polls without waiting and
hands back each unit's GPU time in each frame read since, a frame or two late. Inside a
unit, `gpu_part` names a part of its work (a number from 1 to 255, 0 for none; naming a
unit clears it), and the spans submitted meanwhile come back under the unit's id with the
part in its top 8 bits (`gpu_unit_part` splits them), so a drawer can tell a model's draw
or a filter apart from the rest of the unit while the units still add up to the frame. A
frame's way out goes through `submit_work` too: a readback ring's copy, with its NV12
conversion when it has one, and the conversion into an encode target
(`Nv12Converter::submit`), so a drawer that names a unit around them times them
(`a_readback_and_its_conversion_are_timed_in_the_unit_named`). Texture writes carry no
timestamps.

**Submits a thread made** (`submits_on_this_thread`, `src/gpu.rs`). Each submit to the
queue costs its thread a fixed time in wgpu and the driver however little work it
carries, and a frame makes one per pass. The crate counts its own, per thread:
`Gpu::submit_work`'s, the timed frame's resolve, the encoders' conversion and the test
readbacks. A drawer reads the count at the end of each frame, and `profile.get` reports
the difference per frame (`DrawerProfile`'s `submits`). A platform's or a browser's
submits on the same queue are not counted.

**GPU time of pack passes** (#349, `src/timer.rs`). A pack's WGSL is validated, not
bounded, so `jstream-core` quarantines a kind whose pass runs too long on the GPU
before the OS resets the device. `Compositor::time_passes` turns the timing on (it
reports `false` on a device without `TIMESTAMP_QUERY`, which times nothing; a
compositor nobody asked times nothing either). Then each external filter or shader
source application (`Pass::timed`, which returns the kind ID), and each of the
built-in 3D extras `ambient_occlusion`, `volumetric_fog` and `screen_space_reflections`
(timed under their own kind, which has no `/`, for `jstream-core` to draw them cheaper
when one runs too long,
[ADR-0247](../../docs/adr/0247-a-3d-extra-that-runs-too-long-holds-the-extras-at-their-cheapest.md);
the other built-in kinds return `None`), is bracketed by two timestamp writes (bare writes where the device can, as for spans,
else empty compute passes),
resolved and copied to a small mappable buffer in the same submit, one of 32 slots.
`Compositor::gpu_times` polls without waiting and hands back each time whose map has
finished, with its kind, a frame or two after its draw; an application with every slot
on its way isn't timed. It allocates nothing: a slot's label string is reused. A
device opened by this crate, or by the platform crates' contexts, asks for
`TIMESTAMP_QUERY` and `TIMESTAMP_QUERY_INSIDE_ENCODERS` when the adapter has them. A test times a pack filter on the test
adapter (lavapipe has the feature) and checks a built-in one isn't timed, while a 3D
extra is, under its kind.

**The kinds.** Each group documents its kinds here as it lands.

The single-pass pack (V1, `src/filter/pack/`): one draw each (sharpen takes a second
at a radius above 1), keeping the input's size. The colour kinds work on straight sRGB-encoded colour, as OBS does, so OBS's
numbers carry over; sharpen works on premultiplied encoded colour. Each decodes back to
premultiplied linear light on the way out.

- `color_correction`: `gamma` (−3..3; above 0 brightens, OBS's exponent mapping),
  `contrast` (−4..4), `brightness` (−1..1), `saturation` (−1..5; −1 is greyscale,
  BT.709 weights), `hue_shift` (°, a rotation about the grey axis), `multiply` (an RGB
  colour) and `opacity` (%). Gamma first, then one affine matrix built on the CPU, then
  a clamp to 0..1 and opacity. Every default is neutral.
- `chroma_key`: `key_color_type` (green, blue, magenta or custom `key_color`),
  `similarity`, `smoothness` and `spill` on OBS's 1–1000 scale. The distance is in
  BT.709 limited-range CbCr, averaged over the 3×3 texels around each pixel as OBS's v2
  does; spill desaturates towards luma.
- `color_key`: `key_color`, `similarity`, `smoothness` (1–1000), by RGB distance.
- `luma_key`: `luma_min`, `luma_max` and a smoothing width for each (0..1). A zero
  width is a hard edge that keeps the limit itself, so the defaults keep black and white.
  Each key multiplies the input's alpha, so stacked keys only remove more.
- `sharpen`: an unsharp mask, `amount` (0..4) away from the mean of the
  `(2 radius + 1)²` box, `radius` 1..3 px. It works on premultiplied encoded colour and
  clamps colour to alpha, so a transparent edge stays clean. A radius of 1 is one pass
  of nine taps. A larger one is two, since each tap is decoded and encoded: the mean of
  each pixel's row of taps into a scratch layer (half floats, which hold it to well
  under an 8-bit step of the result), then a column of those.
- `rounded_corners`: `radius` (px, clamped to half the shorter side), `border_width`
  (px) and `border_color` (with alpha). A signed distance antialiases over one pixel;
  outside is transparent; the border sits inside the frame, drawn over the picture.
- `scroll`: `speed_x`, `speed_y` (px/s; positive moves right and down), `loop_x`,
  `loop_y`, `gap_x`, `gap_y`. The offset is clock seconds times speed, worked out in `f64` on the CPU and
  wrapped to the image, so it stays exact however long the clock runs (the shader's
  `f32` `frame.time` would drift). Sampling is bilinear by hand: a looping axis wraps
  across its seam; off, the area the picture leaves is transparent. `gap_x` and
  `gap_y` (whole px, default 0) put that many transparent pixels between repeats on a
  looping axis, so a ticker's last item doesn't run into its first: the offset wraps
  to the image plus the gap, and the shader reads transparent in the gap. A new speed
  jumps to where that speed puts the picture at the current time.
- `scanlines` (#1406): the CRT and monitor-screen look. `strength` (0..1, default
  0.35) is how far each line darkens, in linear light; `spacing` (1..64 px, default 3)
  the line period and `thickness` (0..1, default 0.5) the share of it the line takes,
  each output row darkened by how much of it the line covers. `speed` (px/s, either
  way) rolls the lines, the offset clock seconds times speed in `f64` wrapped to the
  spacing, as `scroll`'s is. `rgb_offset` (0..16 px) reads red that far left and blue
  that far right, a colour fringe, kept inside the pixel's coverage. `grain` (0..1)
  adds per-pixel noise seeded from the clock's step (60 a second), scaled by alpha,
  and `flicker` (0..1) dims the whole picture by up to half of it times a SplitMix64
  draw for the step, so two machines draw the same frame at the same time. All
  default to off but the lines. Coverage is kept. The UI offers it with presets
  (Monitor, CRT, Film grain).
- `hologram`: any picture (a camera, a screen capture, a page) as a projected hologram,
  for a card floating in a 3D scene or a flat overlay. The picture's luminance takes
  `color` (default `#5ad2ff`) by `tint` (0..1, default 0.85), keeping its luminance;
  `see_through` (0..1, default 0.5) fades its dark parts out by their straight luminance,
  and `brightness` (0..4, default 1.3) is a gain on its light. Over it: dark scanlines
  (`lines` 0..1, default 0.35, every `spacing` px, rolling at `speed` px/s, default 30,
  as `scanlines` rolls them), a band that sweeps down every `sweep_period` s (`sweep`),
  a glow `edge_width` px in from the edges (`edge`), `grain`, a red and blue `fringe`
  (px), a `flicker` (a low shimmer every step of 30 a second and, on about one step in
  sixteen, a deeper dip) and a `glitch` (on up to 30% of the steps of 12 a second, a
  band of rows shifts sideways). `reveal` (0..1, default 1) materialises it from
  `reveal_from` (`bottom`, `top` or `middle`): rows past the edge are empty, the rows
  just behind it are drawn at random, re-picked each step so the band sparkles while a
  reveal holds part-way, and a bright line marks it, fading out
  at either end so a finished reveal shows none. A Move between a keyframe at `reveal`
  0 and one at 1 (ADR-0127) projects it in and out. Every time-driven value is worked
  out on the CPU in `f64` from the clock, so two machines draw the same frame at the
  same time. Coverage is kept (a glitch band shifts it with the picture), and the light
  it adds stays inside it. One draw of the
  input's size, at most four texture reads a pixel. The UI offers it with presets
  (Transmission, Steady, Broken signal, Amber).
- `vignette`: `strength` (0..1, default 0.5), `radius` (0..1, default 0.5), `softness`
  (0..1, default 0.5), `color` (with alpha, default opaque black), `shape` (`frame`, the
  default, an ellipse that follows the frame's aspect, or `round`, a circle), `blend`
  (`normal`, the default, mixes towards the colour, a tint; `multiply` darkens by it)
  and `center_x`, `center_y` (0..1 of the frame, default 0.5). The distance from the
  centre is 0 there and 1 at the half-diagonal: in the frame's own UV for `frame`, in
  pixels for `round`. Inside `radius` the picture is untouched; over the next
  `softness` it fades in (a smoothstep; 0 is a hard edge) to `strength` times the
  colour's alpha, in linear light. The settings #1226 added default to what the kind
  drew before, so a saved vignette keeps its look and the kind stays at version 1
  (ADR-0025 › Versioning a kind). Coverage is kept, so a transparent pixel stays
  transparent. It frames whatever its chain runs on: a source's whole frame, an item's
  cropped box or a scene's composite (ADR-0065, #529).

- `border` (#1227): the full set of border tools in one kind, in a custom pass (its
  movement needs the clock). A rounded rectangle, the frame inset by the padding the
  chain gives the filter (`Pass::set_pad`, so on an item it is the box, ADR-0125):
  `corners` `same` with `radius`, or `each` with `radius_top_left`, `_top_right`,
  `_bottom_right` and `_bottom_left` (0 to 2000 px, held to half the shorter side), and
  `clip` (default on) cuts the picture to it, so a shadow or glow after it follows the
  rounded shape. An inner stroke, `width` (0 to 64 px, default 4) and `color`, runs
  inside the edge over the picture; an outer one, `outer_width` (0 to 64, default 0),
  `outer_color` and `outer_gap` (0 to 64), past it, so the kind declares a
  `max_outset_px` of 129. `style` is `solid`, `double` (two lines of a third of the
  width), `dashed` (`dash` 1 to 400 px, `gap`) or `dotted` (round dots the stroke's
  width across, `gap` apart), measured along the edge: each straight side by its
  length and each corner by its arc, clockwise from the top-left. `fill` is the
  `color`, or a `linear` (at `angle`) or `conic` gradient from `color` to `color2`, as
  a triangle wave so it loops without a seam. `speed` (−2000 to 2000 px/s) moves the
  dashes along the edge and the gradient round it once per perimeter; the distance is
  worked out in `f64` on the CPU and wrapped to the dash period and to one turn, so it
  stays exact. With `speed_unit` `beats` (default `px_s`), `lap_beats` (−64 to 64,
  default 4; 0 holds still) replaces it: the pattern goes once round the edge every
  that many beats of the song, the perimeter × `FilterClock::beat` ÷ `lap_beats`, so it
  stays on the beat and stops with the song
  ([ADR-0148](../../docs/adr/0148-a-borders-speed-in-beats.md)). On a source or scene chain the outer stroke past the frame is cut.
  `frame` (an image asset, `null` by default, #1294) draws the inner stroke from an
  image as a 9-slice frame instead of in its style and fill: the image's corners,
  `frame_slice` image px square (1 to 1024, default 16, held to half the image), fill
  the band's corners, `width` px square, and its middle runs along each side between
  them, stretched or, with `frame_edges` `tile`, repeated at the corners' scale; each
  slice samples only its own texels, held half a texel inside it (#1377). The
  band is `width` px in from the rectangle's sides, cut to the rounded shape. The image
  is the pass's aux image, handed over as an image mask's is (`Pass::set_reference`,
  the shared `assets::Reference`); until it is there, the stroke draws in its style.

Aspect ratio (V1a): `aspect_ratio` gives the frame a target shape before it is placed.
Settings: `ratio` (`16:9`, `9:16`, `4:3`, `1:1`, `21:9` or `custom`, with
`custom_width` and `custom_height` from 1 to 10000 shown only for `custom`), `mode`
(`crop`, the default, `pad` or `stretch`), `anchor` (`center`, an edge or a corner;
crop and pad only), `pad_color` (with alpha, default opaque black; pad only) and
`resampling` (`bilinear`, `bicubic`, the default, or `lanczos`; stretch only). Its
`output_size` is the rule the source's reported size follows: crop keeps one input
dimension and shrinks the other, pad keeps one and grows the other, and stretch keeps
the input's larger dimension as the output's larger one (1920x1080 stretched to 9:16 is
1080x1920). A derived dimension is rounded to the nearest pixel and never 0, and the
math saturates instead of overflowing, so a size past the adapter's limit fails as
`TooLarge` when the layer is made. Crop and pad copy input pixels 1:1 with an offset
(no scaling); only stretch resamples, as bilinear, Catmull-Rom bicubic (4x4 texel loads)
or Lanczos-3 (6x6 texel loads, each axis's weights worked out once per pixel), normalised and clamped to a valid premultiplied colour
(an SDR assumption: values above 1 are clipped).
The kernels are not widened for a downscale, so a large shrink along one axis can alias.

The multi-pass filters (V2), in `src/filter/multipass/`, and bloom beside them:

- `blur`: `radius` (0 to 100 px, default 8) and an area: `area` (`whole`, `inside` or
  `outside` a rectangle) with `area_x`, `area_y`, `area_width`, `area_height` (fractions
  of the frame). A separable gaussian (sigma radius / 3). Its cost is bounded for every
  radius: it runs at the smallest working scale of 1, 2, 4, 8 or 16 that keeps radius /
  scale at 8 or less, so a box downsample reads at most 64 texels a texel and each
  blur pass at most 17 (9 where it can read them in pairs, below). The bound is low for software rasterizers, which pay for every
  load: a radius of 12 runs at half scale, about a sixth of the loads at full scale
  (#1070). The weights are made once on the CPU, and on every adapter a premultiplied
  linear input (a layer, an upload) is read in pairs: one bilinear sample between two texels,
  placed by their weights, so a pass makes at most 9 reads. A transparent edge is read
  in pairs only where the whole span lies inside the input, since the sampler clamps;
  other inputs are read a texel at a time. On llvmpipe a radius of 8 costs about a
  third less (#1449). It uses three scratch layers. The frame's edges clamp, so they
  don't darken. The area's edge is hard (no feather), and the blur inside it still
  reads pixels just outside it.
- `pixelate`: `block_size` (1 to 256 px, default 16) and the same area. Blocks are
  aligned to the top-left and are the mean of their pixels: exact up to 8 px, partial
  edge blocks included, an 8 x 8 grid of samples above that.
- `drop_shadow`: `color` (with alpha, default `#000000b3`), `offset_x`, `offset_y`
  (-200 to 200 px, default 8) and `blur` (0 to 100 px, default 8). The input's alpha is
  blurred, tinted, moved and drawn under the input. There is no spread.
- `outline`: `width` (0 to 64 px, default 4), `color` and `position` (`outside` or
  `inside`). Each pixel's distance to the shape comes from its nearest seed
  (`multipass/jfa.rs`), found one of two ways by how far it must reach, here width + 1.
  Up to 17 px it is two passes that find it exactly: the nearest seed along each
  pixel's row, scanning outward and stopping at the first, then the closest of those
  over the rows above and below, stopping once the rows are farther than the best. A
  pass costs about the same whatever it reads until it reads a great deal (about half
  a millisecond at 1080p on a Radeon 780M), so two passes of a few loads beat a
  flood's several. Past 17 px it is a jump flood: steps of S, S/2, ..., 1 and one more
  step of 1, with S the power of two that reaches as far, the first reading the input
  and marking the seeds as it goes; at most 8 steps of 9 loads each, near-exact.
  Either way it takes two scratch layers. Coverage is antialiased over one pixel.
  An inside stroke treats the area past the frame as outside the shape.
- `glow`: `color`, `radius` (0 to 100 px, default 16) and `strength` (0 to 4, default
  1, which multiplies the glow's alpha before it is clamped, so values above 1 widen
  its bright core). Light around an alpha shape, under it, so it needs a transparent
  edge (a logo, text, a keyed camera, or an item's outset, **Bounds** below). It is an
  even width all round: outline's nearest seed, reaching the radius and a half pixel
  (so the default radius is scanned, and one above 16 flooded),
  gives each pixel its distance `e` past the shape's edge (to its nearest pixel at
  least half opaque, less the half pixel to that pixel's edge), and the glow there is
  `strength × that pixel's alpha × erfc(3e / (radius √2)) / 2`, clamped to 1, and
  nothing from the radius on. That is the light a straight edge blurred by the radius
  (sigma radius / 3) gives at `e`, so an edge looks as a blurred glow would, and a
  corner lights as far and as brightly and rounds off, where a blur gives a corner
  about half an edge's light (#1563). A thin stroke glows as brightly as a wide one;
  a shape less than half opaque has no edge and no glow. Radius 0 or strength 0 copies the input.
- `bloom`: `threshold` (0..1, default 0.7), `intensity` (0 to 4, default 1), `radius`
  (0 to 100 px, default 24) and `tint` (default white). The light that bright parts of
  any picture give off, an opaque camera included: a bright pass keeps what is above
  the threshold on the sRGB-encoded luma of the straight colour (a smoothstep over a
  0.1 knee each side), and nothing of a texel that isn't a finite number
  (`a_texel_that_isnt_finite_blooms_no_black_square`), the shared gaussian blurs it with transparent edges, and the
  composite adds it, tinted and times intensity, over the input in premultiplied
  linear light. The added light's coverage is its brightest channel, so past a shape it
  shows as light. The bright pass is drawn into the output layer, which the blur reads
  and the composite overwrites, so bloom takes only the blur's scratch layers.
  Intensity 0 copies the input.
- `video_delay`: `delay_ms` (0 to 5000, default 0, which passes the input through) and
  `max_memory_mb` (64 to 16384, default 1024). The pass keeps a ring of frame copies
  stamped with the clock and shows the newest one at or before now minus the delay, or
  the oldest one while the ring fills. The ring holds `min(300, memory / (w x h x 8))`
  frames, and never fewer than 2. To fit the delay into that many frames, it stores a
  frame only once delay / (capacity - 1) has passed since the last one. Past the cap
  the delay holds and the delayed picture's frame rate drops. Frames older than the one
  shown are reused. A new input size empties the ring, and so does a clock that goes
  backwards.

**Depth-aware kinds** (`src/filter/depth/`,
[ADR-0143](../../docs/adr/0143-scene-lights-and-depth-aware-scene-filters.md) decisions
5 and 6). A kind there reads a scene's view depth beside its input:
`VideoFilter::set_depth(Some(ViewDepth { image, focal_px, view, lights }))` hands it the
image `Compositor::render_view_depth` drew, the camera's focal length, and the rest of
the scene view ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
decision 1): the camera's `CameraView` and the scene's lights (`ViewDepth::new` gives
neither, for a kind that reads only the depth), and
`VideoFilter::reads_depth` (`video_filter_reads_depth(kind)`) says which kinds want one.
With none, or one of another size than the input, the kind passes its input through.
`ViewDepth::economy` says the GPU is short of time
([ADR-0245](../../docs/adr/0245-the-gpu-short-of-time-draws-3d-extras-cheaper-before-fewer-pixels.md)):
`ambient_occlusion` then takes quality Low's 8 samples and `volumetric_fog` marches as
quality Low does, whatever their settings ask (`economy_takes_quality_lows_samples`,
`economy_marches_at_quality_low`).
They are built by `VideoFilter::new` but listed by `depth_filter_descriptors()`, not
`video_filter_descriptors()`: the engine adds that list to its kinds because it draws the
view depth they read (`jstream-core`'s `kinds.rs`), and an engine that didn't would leave
it out; `filter::testing` reads both lists.
- `depth_fog`: `mode` (`exponential`, the default, or `linear`), `color` (with alpha,
  default `#c8ccd2ff`), `start_px` (default 0), `end_px` (default 4000), both 0 to
  `MAX_DRAWN_PX`, `density` (0 to 20 per 1000 px, default 0.5), `max` (0 to 1, default
  1) and `background` (default on). The shader reads the depth texel under each output
  pixel with `textureLoad`, turns `1 / w` back into `D = f / (1 / w)`, and takes the
  amount `(D − start) / (end − start)` (linear; a step at `start` when `end` is at or
  before it) or `1 − exp(−density (D − start) / 1000)`, clamped and capped at `max`, 0
  nearer than `start`, and `max` or 0 where the depth is empty, by `background`. It lays
  the premultiplied fog over the pixel source-over at that amount,
  `fog · a + pixel · (1 − fog.alpha · a)`, so a translucent fog colour never thins the
  picture.
- `ambient_occlusion` ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
  decision 5, `depth/occlusion.rs`): `radius_px` (1 to 2000, default 48), `strength`
  (0 to 2, default 1), `color` (default black) and `quality` (`low`, 8 samples a pixel,
  the default, or `high`, 16). Two draws. The first (`occlusion/sample.wgsl`) reads only
  the depth, and is drawn at half the picture's width and height, rounded up
  ([ADR-0192](../../docs/adr/0192-cheaper-sampling-in-3d-scenes.md)): each texel samples for one pixel of its block of two by two (`chosen`, one corner and
  the other on every other texel). It rebuilds that pixel's point `((px − c) D / f, D)` about the canvas
  centre, its normal from neighbours two pixels away (each side the one nearer in
  depth, so an edge doesn't bend it), and counts the hemisphere samples about the
  normal, rotated per texel by a 4 × 4 ordered pattern, that land behind a nearer
  depth by more than a small bias, faded where that occluder is far past the radius.
  The samples' points and the pattern's 16 rotations are made once on the CPU and
  handed in the uniform (`kernel`, `sample_uniforms`), so no pixel works out a sine and
  a cosine per sample.
  It writes the share and the pixel's `1 / w` into a scratch layer. The second
  (`occlusion/apply.wgsl`, through `Ctx::draw_program` for its three textures: the
  picture, the shares and the view depth) averages the share over the 4 × 4 texels
  around the pixel, keeping to those whose pixel is
  within 1% of the pixel's own distance (or a quarter of the radius), and lays
  `c · (1 − k) + color · c.alpha · k`, `k = share · strength` at most 1, so alpha is
  kept. Where nothing was drawn, where no texel near is as far, at no strength, and
  without a matching depth, it leaves its input.
- `depth_bloom` ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
  decision 8, `depth/bloom.rs`): `threshold` (0 to 4 of linear luma, default 0.8),
  `strength` (0 to 4, default 1), `radius_px` (0 to 100, default 24, its outset),
  `depth_px` (default 200), `far_px` (default 0, never) and `steady` (0 to 1, default
  0). A bright pass
  (`bloom/bright.wgsl`) keeps each 2 × 2 block's light above the threshold, over a knee
  of 0.1, into a half-size scratch layer, as Karis's average (each texel weighted
  1 / (1 + its luma), so an even area keeps its mean and a lone texel far brighter than
  the rest gives about one texel's worth, `a_lone_very_bright_texel_glows_softly`) of
  the texels that are finite numbers (one that isn't gives no light, rather than a
  NaN the blur spreads into a black square,
  `a_texel_that_isnt_finite_gives_no_black_square`), faded linearly to nothing at `far_px` by the
  view depth's distance there, and puts that texel's `1 / w` in its alpha, which nothing
  reads as coverage. Two separable passes (`bloom/blur.wgsl`) blur it there:
  a Gaussian of half the radius at that size over at most 16 taps a side, normalised by
  its full weight, each tap's weight falling to nothing as the pixel it glows onto is
  nearer than the tap by `depth_px` to twice that, so a glow stops at something in front
  of it; where either has nothing drawn it spreads as plain bloom's does. A tap is one
  load: its colour and, in its alpha, its distance, which each pass hands on, so the
  blur never reads the full-size view depth; its weights and whole-texel offsets are
  made once on the CPU (`kernel`). The glow is
  added over the picture, read bilinear, its coverage its brightest channel, as
  `bloom`'s is (`bloom/add.wgsl`). Without a view depth it blooms with no depth test and
  no fade (`a_glow_stops_at_something_in_front_of_it`). With `steady` above 0 the
  blurred glow first goes through `bloom/steady.wgsl` against the glow it showed the
  frame before (two half-size layers the pass keeps and swaps, dropped at `steady` 0 or
  a new size): where it grows it rises only `1 − 0.8 · steady` of the way, and where it
  falls it takes this frame's at once. A glow with no frame drawn in the 0.25 s before
  (its first, as a snapshot's is, or after a gap, or with the clock gone back) takes
  this frame's whole (`a_steady_glow_drawn_afresh_glows_in_full`). A glint lit for one frame then adds a fifth of
  its glow at `steady` 1, glow that stays builds to its full light (89% after 10 frames
  at 1), and nothing trails (`a_steady_glow_rises_slowly_and_falls_at_once`). On a
  Radeon at 1080p it halved the worst one-frame bloom flash from a model's sub-pixel
  glints, for about 0.2 ms; a glow that moves several pixels a frame blooms a few
  percent less.
- `floor_reflection` ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
  decision 4, `depth/reflection.rs`): `floor_y_px` (default 1080, the plane in the
  scene's space, y down), `strength` (0 to 1, default 0.5), `fade_px` (default 0, never)
  and `blur_px` (0 to 64, default 0). The engine reads the floor
  (`video_filter_reflection_floor`) and draws the scene mirrored in it into
  `ViewDepth::reflection` (`DepthReflection`: the picture and its view depth, through
  the mirrored camera made right-handed, so x runs the other way about the principal
  point, and the floor it used, which the filter mirrors in; its models are drawn with
  `ModelDraw::floor`, which `model.wgsl` cuts at in `fs` and `fs_depth` through the
  frame's `cut` plane, `golden_model_a_floor_cuts_what_is_below_it`). One draw
  (`reflection/floor.wgsl`, through `Ctx::draw_program` for its four textures) rebuilds
  each pixel's point from the view depth; one within a footprint of the floor (two
  pixels at its distance, or the half float's precision there) takes the mirrored
  picture at `(2 c.x − x, y)`, where the mirrored depth puts the reflected thing on the
  pixel's own ray, so its height above the floor: at or under the footprint (under the
  floor, or the floor itself) it shows nothing. It is laid source-over the picture at
  `strength`, faded linearly to nothing at `fade_px` above the floor, and over a disc of
  12 taps of radius `blur_px` when that is above 0. With `blur_px` 2 or more the engine
  draws the mirror at half the canvas each way (`video_filter_reflection_divisor`,
  [ADR-0310](../../docs/adr/0310-a-floor-mirror-is-drawn-single-sampled-and-only-when-the-floor-is-seen.md)):
  the filter takes any mirror no larger than its input whose picture and depth are one
  size, reads the mirror's texel under each picture position, and reads the mirror's
  depth with the mirror's own focal length, which is smaller in proportion to its
  height. The engine draws the mirror's shared pass only over the pixels the filter
  reads: the floor's part of the canvas widened by the blur and a texel
  (`video_filter_reflection_reach`), turned about `c.x`
  ([ADR-0314](../../docs/adr/0314-a-floor-mirror-is-drawn-only-over-the-floor.md)).
  Without the view or a reflection it
  copies its input (`the_floor_takes_the_reflection_of_what_is_above_it`).
- `screen_space_reflections`
  ([ADR-0170](../../docs/adr/0170-generic-reflections-and-3d-rendering-switches.md)
  decision 4, `depth/screen.rs`), which no chain lists: the engine puts it first in a
  reflective scene's chain (`SCREEN_REFLECTIONS_KIND`), so neither list has it
  (`screen_reflections_descriptor`). Its one setting is `steps` (16, 32 or 64,
  `jstream_protocol::SCREEN_SPACE_STEPS`, default 16; another count takes the one
  below). It reads `ViewDepth::surface` too (`DepthSurface`, which
  `video_filter_reads_surface(kind)` asks the engine for), the scene's surface buffer
  (see Design). It is two draws, each through `Ctx::draw_program`
  ([ADR-0189](../../docs/adr/0189-screen-space-reflections-march-at-half-size.md)).
  **The march** (`screen/trace.wgsl`, five textures) is drawn into a scratch layer half
  the picture's width and height, rounded up. Each texel stands for a block of two by
  two pixels and marches one of them (`chosen`): one corner of the block, the other
  corner on every other texel. It writes nothing unless that pixel's surface
  is marked replaceable, rougher than 0.6 is not, and nothing nearer covers it (the view
  depth there more than 0.2% nearer than the surface's own `1 / w`: a card in front).
  It rebuilds the pixel's point and view direction in the viewing frame from the
  surface's `1 / w`, reflects the view about the normal, and follows the ray across the
  screen from its point to as far again as the point is, cut at the frame's edges and
  short of the viewer's plane, in `steps` steps from a per-texel offset, `1 / w`
  running linearly along its image. The first step that is behind the view depth there
  by less than one and a half steps' depth is a hit, and five halvings refine it. It
  writes what the picture shows there, over a disc of 12 taps as wide as the ray
  travelled times the roughness squared (at most 32 px), its luma capped at 8, times
  `k`, premultiplied: `k` falls to 0 within 8% of the frame's shorter side of an edge,
  by half toward the hit's thickness, for rays turned toward the viewer, and from
  roughness 0.4 to 0.6. **The resolve** (`screen/resolve.wgsl`, those five textures and
  the march) is drawn at the picture's size. It leaves a pixel as it is by the march's
  own three tests. Any other takes the marched pixels of the four nearest blocks, each
  weighed by how near it is on screen (falling to nothing three pixels away on either
  axis), by how close its point lies to the pixel's own plane (nothing at 2% of the
  pixel's distance off it), and by the fourth power of the cosine between the normals;
  their weighted mean `m` replaces the environment's reflection the surface added,
  `c + m.rgb · brdf − m.a · reflected`. With no weight at all the pixel is left as it
  is. Without a view, a surface buffer or images of the input's size the pass copies
  its input (`a_floor_reflects_the_wall_behind_it`,
  `a_hit_replaces_the_environments_reflection`,
  `the_march_is_half_the_size_and_keeps_to_its_surface`).
- `volumetric_fog` ([ADR-0151](../../docs/adr/0151-the-rest-of-richer-3d-scenes.md)
  decision 6, `depth/volumetric.rs`): `color` (with alpha, default `#c8ccd2ff`),
  `density` (0 to 20 per 1000 px, default 0.5), `base_y_px` (default 1080) and
  `falloff_px` (default 400, 0 even), `start_px` (default 0) and `max_px` (default
  8000), `noise` (0 to 1, default 0.3) and `noise_scale_px` (default 300), `wind_x_px`,
  `wind_y_px` and `wind_z_px` (default 20, 0, 0 px a second), `scattering` (0 to 8,
  default 1) and `quality` (`low` 24, `medium` 48, the default, or `high` 96 steps;
  `low` and `medium` march a quarter of the pixels, `high` all of them). It
  needs the whole scene view: `ViewDepth::view`, the camera as seen on the canvas
  (`CameraView::position`, `axes` and `principal`), and `ViewDepth::lights`, packed
  into the shader as a `scene`-lit model's are (`SceneLighting`, the first 8 shading
  lights, in the model's viewing frame); without the view it copies its input. It also
  reads `ViewDepth::shadows` (`reads_shadows`), the first 2 lights' shadow maps, packed
  as a model's are (`shadow_view`). At `high` one draw (`volumetric/fog.wgsl` after
  `volumetric/march.wgsl`, drawn with the
  shader-source prelude through `Ctx::draw_program` for its five textures: the picture,
  the depth, two maps, the depth standing in for a missing map, and the noise lattice)
  marches each pixel's
  ray; at `low` and `medium` one draw (`volumetric/half.wgsl`, the depth standing in for
  the picture too) marches only the top-left pixel of each block of two by two, into a
  scratch layer of half the picture's size holding the scattered light and what is let
  through, and a second (`volumetric/apply.wgsl`) lays it over the picture, each pixel
  taking the four marched texels around it bilinearly, weighted again by how near their
  pixels' `1 / w` is to its own, so fog marched to a near model doesn't spread onto the
  sky beside it
  (`fog_marched_at_half_size_matches_every_pixel_marched_and_keeps_to_its_edges`: within
  3 code values of `high` for even fog, across an edge that cuts through blocks). A ray
  runs from `start_px` to its depth, or
  `max_px` where nothing was drawn, in equal steps of distance, each sampled at a point
  jittered per pixel and per frame (a seed from the clock's 60ths of a second). At each
  step the extinction is `density / 1000` per pixel of ray, halving every `falloff_px`
  above `base_y_px` and as dense below it, times `1 + noise (2n − 1)` for two octaves of
  value noise that repeat every 64 features, drifted by `wind · seconds` wrapped to
  that period in `f64` (`drift`). The noise's lattice (a hash at each integer point,
  `volumetric/lattice.wgsl`) is baked once, the first time the fog draws with noise for a
  compositor, into a 520 by 520 layer it keeps (`volumetric/bake.wgsl`: the 64 slices
  of z as tiles of 65 texels square, each texel holding the lattice at its slice and
  the next), and the march reads an octave with one linear read placed at the
  smoothstep's offset, blending the two slices itself (`volumetric/noise.wgsl`), where
  it hashed eight corners an octave before (#1869); it draws what that hash draws
  within a code value (`baked_noise_draws_what_hashed_noise_did`, against
  `volumetric/analytic.wgsl`, the tests' copy of the hash). On a Radeon 780M (Windows
  11, `benches/filters.rs` at 1080p) that took `medium` from 5.8 ms to 2.6 ms and
  `high` from 37 ms to 13 ms, `medium` with noise now within 0.9 ms of it without; on
  lavapipe, whose texture reads are dear, it is slower (138 ms to 173 ms). Its light is `color` plus `scattering` times each
  light reaching the point (range falloff and cone as a model's, no surface; a shadowed
  light only where one tap of its map has nothing nearer the light, by 0.2%, the
  steps' jitter softening the edge, so what stands in a beam cuts a shaft through it,
  `a_shadow_map_cuts_the_light_through_the_fog`; nothing in the march's loops may make FXC, the
  Direct3D 12 compiler, unroll them, or it refuses the shader: the maps' sizes are read
  once before the march, and the two maps are tried one by one, not in a loop; a light
  with both, a lone sun's near map first, reads the second where the first doesn't hold
  the point, `on_map`, ADR-0295), with a Henyey-Greenstein phase of `g = 0.4` against an even one. A ray skips, at every step, a light whose range it never
  comes within (`in_range`, kept as one bit a light, not an array, for FXC again,
  `a_light_with_a_range_lights_only_the_rays_that_come_near_it`), takes a directional
  light with no shadow map once, since every step gets the same from it
  (`a_directional_light_lights_every_step_alike`), and reads a shadow map only for
  light that would arrive. It lays the light scattered
  toward the camera over the picture times what the fog lets through, scaled by the
  colour's alpha, source-over as `depth_fog` is.

**Bounds.** Drop shadow, outline (outside), glow and bloom draw within their input's
frame, as [ADR-0065](../../docs/adr/0065-scene-chains-and-item-effects.md) §5 has it for
a source or scene chain: the output is the input's size, the input is drawn 1:1, and
the part of the effect past the frame's edge is cut. So they don't change the
source's reported size, and around an opaque frame a shadow, an outside stroke or a
glow is cut away whole; on a shape with transparent margins (a keyed camera, a logo)
they show inside them. A drop shadow still blurs the shape in a scratch frame grown
by the blur radius, so the blur fades out instead of stopping at the frame's edge. An effect that hangs outside a placement is an item effect, whose layer
grows by the chain's summed outsets at its settings (`video_filter_outset`) where the
first effect that draws past its input runs
([ADR-0125](../../docs/adr/0125-item-effects-layer-grows-where-it-is-needed.md)).
`VideoFilter::set_pad(px)` does it: `output_size` grows the input by `px` on every side
before the pass's own, and `apply_filter_into` first draws the input centred into a
scratch layer that size, transparent around it, then runs the pass over that. Each of
these kinds declares the
most it can draw past its input at any settings: drop shadow 300 (the largest offset
plus the largest blur), outline 65 (the widest stroke and its antialiased pixel), glow
and bloom 100 (the largest radius), and border 129 (its widest outer stroke after its
widest gap, and its antialiased pixel). So on an item the glow and shadow of an opaque
picture show around its box (#1226). That room costs layer memory and fill, so an
item's layer grows only by what its effects draw at their settings (ADR-0136): a
1920×1080 box with a drop shadow at its largest is a 2520×1680 layer, and at its
defaults a 1952×1112 one.

Assets and references (V3), in `filter/assets/`: `apply_lut`, `image_mask` and
`scene_mask`. Each reads one external image that the chain runtime hands over with
`VideoFilter::set_reference(Option<Arc<Image>>)` (a defaulted `Pass::set_reference`
underneath): render opens no files (R-RT-002), so `jstream-core`'s chain runtime
resolves the reference and decodes it, or for `scene_mask` hands over the scene's layer
as drawn this frame (`Image` is `Clone`, sharing its texture). A kind passes its input through unchanged until both its
reference setting is non-`null` and an image is set, and refuses an image from another
compositor. A reference's `FrameSync` is staged and handed back with the input's, once
per submit even when the reference is the input itself; a mask test passes one
imported frame as both and counts one stage.

- `apply_lut` (`lut`: asset, `cube` or `png`; `amount` 0 to 1, default 1). The table
  maps sRGB-encoded straight colour, the `.cube` convention: the shader unpremultiplies,
  encodes, looks up, mixes with the input by `amount` in encoded values, then decodes
  and premultiplies; alpha is kept. `Lut::parse_cube` is a pure-Rust `.cube` parser
  (`LUT_3D_SIZE` 2 to 64, `DOMAIN_MIN`/`DOMAIN_MAX` or `LUT_3D_INPUT_RANGE`, comments,
  `TITLE` and other keywords ignored; 1D tables, bad sizes, wrong row counts and bad
  numbers are a `LutError`). A domain other than 0 to 1 is resampled onto it, so input
  outside the domain clamps. `Lut::from_tiled_rgba8` reads the common PNG layout (a
  square of `k * k` tiles of `k² x k²`, 512x512 for 64 points, blue choosing the tile)
  from decoded RGBA8. `lut_image(compositor, lut)` makes the reference image: the blue
  slices as near-square 2D tiles (512x512 for 64 points, so no adapter limit is near),
  stored `Rgba16Float` through a one-function data upload in `image.rs`, values clamped to
  0 to 1. It is an upload made straight through the compositor's image maker, with no
  draw, layer or submit (#369). The shader recovers the size from the image's dimensions and does the
  trilinear lookup as two bilinear taps in adjacent slices at texel centres; an image
  that is not such a layout passes the input through. `Lut` (with `parse_cube`,
  `from_tiled_rgba8` and `size`), `LutError` and `lut_image` are public, for the chain
  runtime to load a table and make its image.
- `image_mask` (`image`: asset, png/jpg/jpeg/webp/gif, what `jstream-sources` decodes; `mode` alpha or luma;
  `invert`) and `scene_mask` (`scene`: scene reference, its composited layer; `mode`
  alpha, luma or clip; `invert`). The mask is stretched over the frame and scales the
  premultiplied input: by its alpha, by BT.709 luma of its sRGB-encoded colour times its
  alpha (`#808080` keeps about half), or for `clip` by 1 where the scene's alpha is at
  least one half and 0 elsewhere (a hard clip that ignores translucency). `invert` uses
  one minus the coverage. OBS's colour blend modes for image masks are not offered.

<a id="testing"></a>
## Testing
<!-- @section
covers = ["crates/jstream-render/src/tests.rs"]
depends_on = ["docs/RULES.md#R-TEST-003", "docs/RULES.md#R-TEST-004", "docs/RULES.md#testing"]
-->

CI has no GPU ([R-TEST-004](../../docs/RULES.md#R-TEST-004)). The
[testing table](../../docs/RULES.md#testing) already names the two software adapters:
Linux lavapipe for a render smoke, Windows WARP as the golden-frame reference.
`cargo xtask golden` does not exist, and
[R-TEST-003](../../docs/RULES.md#R-TEST-003) says files under `tests/golden/` change
only through that command on WARP. This cut therefore does **not** add golden PNGs.
It renders offscreen and checks pixels in the crate tests, with a tolerance, so the
same tests run on lavapipe and on WARP. They open the compositor hardware first, so a
machine with a GPU runs them there (what the Windows hardware runs check); CI has no
GPU and gets the software adapter.

**Filters.** `filter::testing` runs one filter over a small uploaded image and reads
the result back through a 1:1 scene on a transparent canvas, so each kind's golden
test is a pixel or grid check like the ones below. A two-pass copy covers the harness
itself, including a half-transparent texel round-tripping, and copies a premultiplied
browser-page import through unchanged (read as premultiplied linear, it would brighten).
`tests/kinds.rs` snapshots every built-in video filter kind's descriptor
(`schema/kinds.snap`, an `insta` snapshot, as `jstream-sources` does for source kinds),
so a change to a filter's settings is reviewed like an API diff (ADR-0025, #369).
`INSTA_UPDATE=always cargo test -p jstream-render --test kinds` rewrites it.
Depth fog (`filter/depth/fog/tests.rs`, ADR-0143) maps its settings, passes through
with no depth or one of another size, and over a 4x1 depth of known distances is half
at the middle of a linear range, full past it and at an empty background, capped by
`max`, exponential as `1 − exp(−density · distance / 1000)`, and over a transparent
pixel its own colour at its own opacity; half-alpha white fog over opaque black stays
opaque at half the white, and fog at alpha 0 changes nothing. End to end over `render_view_depth` through
the framing camera: the nearest of three cards wins whatever their order, with a card
a focal length back seen half as far from the middle; a card at 0.4 opacity or hidden
writes no depth and one at 0.6 does; a scene with no camera writes nothing; and a
cube's own front face, through `draw_model_depth`, is nearer than the card behind it,
and the same when its layer carries that depth and the cube isn't drawn there
(`golden_view_depth_takes_the_depth_a_models_layer_carries`). A depth layer is one
channel and takes only the depth draws, which a colour layer refuses
(`a_depth_layer_takes_only_depth_draws`).

**Why tolerance instead of a smoke-only Linux run.** Flat, opaque, channel-pure sRGB
colours (0 and 1) round-trip through the linear FP16 target exactly, and a 1:1
axis-aligned quad samples texel centres under a linear filter, so interior pixels
match across rasterizers. A small tolerance (a few codes) covers the sRGB encode of a
partial-alpha blend, where implementations round differently. Sampling stays off the
quad edge. That is a pixel check on both CI operating systems, which is stronger than
a Linux run that only proves the frame compiled, and it does not freeze a WARP image
the golden tooling cannot update.

**Geometry goldens.** The ADR-0022 placements are checked as small text grids rather
than images: the scene is sampled every 4 pixels, each sample classified as black,
red, green, blue, white, or `?`, and the grid compared with one written in the test.
Every box edge and every band edge in the test images sits more than a texel away
from a sample, so the grid is the same on lavapipe and on WARP, and a reviewer reads
the expected layout in the diff. These are not R-TEST-003's golden PNGs under
`tests/golden/`, which wait for `cargo xtask golden`. The grids cover `fit`
(letterboxed), `fill` (clipped to the box, the middle of the image showing), `stretch`
rotated 90° about the box centre, crop before fitting, a legacy item beside them, and
a non-axis-aligned box turning about its centre. A flip grid draws a four-quadrant
image unflipped, with `flip_h`, `flip_v` and both, flipped then turned 90° (the mirror
is in the box's own frame), and a flipped `fill`; another checks that a legacy
negative scale and the geometry `from_legacy` makes of it draw the same grid.

**Blend modes** (`tests/blend.rs`,
[ADR-0082](../../docs/adr/0082-blend-modes-drawn.md)). Every mode, over an opaque, a
translucent and a transparent background, from opaque, faded and translucent sources,
against a CPU reference of the W3C composite in premultiplied linear light (sRGB-encoded
for overlay, difference and exclusion), within 2 sRGB 8-bit steps; and backdrop items in
a row seeing the ones before, clipped at the canvas edge, drawn into a layer after the
backdrop grew larger, and a 3D item reading the backdrop across its edge fringe.

**Model goldens** (`model/tests.rs`, ADR-0107). Built-in shapes drawn into a layer and
placed with `Placement::Layer` on a 160×100 canvas, checked pixel by pixel: a cube with
an unlit colour per face shows only its front, on the box, in a 2D scene; turned 30° it
shows the near side where the shared placement puts it and none of its back or far side;
seen from above through a camera its front and top hide its back and bottom, the front's
centre where `Solid::place` puts it; mirrored it still shows its front; a plane's texture
reads upright; the studio key light makes a sphere brighter at its upper left; a blended
material is half see-through; a floor running under the camera is clipped by the near
plane; a model's layer sorts with a card by the model's depth, whatever the stacking
order; a normal map tilted up its texture lights the same, toward the key light, when
the placement mirrors the model, and seen from behind (a double-sided plane turned 180°)
lights as the front of the opposite tilt, while an unmapped plane's back lights as its
front; a model draws into layers of three sizes in a row (the
depth target follows the layer); and a primitive past the adapter's buffer limit is
refused with `RenderError::Invalid`. Scene lights (ADR-0143), each through the framing
camera: a point light to the right lights a sphere's right side and leaves its left
black, and no light at all leaves it black; a red light tints it red; a point light past
its range lights nothing and inside it is dimmer than one that never fades; a spot
light with a 20° cone lights the middle of a plane and not a point 60 px off it, a
directional light lights the whole plane, and one aimed away lights none of it; two
ambient lights of 1 light a sphere as one of 2 does; a ninth light stays off behind
eight at intensity 0, while eight ambient lights take no slot from it; a light with a
non-finite position, intensity or range lights nothing; and without a
camera, or unlit, lights change nothing.

**3D goldens** (`tests/three_d.rs`). Spike S5's scenarios at a quarter of its size, on a
240×136 canvas from a 64² checkerboard with a texel grid (512² for C), against a CPU
reference that averages 8×8 (16×16 for C and D) point samples per pixel, each mapped
back with `unplace` and sampled bilinearly from level 0, clamped to the crop as the
chain is. The tests assert a mean and a
p99 error per channel in sRGB 8-bit steps. On lavapipe:

| Scenario | Pixels | Limit (mean) | Measured | Without the feature |
|---|---|---|---|---|
| A, an item turned 50° with perspective | interior | 3 | 1.1 | 67 drawn affinely (`w = 1`) |
| B, tilted toward the viewer, a corner behind it | all | 2 | 0.24 | 78 affinely |
| C, a floor tilted 75°, minified | interior | 8 | 6.2 | 18 with trilinear mips alone, 29 with one level |
| D, a small rotated and turned item | edge | 6 | 3.2 | 53 with a hard edge, 13 affinely |
| D cropped, a smaller D cropped just past a texel ring | edge | 5 | 2.8 | 6.6 with the chain built from the whole source, 8.2 without the UV clamp either |
| E, two items turned through each other | all | 2 | 0.53 | 15 affinely |

**2D minification goldens** (`tests/minified.rs`, #1217). The same reference and
pattern (512²) for flat items drawn small, as a camera or test card inset in a box: a
box at 400, 256, 160, 90 and 40 px wide (half as tall), straight and rotated 20°, has
a mean of at most 10 and a p99 of at most 50 over its interior (measured 3.6 to 9.9
and 11 to 45; with one level they were 19 to 62 and 98 to 134), and one at 1 / 1.2 of
its size at most 4 and 40 (measured 3.1 and 26; with one level 5.5 and 46). A third
test checks which chain an item gets: none at or near its size, a full one when one
axis is squeezed, one starting two levels down, built once while the upload is
unchanged, at a quarter of its size, and one starting `MAX_SKIP` down far smaller. A
fourth draws sources whose levels have odd sizes (600² and 1080²) at 1 / 14 and 1 / 20:
at most 5 and 20, measured 2.7 to 3.5 and 10 to 13 (13 to 17 and 50 to 72 when each
level was one linear tap). With `set_compact_textures` on
([ADR-0270](../../docs/adr/0270-frame-textures-are-held-compact.md)), the 256 and 90 px
rotated boxes and C's floor keep the full chains' limits, and measured the same (8.45 and
40.1, 8.47 and 29.1, 6.21 and 28.7); a chain is made again in the other format when the
setting changes (`golden_compact_chains_are_as_close_as_full_ones`).
`compact_textures_take_half_the_memory` reads the device's allocator report (`allocated`
in `tests.rs`, where the backend gives one): a 1920 × 1080 upload placed in 3D took
15.8 MiB and its chain 21.1 MiB full, 7.9 and 10.6 MiB compact.

Three more run the same comparison through a scene camera
([ADR-0094](../../docs/adr/0094-scene-cameras.md)), the reference mapping each sample
back with `unplace_seen`:

| Camera test | Pixels | Limit (mean, p99) | Measured |
|---|---|---|---|
| the framing camera: two flat items, one rotated 20°, against the 2D reference, and fewer than 40 interior pixels off the 2D draw | interior | the 2D draw's own + 1.5, + 25 (at least 3, 40) | 2.31, 21.1 (the 2D draw 3.47, 41.8; Metal 3.46, 41.8) |
| an off-axis set, a back wall and a floor through a 50° camera, 16² samples | interior | 6, 40 | 3.57, 29.2 |
| the same set | all | 6, 60 | 0.57, 14.3 |

The set's floor is minified toward the horizon as in C, so its limit is C's kind. A
third checks the draw order: a far item stacked above a near one is drawn under it
with `depth_sort` on, and over it with it off. Four check depth of field
([ADR-0108](../../docs/adr/0108-camera-depth-of-field.md)) against the same draw without
it, measured in linear light: an item on the focus plane is within 2 code values of
it everywhere, and one blurred by 8 px keeps its mean (77.5 both, on lavapipe) while its
pattern's spread falls from 23.8 to 1.1 (limit: half) and its edge widens from 1 px to
12 (limit: 7 to 20); and of two items, the one 600 px away blurs (spread 15.9 to 4.4,
limit 0.6 times) while the one on the focus plane keeps its spread within 1. A plane
tilted 60° and focused at its near end blurs along itself: its far band's spread falls
from 25.3 to 9.1 (limit: half) and its near band's from 23.3 to 20.0 (limit: 0.8 times).
Blurred hard by 64 px, a white plane's far edge falls off with no hard cut: beside the
background its brightest pixel is 0.025 of the plane's light (limit 0.1, 0.912 sharp),
where with each vertex pushed by its own blur, or the blur past the edge uncapped, it is
cut at about 0.18.

The p99 limit is 40 throughout the S5 table. C's pattern is much finer than the spike's (one-texel
rings every 16 texels), which is why its mean is higher than the spike's 1.16. Further
tests check:
- that an upload's chain is rebuilt after `rewrite_rgba8`;
- that a layer's is rebuilt after `render_into` draws into it and not on a second draw
  while it is unchanged, and built once for two items and two calls;
- that `apply_filter_into` marks the layer it draws into changed each time;
- that a cached import drawn by two calls in a frame is rebuilt once per new frame;
- that an import's is rebuilt for a new frame from the cache, one under the same hold
  with a later time included, but not for the same frame again;
- that a 3D item's region is its crop's texels exactly at 1920×1080, where a crop edge
  doesn't survive a round trip through its `f32` texture coordinate;
- that two crops of one source get a chain each;
- that a cropped floor minified onto coarse levels shows nothing of a red border just
  past its crop (red 160 with the chain built from the whole source);
- that a slightly tilted item of a 128² image placed as 64² and cropped in those pixels
  samples its crop's texels: each half of the crop where it belongs and nothing past it
  (`Region::in_texels` at its call site; fails with the crop read as texels, the extent
  and texels swapped, or the UV remap divided by the extent).

Accepted means drawable (protocol 0.34's `check_drawable`): over 3D geometries from a
fixed seed, every input spread from 0.1 to f32's limit, and the same boxes with neutral
3D, each one `check_drawable` accepts gives a `place::shape` or nothing, never an error,
for 64×36, 8192×1, 1×8192, 16384×1 and 1×16384 sources, with and without a crop
(`every_drawable_geometry_gives_a_shape`); a neutral box too large for `f32` gives
nothing (`a_huge_neutral_box_draws_nothing`, #1046). A frame of the most extreme of the
3D ones renders on 8192×1, 1×8192 and 64×36 sources
(`a_frame_of_the_most_extreme_accepted_3d_items_renders`); it and the sweep fail with
the input bound removed.

**What is checked.** Background only; an opaque rect over a background (position and
stacking); crop; an image placed at an extent of half its pixels (its size and its crop
count in the extent, ADR-0073); integer scale; 90° rotation about the top-left; opacity over an
opaque background (the linear blend, then the sRGB encode); a fully cropped item and
a hidden item draw nothing; readback size and row packing; a `FrameSync` hold is
staged once per submit, and not staged when the item is hidden or when a readback
too large for a buffer refuses the render; on a platform context it is staged with the
context's `SubmitLock` held, which is free again after the submit. Nested scenes
(`render_image`), three pixel tests and an ownership check: an image placed in
another scene lands where its scene put the item and is transparent elsewhere, and
survives a later `render`; a half-opaque item stays exact in linear light; images
nest twice with scaling at each level; another compositor refuses the image. Layers
and the cache: a layer redrawn with `render_into` keeps its texture and shows only
the newest composite; `render_into` refuses a layer the scene places, a wrong size
and a non-layer; `rewrite_rgba8` keeps the texture and changes the pixels and refuses
a layer; the cache reuses a texture per key, rewrites it for a new version and
replaces it for a new size; an unused entry is handed back only after the frame fence
(not while its frame is still being built); the cache counts its textures' bytes, in all and by kind
of key, until they are handed back (`the_cache_counts_the_bytes_its_textures_take`). The allocator's allocations sum by label, largest first, with the rest as `other` (`allocations_sum_by_label_largest_first_with_the_rest_as_other`). Alpha edges: a 2x1
opaque-red-then-transparent upload drawn half a pixel off and at scale 2 keeps red
at 255 where it is partly covered (straight filtering gave 187 on lavapipe); an
imported sRGB texture is read as straight alpha, and a premultiplied `Unorm` import
of half-transparent red over white keeps full red and lets half the white through in
linear light (each refused in the other's format). An opaque import of
half-transparent red draws full red over black, faded only by the item's opacity, and
an identity filter over it keeps it opaque; the cache reuses an opaque import and
replaces it with a straight one of the same texture. An image from another compositor on
the same device is refused. GPU frames through the cache: a frame drawn from an
import is staged once, and once the frame ends nothing but the frame holds its
`FrameSync`; a second texture under the key is a second import, the first texture
coming round again reuses its import and stages again, a frame of a new size retires
both old imports after the fence, an upload under the key replaces the import, and a
straight import under a key that held a premultiplied one replaces it
(the staged submit's `PRESENT` transition runs on the software adapter here). Uploads
held at their drawn size (#1139): a conversion into a smaller texture holds the CPU's
mean of the texels under each, within two half steps, and a rewrite of it does too;
through `upload_drawn`, a 512² frame is whole on its first frame, a quarter each way
once drawn at an eighth, the same texture while drawn a little larger and when a new
version refills it, whole again once drawn large, a quarter again once drawn small, and
whole once placed in 3D, and a new key starts at its planned need; a still drawn small
every tick and large every other tick stays whole when planned for both (and changes
size without the plan), and a key held small given a whole upload of a frame the held
size is made again, not refilled; through `upload_frame_drawn`, a 512² NV12 frame is
whole on its first frame, a quarter each way once drawn at an eighth, refilled in place
by a new frame and showing its colour, whole again once drawn large, at its planned need
for a new key, made whole again by `upload_frame`, and always whole on a cache that
doesn't allow it; without
`draw_uploads_small`, or under 256 × 256 texels, it stays whole. A lost
device: after `destroy` (what wgpu reports a driver reset through too) `lost` says
`destroyed`; a device destroyed while the copier reads 4K frames from it frees nothing
under the copy, and hands each frame back at most once and every buffer back
(`readback.rs`); a render fails, an NV12 bind returns `Uncaptured`
(`convert/tests.rs`), and an upload and a layer return without a panic (wgpu hands back invalid handles, which only a later `render` reports); an uncaptured
validation error before any loss fails the next render as `Uncaptured`, and the
render after it draws; a compositor keeping its own errors gets its own as its
call's `Uncaptured`, while the other compositor on the context gets neither its
errors nor loses its own to it. Without
an adapter, unit tests still cover the binary16 encode
(every value an upload can produce, within half an ulp), the premultiply order and
the compositor identity.

**One device at a time.** Each pixel test opens its own compositor and keeps the
process lock in that same value until the value is dropped. The device field is
declared first, so it drops while the lock is held. WARP (Microsoft Basic Render
Driver) access-violates when several Dx12 devices are created and destroyed together.
The tests still all run; they do not share one device.

**Skipping.** `Compositor::open` returns `NoAdapter` when nothing can be created. The
test helper writes one line to stderr and returns, so a laptop without lavapipe or
WARP skips cleanly. When `CI` is set, the same miss panics: the workflow is
responsible for the software adapter, and a silent skip would make `test` green
without rendering.

**CI install (Linux `test` job only).** `mesa-vulkan-drivers` and `libvulkan1`, and
`VK_DRIVER_FILES` pointed at lavapipe's ICD so the job cannot pick another driver.
wgpu loads `libvulkan` at runtime; no new native crate and no `lint-deps` allowlist
change ([R-DEP-002](../../docs/RULES.md#R-DEP-002)). Windows already has WARP through
DX12; that job needs no package. macOS has no software adapter, so the pixel tests
use Metal if the runner has it. If it does not, they do not skip: GitHub sets `CI`,
so the missing adapter panics and the job fails. The `macos` job is
`continue-on-error` and not required, so that failure does not block a merge.
Editing the workflow is a governance change because `.github/**` is protected; it
adds a package so tests can render, and it does not weaken a check.

**NV12** (`convert/tests.rs`) is checked against a CPU reference
(`convert/reference.rs`): the same formulas in `f64`, written separately from the
shader. Every Y, Cb and Cr byte is within one code of it, for a pattern of primaries,
greys, gradients and partial alpha at a width that is not a multiple of four, in both
ranges, and for a compositor output with an item at 0.75 opacity. Black, white and
50% grey land on their codes in both ranges with neutral chroma, transparent white
encodes as black, and a single red column shows up in the two blocks whose `[1 2 1]`
taps reach it, which centre-sited chroma would not do. Odd sizes, a size mismatch,
BT.601 and a non-sRGB source are refused. `submit` stages its frame once, with the
compositor's `SubmitLock` held and free again after the submit, and leaves the
conversion in the planes, with a plane texture standing in for the platform's
target. A two-plane frame (`GpuFrame::planar`) converts through
`Nv12Target::gpu_frame` and `submit` to the same bytes as the planes path, with its one
hold staged once, and `plane_textures` refuses planes of the wrong format, size or
usage; a one-texture `R8Unorm` frame is not an NV12 target, and frame equality covers
both planes. The native path (plane views of an `NV12`
texture, compared with the planes path) runs where the adapter has
`TEXTURE_FORMAT_NV12`. It skips on lavapipe, which offers the feature but writes its
plane-1 render into plane 0's memory (the Y plane's first rows came back holding the
CbCr values), so the native path is checked on WARP if WARP has the feature, and on
real hardware.

**Benchmarks** (`benches/composite.rs` and `benches/filters.rs`, criterion, [R-RT-005](../../docs/RULES.md#R-RT-005)).
`filters.rs` prices each filter kind alone: one `apply_filter_into` at 1080p and a wait
for the queue, for every built-in kind at its defaults over an opaque picture and over
a mostly transparent frame of a few shapes (`filter_1080p/<kind>/opaque` and `/shape`),
for the settings that cost more than a default (`<kind>:<setting>`: the widest blur,
shadow, glow and outline, an outline of 12 px, the largest sharpen, a Lanczos stretch), and for each
depth-aware kind over a scene of 16 cards whose view depth is already drawn
(`scene_filter_1080p/<kind>`, with `volumetric_fog:8_lights` giving the fog eight scene
lights). `composite.rs`:
A 1920x1080 frame of 1, 4 and 16 rotated 1280x720 items at 0.8 opacity, with readback
(`composite_1080p_readback`) and without, waiting for the queue (`composite_1080p_submit`),
4 of the items drawn `normal`, `multiply` and `overlay` (`composite_1080p_blend`, which
prices a fixed-function mode's second draw and a backdrop mode's copy and pass), and
the same items as cards in a 3D scene, turned, at their own depths and seen
through an off-axis camera, their mips rebuilt each frame as a live source's are
(`composite_1080p_camera`), one sphere and one cube drawn into a 1080p layer and placed,
and the sphere lit by a spot light that casts shadows with its 2048² map drawn each frame
(`model_1080p`, `sphere_shadowed`, ADR-0151), a scene's view depth and `depth_fog` over the 3D scene's composite for
4 and 16 cards, the scene itself drawn outside the loop (`depth_fog_1080p_camera`,
ADR-0143), the same with `ambient_occlusion` at its defaults
(`ambient_occlusion_1080p_camera`, ADR-0151), the same with `volumetric_fog` at its
defaults and the camera's view (`volumetric_fog_1080p_camera`), the same with
`depth_bloom` at its defaults (`depth_bloom_1080p_camera`), and
refilling a 1080p upload in place (`rewrite_rgba8_1080p`). On lavapipe on Linux (llvmpipe, LLVM
20.1.2, 4 cores of a 2.3 GHz Xeon) the 3D scene took 16, 44 and 143 ms for 1, 4 and 16
items against 9.6, 17 and 58 ms for the 2D submit, either model 22 ms (the shadowed
sphere 24 ms, its map and lit draw without the placing), and depth with
fog 31 and 48 ms for 4 and 16 cards, depth with ambient occlusion 47 and 67 ms, and
with volumetric fog 151 and 163 ms, its 48 steps a marched pixel dominating on a CPU
rasterizer (criterion's `--quick`; 541 and 545 ms when every pixel marched). The filters alone, on lavapipe on Linux (llvmpipe,
LLVM 20.1.2, 4 cores of a 2.1 GHz Xeon), where a copy of a 1080p frame takes 7 ms:
`ambient_occlusion` 49 ms, `depth_bloom` 73 ms, `depth_fog` 16 ms, `volumetric_fog`
0.60 s, and 1.1 s with eight lights, six of them with a range
(`scene_filter_1080p`). Marching a quarter of the pixels at `low` and `medium` cut
`volumetric_fog` there, measured on one 2.3 GHz machine before and after, from 468 to
136 ms at `medium`, 244 to 78 ms at `low` and 842 to 220 ms with eight lights. Run them with
`cargo bench -p jstream-render --bench composite` and `--bench filters`, which take the GPU when there is
one; the `bench` workflow records them on lavapipe on every push to `main` ([R-GIT-003](../../docs/RULES.md#R-GIT-003)). A
software adapter's numbers are CPU rasterisation: they track regressions in what the
compositor submits, and say nothing about GPU frame time. **Not measured:** the NV12
pass, and frame time on
a hardware GPU.

<a id="open-questions"></a>
## Open questions
<!-- @section
-->

- **3D.** The compositor draws ADR-0050 decisions 1, 2, 4, 5 and 6. Open: whether
  rotated 2D items should get edge coverage too, which changes their goldens.
- **Small sources.** A 2D item drawn small samples a chain built from its whole crop
  every frame its source changes, so a 1080p camera in a small box costs a chain of up
  to an eighth of its size each way and its rebuild, which reads every source texel once. An upload only items draw is held at the size they draw it
  (`ResourceCache::upload_drawn`, and `upload_frame_drawn` for a capture's CPU frame,
  #1139), so its chain is small too; an import (a capture on the GPU path, a page) is
  not, beyond `MAX_SKIP` levels. One crop can now hold a chain at
  each of the four starting levels, as many as an image keeps (`MAX_CHAINS`), so several
  crops of one image drawn small at once, or a zoom through 2×, 4× and 8×, can push each
  other's chains out and build them again.
- **Encode target.** ARCH step 4 writes NV12/P010 straight into a shared texture and
  ends the submit in `PRESENT`. The NV12 pass samples this RGBA output into either the
  platform `encode_target`'s plane views or `Nv12Planes`, which is the CI path, and
  `submit` ends its submit in `PRESENT`. Open: P010, and whether an adapter that rejects planar render
  targets copies `Nv12Planes` into the shared texture through hal or uses a D3D11
  video processor (ARCH's fallback).
- **Capture formats.** Windows capture's GPU frames (`WgcCapture::on_gpu`) are
  `Bgra8UnormSrgb`, which `import_opaque` takes as is, so they need no conversion pass;
  their alpha, which a driver or HDR mode can leave below 1, is read as 1. A
  browser page's frames are premultiplied `Bgra8Unorm`, which `import_premultiplied`
  takes as is.
- **Opacity and blend ownership** was left open by ADR-0022 (decision-register D2).
  The snapshot puts opacity on the item because that is what ARCH's data model and
  the compositor consequences of
  [ADR-0023](../../docs/adr/0023-placements-references-and-clones.md) describe. Blend
  modes are on the item too ([ADR-0082](../../docs/adr/0082-blend-modes-drawn.md)).
- **Background.** The clear colour is a field of the snapshot: `jstream-core` passes
  each scene's background ([ADR-0089](../../docs/adr/0089-scene-options-and-nested-audio.md)
  §4) as the clear of its pass. `Color::from_rgba8` reads the protocol's RGBA8,
  `Color::over_black` is what a mix shows of one with alpha, and `Color::mix` the fade
  between two during a transition, both blended premultiplied in the `Blending` space
  they are given, as the composite pass blends (ADR-0126): encoded values for `srgb`,
  linear light for `linear`.
- **Golden files.** When `cargo xtask golden` exists, WARP renders under
  `tests/golden/` should freeze the cases these tolerance checks and geometry grids
  cover. Until then they are the pixel oracle on both software adapters.
- **Render thread.** Per-frame work is bounded for a caller that reuses `Image`s, but
  the thread, the snapshot swap and the panic boundary
  ([R-RT-006](../../docs/RULES.md#R-RT-006)) belong to `jstream-core`.
- **Output stability.** Callers that need the sRGB texture after the next `render`
  must copy it. Whether `render` should copy into a caller-supplied texture (the
  encode target, a preview) is open; the first engine wiring can decide.
