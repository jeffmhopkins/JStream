//! The program mix as the render thread and `video.snapshot` draw it, and
//! `video.snapshot` itself.
//!
//! [`plan`] copies what the program scene needs out of the collection into an immutable
//! [`Shot`], under the collection lock, and schedules its passes; the engine publishes it
//! as the render snapshot ([`crate::runtime::RenderHub`]). [`compose`] draws a shot with
//! a [`ResourceCache`], so a frame that shows what the last one showed allocates no
//! texture: the render thread calls it every tick, the snapshot thread for every
//! `video.snapshot`.
//!
//! The snapshot compositor lives on its own thread, `jstream-snapshot`, which opens it,
//! renders, reads back and encodes the PNG. The call's future completes when that thread
//! answers, so the GPU wait and the encode never block the caller's executor thread
//! or other sessions. This is control-plane work, not the render thread (R-RT-002).
//!
//! # Snapshots
//!
//! `video.snapshot` returns the program mix as a PNG (see `jstream-protocol`): the
//! program scene, read under the collection lock when the shot is copied, so a snapshot
//! after a `scene.switch` shows the new scene, or the transition onto it at the snapshot's
//! time. An empty collection is an opaque black canvas.
//!
//! The canvas is the collection's (`State::canvas`, default 1920×1080, changed by
//! `canvas.set_size`), copied into the shot with the items, so every scene of a snapshot,
//! nested ones included, is composited at that size; the PNG is that canvas scaled to fit
//! 1280. Each item is drawn in its stored placement form: a geometry by the shared formula,
//!       a legacy transform evaluated against the frame's size. Hidden items are skipped
//!       (but a show scene item still fading out, *The show scene*). A source with no
//!       stored frame is skipped, not drawn as a placeholder. Each item is drawn at its
//!       `opacity`, multiplied into its premultiplied colour in linear light, so a nested
//!       scene's layer fades as one image; during a transition each track's sampled opacity
//!       runs between its items' own. Each item is drawn with its blend mode, in the
//!       collection's blending space, which each shot carries and sets on the compositor
//!       before it draws; a transition's track takes its endpoint's, and a pair whose ends
//!       differ switches halfway. A nested scene's items blend with its own layer, so a
//!       transition flattens a nested scene into its items only when it and they are all
//!       `normal`.
//!
//! **Priming.** When a collection is opened, when the engine gets its backends, and when
//! `studio.set_rendering` changes a switch (one turned on draws with pipelines no scene
//! needed before: a shadow map's, a screen-space reflection's), every scene of it is
//! planned alone, as a frame sheet of that scene plans it (reaching no source), and queued
//! to the snapshot thread (`SnapshotWorker::prime`), which draws each once, at most 256
//! pixels on its longer side, with no captures and no readback, and throws the picture
//! away. A snapshot or a frame sheet queued behind scenes to prime is drawn before them, so
//! a preview waits for no more than the scene being primed. The draw makes the pipelines
//! the scene draws with, and every compositor on the engine's context shares them
//! (see `jstream-render`), so the program stage compiles no shader on its first frame of
//! a scene it never showed: on Direct3D 12 a 3D scene's shaders take seconds, which was a
//! stall at the output's start or at the switch. A scene with a camera also has what a 3D
//! scene alone draws with made (`Compositor::warm_3d`, after setting the samples its models
//! draw with, so their multisampled pipelines are made too, and whether its textures are
//! compact, so the sky bake's pipeline is the one it will use), whether or not anything in
//! it draws yet. A primed draw has images and filters of its own, dropped after it, so it
//! leaves the snapshots' cache and GPU memory as they were. It runs only with a GPU context
//! to share (`SharedGpu::lends`, and the snapshot thread skips the job when the context
//! won't open, so nothing is drawn on a software device of its own); a scene that fails to
//! draw is logged at `debug`. A rendering change reaches the program stage only after the
//! program scene was primed with it (see *Program scene*), so its next frame finds that
//! scene's new pipelines made; the other scenes are primed after. A program frame that
//! waited for a pipeline is logged at `info` ("a program frame stalled on pipeline
//! compiles", with how many it made and waited for, the time that took and the frame's, and
//! the first 8 by label, each made or waited for and how long it took), from
//! `jstream_render::pipeline_waits_on_this_thread` and
//! `jstream_render::take_pipeline_stalls_on_this_thread`, which is how a stall the priming
//! missed shows. A batch, undo or redo that makes a scene or gives one new items or effects
//! (`scene.create`, `scene.create_variant`, `item.add`, `item.set_effects`) primes that
//! scene once the call's lock is released (`State::take_primes`), unless it is on program,
//! whose stage draws it anyway, or warm, whose own prime draws it again
//! (`SnapshotWorker::prime_scene_then`, see *Program scene*)
//! (`a_scene_given_new_items_is_primed_and_the_program_is_not`). A queued job's answer (a
//! `Then`) runs once the queue's lock is let go, so it may take the collection lock. Such a
//! prime takes the place of one of the same scene still queued, so a scene built up over
//! many batches is drawn about once (`a_scenes_newer_prime_replaces_the_one_waiting`).
//! Without a context to share they wait for the first call that has one. A source's
//! settings or filters changing (`source.set_settings`, or a `filter.*` edit on a source's
//! chain) marks every scene with an item of that source, and a filter edit on a scene's,
//! item's or keyframe's chain marks that scene (`State::prime_scenes_showing`,
//! `a_scene_whose_source_or_filters_change_is_primed`); the master's and an output's chains
//! mark none, as no scene draws them; as for a batch's new items, the program scene and a
//! warm one are left out. A settings patch (`source.set_settings`, `filter.set_settings`)
//! marks a scene at most once a second (`SETTINGS_PRIME_EVERY`), so a slider dragged, or a
//! control a source stores every few hundred milliseconds, draws it about once a second
//! rather than once a patch. A scene a patch skipped is marked once its second is up, on
//! the stats tick (`State::mark_settings_due`, `prime_settings_due`), so a drag's last
//! value is drawn ahead too, unless a mark meanwhile drew it
//! (`a_skipped_settings_patch_is_primed_when_its_second_is_up`); a filter added, removed,
//! turned on or off or moved always marks it. Not primed: a scene that only nests a scene
//! showing such a source, which is compiled where it is first drawn (its preview, while it
//! is edited); a source's filters while the source has no frame; and each compositor's own
//! uploads and bakes (a still's texture, a sky seed's cube maps, a model's buffers), which
//! the stage still makes when it first draws the scene, a model's on its `jstream-models`
//! thread unless a warm scene already keeps it uploaded (below).
//!
//! **Nested scenes.** A `scene` source shows its scene composited at the canvas size, then
//! placed like any image. The shot is scheduled inside out: each nested scene is one pass
//! into its own layer (`Compositor::render_into`), which stays on the GPU as premultiplied
//! linear `Rgba16Float` (no sRGB round trip, no readback) and is kept for the next frame
//! while the program still nests it. Each pass clears to its scene's background (a keyframe
//! scene's is its parent's, and a group has none), so a nested scene without one is
//! transparent where it draws nothing and the scene under it shows through; the program
//! scene's pass clears to its background over opaque black (`Color::over_black`). While a
//! transition runs, its tracks are drawn over the two scenes' backgrounds mixed by the time
//! since it started (`Transitioning::background`). Both blend in the project's blending
//! space, as the composite does. A scene placed more than once at the same depth is
//! composited once. Depth is bounded: the program scene is depth 0, and a scene source more
//! than 8 levels below it draws nothing (logged at `debug`). A scene with a scene filter is
//! composited once per frame at depth 0 wherever it shows, so the count restarts below it,
//! and a scene a `scene_mask` reads restarts it at 1. It is one limit,
//! `snapshot::MAX_NESTING`, for the render thread and `video.snapshot` alike, and ARCH ›
//! Data model states it for clients. Width is not bounded: each distinct `(scene, depth)`
//! keeps its own FP16 layer, so a program with *k* distinct nested scene sources holds *k*
//! such textures. Each is the canvas's size, except a 2D scene's that only items (other
//! scenes', an item's effects box) and a transition's tracks place, whether a mix or the
//! chains draw it, and that no video chain or model reflection reads as texels
//! (`Shot::reads_texels`; a model's texture records what it needs as an item does), which
//! the program stage and the preview hold at the size those items draw it, down to a
//! sixteenth of the canvas each way and up, placed at the canvas's size: its items are laid
//! out on the canvas and scaled onto the layer (`snapshot::drawn_small`, `layer_need`,
//! `scale_items`). A nested 2D scene with a `resolution` of its own has a layer of exactly
//! that size wherever it is drawn below the program, read as texels or not, placed at the
//! canvas's size with its items scaled onto it the same way, unless it draws a view depth,
//! reflection, surface buffer or shadow maps, or places a layer drawn in the canvas's
//! pixels (a 3D scene's are below); it is never drawn straight into the scene that places
//! it nor passed through as its one picture (`Shot::resolutions`, `snapshot::pinned`). One
//! with a `size` of its own is pinned the same way, with that many pixels unless its
//! resolution says otherwise, and its layer stands for the box of that size centred on the
//! canvas: `layout_of` gives the box and its top-left, which `scale_items` moves the items
//! by before scaling them (`Shot::sizes`). A nested 3D scene with either option, drawn this
//! frame only nested (not the program, a mix's scene, the show scene or a running
//! transition's end), is seen on pixels of its own (`Shot::seen`, `see_nested`,
//! `OwnPixels`): its resolution or size, reshaped to its box's shape with as many pixels
//! when the resolution has another, which its pass (its composite too, for its chain), view
//! depth, sky, ground, floor mirror, surface buffer and its models' own layers have
//! (`Shot::seen_size`, `Shot::seen_canvas`; `see_nested` gives its model items' boxes those
//! pixels). Its items stay where they are in its space and are not scaled; its camera is
//! framed on its box by `Lens` in `moved_camera` (the field of view's half-angle tangent
//! times the box's height over the canvas's, the blur in its pixels), and `unlensed`
//! reports the scene's own camera. Such a scene that only shows one capture, or one picture
//! over no background, covering its canvas this frame (to a hundredth of a pixel, unturned
//! or turned a half turn) has no layer at all: its key holds that picture's image, placed
//! at the canvas's size (`passes_through`, `share_pass`, `ResourceCache::share`). A flipped
//! or turned-over one is placed mirrored by the items that show it (`fills_canvas`,
//! `Chains::mirrored`, `mirror_layer`), and is drawn into a layer while a transition, a box
//! or a model shows it. The graph already rejects cycles at every edit that adds nesting;
//! if a copied shot had one, the scene source that closes it draws nothing. A group that
//! shares its 3D scene's space is the exception: it has no pass or layer, and its children
//! are drawn in the scene's own pass, each placed through the group item's pose (*Contents:
//! live sources and snapshots*). Its nesting counts toward the same limit, and a deeper one
//! draws flat.
//!
//! **The show scene.** The internal show scene (`State::show_scene`, set by
//! `Engine::set_show_scene`, see ARCH › Data model) is planned with the program mix when it
//! shows anything (`Shot::show`, its passes scheduled like a mix's), and drawn wherever the
//! program mix is (`Shot::show_of`): every output, with or without an output stage, and the
//! program monitor, but not a `scene` mix or a scene's own preview. The program root, its
//! scene's pass or a running transition's tracks, is drawn into the canvas-sized
//! `GpuKey::UnderShow` layer, which is placed over the canvas under the show scene's own
//! items; the scenes they nest are passes beside program's (one that program nests at the
//! same depth is drawn once), and its background is never drawn. Its items count as drawn
//! items like any pass's (`Shot::drawn_passes`): their `shown` clock, their motion's
//! redraws, their sources reached as program reaches them (so a `timer` on it counts on
//! through a program switch and starts again when the show scene shows it again), and the
//! sizes their sources are decoded and captured at. A show scene with no item shown is not
//! planned at all, so a frame without overlays is drawn exactly as before, and one with
//! overlays costs one more canvas-sized composite. Its nesting counts from it, as a program
//! scene's does. An item of it fading on its own (`snapshot::plan_program` takes the
//! studio's fades) carries its `ShowFade` on its layer (`Layer::fading`), and one going is
//! still planned until its fade ends; the plan wakes at each fade's end. The render thread
//! samples the fade over the pose the layer has at rest (its live values, motion and groups
//! applied, `faded`): a box appears or disappears as a transition's unpaired item does
//! (`Track::Appear` or `Track::Disappear`, so `scale` and `slide` move it), and a legacy or
//! model placement only fades. Program's own transition never sees these fades, so an
//! overlay's fade and a program cut or fade run at once. A show scene drawn through a scene
//! chain draws its chain's output, which no item fade reaches.
//!
//! **Sky backdrops.** A 3D scene whose first environment light has `backdrop` on has its
//! sky drawn before each of its colour passes, through the camera that pass's items are
//! seen through, into a canvas-sized `GpuKey::Sky` layer (`draw_sky`), which `under_sky`
//! puts under its items, flat and seen through no camera, only in the cache frame that drew
//! it. A sky drawn at full opacity (its item's opacity times its fade) gets a packed layer,
//! half the memory, where the device can draw one and the `compact_textures` switch is on,
//! and one under full opacity (or with the switch off) a plain layer, which keeps its alpha
//! and full precision. The compositor leaves the layer as it is when it still holds the sky
//! asked for (the same values, a camera looking the same way), so a scene whose camera and
//! sky hold still pays for its sky once, not once a frame. When the sky's layers are all
//! that lies under a sharing scene's models (no other camera-less item, a transparent
//! background, no depth of field) and they are the scene layer's size, `render_models`
//! doesn't composite them: the shared pass draws them itself after its opaque models'
//! depth, where none covers a sample (`Compositor::draw_shared_models_under_sky`), which
//! saves compositing the sky into the layer and copying it into a multisampled pass's
//! samples. Without depth of field, `render_models` hands the pass its cards too
//! (`Compositor::draw_shared_models_with_cards`, with or without that sky), which draws
//! them between its transparent primitives by distance, so a card behind glass is under it;
//! under depth of field they are composited after the blurred models as before.
//! `Chains::skies` keeps one `SkyState` per scene family (`sky_family`, the parent of a
//! keyframe scene, so every view of a scene shows one sky, warp and arrival), and
//! `Chains::skies_drawn` the frames that drew each drawn scene's sky and leaving-sky
//! layers, which it places only in those frames. A sky state holds the warp it streams at
//! now, which moves toward the setting, as its item's motion modifiers drive it
//! (`sourced::environment`), at its ramp's pace (dropping while it is above it, which zooms
//! the deep sky back in), and how far its stars have travelled, advanced once a frame by
//! the warp's mean rate times the media time since the last (a step back or of over a
//! second jumps to the setting and moves nothing; a step of no time, a held clock, keeps
//! the warp as it is). With its warp aimed ahead it also keeps the rotation that lays the
//! sky out around the scene's straight ahead, taken as a warp starts and adjusted while at
//! warp to hold the travel within its limit (`warp_aim.rs` holds the rotations), and the
//! sky it cross-fades from for half a second after a warp starts, which `draw_sky_of`
//! draws, still, into a `GpuKey::SkyLeaving` layer that `sky_layers` puts under the
//! `GpuKey::Sky` one (`a_warp_aimed_ahead_cross_fades_the_backdrop_to_straight_ahead`).
//! With arrival pictures, planning puts the frames of the visible items of the light's
//! `sky_pictures` scene in the shot (`Shot::sky_pictures`, by the light's source), one
//! arrival each, or one of up to four pictures for an item showing a nested scene
//! (`SkyPart`s: each with how much its item's width scales `sky_picture_deg`,
//! `picture_scale`, and its turn and tilt from the first, which `part_direction` places),
//! and the state keeps the arrival shown and where it is pinned (`Arrival`): none while the
//! deep sky is gone at warp (`deep_shown`), and another, at random, picked once as it
//! starts to show again with the warp still, dropping or lower than the step before (so a
//! warp that follows a channel down fades it in too;
//! `a_backdrop_arrives_at_another_picture_after_each_warp`,
//! `a_warp_followed_down_picks_its_arrival_as_the_sky_shows`); a warp aimed ahead keeps it
//! where it is seen, turned into the sky it lays out (`Arrival::relaid`), so it fades as
//! the warp builds. Going into warp it is gone by 0.05, as the stars start to move, and
//! dropping out it comes back with the deep sky (`picture_shown`, passed as each picture's
//! opacity over the deep sky's fade, `picture_opacity`,
//! `an_arrival_picture_is_gone_as_the_stars_start_to_move`), or, with the light's
//! `sky_picture_reveal` at once, in full early in the drop and drawn without that fade
//! (`SkyPicture::with_deep`, `an_arrival_picture_revealed_at_once_is_there_early_in_the_drop`); `draw_sky_of` passes its
//! pictures to the backdrop, the upload loop takes the average colour of the shown
//! arrival's last picture once per version (`note_picture_mean`, kept in
//! `Chains::picture_means`, and kept while another mix or monitored scene draws without it,
//! so the program never asks a let-go still for its pixels again on every frame; only past
//! 32 kept does a draw drop those it doesn't show), and `light_scene` and a probe's capture
//! add a directional light from that picture in that colour (`arrival_light`,
//! `an_arrival_picture_shows_ahead_and_lights_the_scene`,
//! `an_arrival_of_a_planet_and_its_sun_lights_from_the_sun`; the arrival test's keyframe of
//! the scene keeps the one sky state and its arrival, which lights the view too). Its
//! stars, star brightness, nebula, galaxy band and colours are drawn as those modifiers
//! drive them too. Its view depth, shadow maps and floor reflection leave it out. While a
//! transition runs, `draw_transition_skies` draws each end's sky through that end's camera,
//! the shown scene's fading in, and `fill_tracks` puts them under the tracks.
//!
//! **Grounds.** A 3D scene whose first environment light has a `ground_plane` has its
//! ground drawn each frame by `draw_ground`, right after its sky and through the same
//! camera, into a canvas-sized `GpuKey::Ground` layer that `sky_layers` puts over the sky
//! layers, so `under_sky` places it under every item. `draw_ground_of` lights it with
//! `light_scene`, which draws the scene's shadow maps first if no model has this frame, so
//! the models after it read the same maps, and hands the lights back to `Chains`; it passes
//! the environment light's sky, its item's opacity, the media time (which only water moves
//! by) and whether the light is a backdrop, which the ground hazes into. A ground whose
//! surface mirrors (water, studio, grid) with a `reflection` above 0 first has its scene's
//! pass drawn mirrored in its plane by `draw_reflection`, the `floor_reflection` drawing,
//! into the scene's `GpuKey::Reflection` at the canvas size and with the frame's
//! anti-aliasing, and reads it; `Chains::ground_mirrors` records the frame and plane, so a
//! `floor_reflection` mirroring in the same plane that frame reuses it rather than drawing
//! it again (`a_glossy_ground_mirrors_the_items_above_it`). While a transition runs, its
//! tracks composite the scene, which has no pass then: `draw_track_reflection` mirrors the
//! tracks instead, each through its own camera mirrored, so the ground keeps its
//! reflection through a Move (`a_glossy_ground_mirrors_through_a_move`); only a pass's
//! mirror goes into `Chains::ground_mirrors`. A scene whose chain reads its
//! view depth gets the ground there too: `draw_view_depth`, through the scene's own camera
//! and in a frame that drew the ground, ends with `draw_ground_depth`, so fog, ambient
//! occlusion and `floor_reflection` see it (`depth_fog_sees_the_ground`); a camera's depth
//! of field blurs the ground's layer itself, in the compositor. `Chains::grounds_drawn`
//! holds the frame that last drew each scene's ground, which is placed only in that frame.
//! During a transition `draw_transition_skies` draws each end's ground through its camera
//! too: the one it leaves stays whole under one the shown scene has too, and fades out
//! otherwise (`a_ground_draws_below_the_horizon_and_under_the_items`,
//! `no_ground_draws_nothing_new`).
//!
//! **The render snapshot.** `snapshot::plan` copies the program scene, the scene each
//! `scene` video mix shows, the scenes they reach, the frames they place and the passes
//! that draw them (`schedule`, made once here, once per root scene) into an immutable
//! `Shot`. The program scene is the one `scene.switch` put on program (*Program scene*), or
//! the transition running onto it, whose tracks the shot holds in place of the program's
//! pass. A `program` or `preview` mix draws the program's passes, or the transition while
//! one runs (no mix draws studio mode's preview scene yet), and so does a mix the shot
//! doesn't have, such as one deleted while an output still renders it. The mixes' scenes
//! are planned after the transition, so a scene a Move inside a group left out of the shot
//! (`Shot::keep_read`) is planned again in full, with its chain and its items' boxes, for a
//! mix that shows it. The engine re-plans after every applied batch, undo and redo, a
//! `scene.switch` that moves program, a transition's end, every `set_source_frame`, a
//! collection file's load, a live source's build and a live source's next frame (see *Live
//! sources*), under the collection lock, and `RenderHub::publish` stores it through
//! `arc-swap` as the next render generation only when it draws something new (the canvas,
//! the scenes, their placements, the scene each mix shows, the frames' versions or the
//! transition differ). So a batch that changes nothing on program or any mix, or a frame
//! for a source no such scene shows, publishes nothing. Each stored frame carries a
//! version, so a cache re-uploads it only when it changed. `video.snapshot` reads `rev`,
//! the published snapshot, the live values and the media clock's time together under the
//! lock and hands them to the snapshot thread, which draws a running transition at that
//! time.
//!
//! `snapshot::compose` draws one mix of a `Shot`, with the live values over it, for the
//! render, snapshot and preview threads through a `jstream-render` `ResourceCache` keyed by
//! `GpuKey`: a source's upload (or the import of a `browser` page's texture, see *Live
//! sources*), each capture's (an upload of a CPU frame, or an import of the platform's
//! texture, `ResourceCache::import_opaque`; a capture is opaque on both paths, its alpha
//! read as 255, but for a `spout` source whose `alpha` is `straight` or `premultiplied`,
//! whose texture is imported with that alpha; a premultiplied one's capture starts with
//! `CaptureOptions::premultiplied`, so its texture is the `Unorm` format
//! `import_premultiplied` takes), a nested scene's layer at its depth, and the mix's scene
//! at the canvas size. An unchanged frame is not uploaded again, and each nested scene is
//! redrawn into the layer it had (`render_into`), so a steady frame allocates no texture. A
//! source's frame that no video chain reads and no model stands on (`Shot::drawn_only`),
//! stored or taken from its frame slot, goes through `ResourceCache::upload_drawn`: the
//! program stage's and the preview's caches (`draw_uploads_small`) hold it at the size its
//! items draw it, never under what `Shot::scales` plans for it over every mix (so a mix
//! that isn't due on a tick, and only claims its layers, doesn't let it shrink), and its
//! first upload at that plan, so a 1080p still in a small box keeps a small texture. A
//! capture's CPU frame is held the same way (`ResourceCache::upload_frame_drawn`) when
//! `Shot::capture_need` gives its planned need: how much its placements enlarge it over
//! every mix and every item whose effects draw it. It gives none, and the frame is uploaded
//! whole, when a video chain reads the capture or a model shows or reflects it. So a 1080p
//! webcam shown as a small picture is converted straight into the texels it is drawn with.
//! The snapshot thread's cache draws every upload whole. A still image's frame
//! (`Pixels::Still`, from a source whose `Source::still` is `Some`) is uploaded through
//! `upload_if_needed` and `upload_drawn_if_needed`, which read its pixels only when the
//! cache has to upload: `still::ShownStill` holds them while a draw may need them, and the
//! `jstream-stills` thread lets go of them once the program stage's cache says it has what
//! it needs, so a shown still costs its texture and no decoded copy. That cache keeps the
//! still's upload while no mix draws it, for as long as the still is shown
//! (`ResourceCache::keep_while` on `ShownStill::alive`, which turns false when the source
//! is deleted or rebuilt), so a cut back to it draws it at once. A program-stage draw that
//! needs the pixels again (a larger placement, a program stage opened again) finds none,
//! asks for them, and draws the texture it has (or nothing, with none, which it logs once
//! per shown still) until the thread has decoded the file again
//! (`jstream_sources::Still::frame`, logged at info). So that a cut to a warm scene never
//! draws its stills as nothing, the engine also publishes the still each warm scene's
//! source shows (`LiveSources::warm_stills`, the same frame a plan of the scene draws,
//! showing one no plan showed yet), and after each tick's draws the program stage uploads
//! whole each one its cache holds no texture of, at most two a tick, asking for the pixels
//! when they are gone, and keeps it as it keeps a drawn still's upload
//! (`snapshot::keep_warm_stills`;
//! `a_warm_still_draws_on_the_first_program_frame_after_the_cut`). The show scene is never
//! warm: the stills its shown items draw are uploaded with the program's, and one an item
//! shows for the first time since the program stage opened can still come some frames late,
//! as on a scene that isn't warm; the render thread only reads atomics and unparks the
//! thread, never decodes, and never frees the pixels, which the thread does once no draw
//! reads them (R-RT-002, R-RT-003). The decode takes the still's own decode lock, never the
//! one `frame_if_held` takes, so a plan never waits for it. The snapshot thread's and the
//! preview streams' compositors read the pixels themselves, decoding the file again when no
//! one holds them (`ShownStill::read`). A file that fails to decode again (or now has
//! another size) is logged once and tried again every 5 s; the still keeps drawing what its
//! cache holds. On a render tick, a mix that isn't due claims its layers without drawing
//! (`snapshot::claim_layers`), so mixes at different rates keep theirs between the ticks
//! they draw on. Images no frame references are retired and freed after the GPU has
//! finished with them. The mix's scene is drawn at the canvas: straight to the output when
//! that is the canvas size (`video.snapshot`, and the program at the program stage's size,
//! which is the canvas the stage opened with), else into a layer that a last pass fits
//! inside the output, centred, with black bars where the aspect ratios differ, never
//! stretched (the render thread draws at each mix's encoder size). A transition replaces
//! the program scene's pass in every mix that shows the program: `compose` samples each
//! track at the frame's time and draws the sampled items over opaque black, bottom first,
//! the nested scenes they show composited first. Without a scene to draw, the primary
//! display's capture is scaled to fill the canvas, which is fitted the same way, or the
//! output is black. A 3D scene's camera may move on its own, and a 2D scene with a
//! `follow_pointer` effect draws through the framing camera so it can: its pass, and a
//! transition's ends, carry the family's `CameraMoves` (worked out once a plan for each
//! scene, and shared by every model and lit card drawn through its camera), which `compose`
//! applies to the camera as it draws (a follow camera's springs in that compositor's
//! `Chains`, stepped once per frame time, then the camera's motion, whose `midi` and `data`
//! modifiers read the shot's bindings), with the zoom steps from the live values. Such a
//! shot changes with time, so it redraws each frame. Each compositor keeps its own springs.
//! The preview thread draws with the captures, so its follow camera follows the pointer
//! apart from the render thread, from rest. The snapshot thread now draws with captures of
//! its own (*Snapshots* below), so it gets the pointer too; its springs are its
//! compositor's own, stepped only as it draws, so `video.snapshot` and a frame sheet can
//! show a follow camera short of where the program's has moved, starting from rest, aimed
//! at the box's centre, on the first picture.
//!
//! **The output stage**. Planning the program stage's shot (not a preview's) copies the
//! master stage's video chain into `Shot::stages` once for the program and once for each
//! video mix, keyed `ChainOwner::Master(mix)` over `GpuKey::Mixed(mix)`, and each output's
//! own chain, keyed `ChainOwner::Output(id)`, over the master chain's output for the mix it
//! shows (`snapshot::shown_mix`: its mix if the collection has it, else the program, as its
//! encoder session is keyed; a virtual camera, drawn as the program at the canvas size, is
//! always planned over the program, whatever mix it names), or over the mix itself when the
//! master chain is empty. The render thread draws each output's frame with
//! `View::output(mix, owner)`, `owner` being the output whose session is its own. When the
//! frame's mix has a master chain or its owner a chain of its own, `compose` draws the mix
//! at the canvas size into `GpuKey::Mixed` instead of straight to the output, runs the
//! master chain over it, then the owner's, and fits the last output inside the output's
//! frame, centred, with black bars. `Chains::stage` records what the cache's frame has
//! drawn, so a mix that two outputs draw at different sizes is composited and its master
//! chain run once per tick, as asks, and each output chain runs once. A failed stage chain
//! draws a black frame: the unfiltered mix never leaves in its place. A frame without
//! either chain draws as before, with no extra layer. The editing canvas, previews and
//! `video.snapshot` draw with `View::default`, before the master stage, and so does the
//! program stage's render thread for a monitored scene (`View::monitored`, which only marks
//! it drawn by that thread). The stage's chains count toward `Shot::changes_with_time`, and
//! `Chains::begin` keeps their filters with the shot's other chains, so a stateful kind
//! sees each frame of its mix in order. Their filters hold no scene, source or bus
//! reference (the graph refuses one), so none reads a scene, but one may read a file: the
//! asset sync below lists the master's and outputs' video filters with the rest, and
//! `plan_stages` hands each its asset, so a LUT grades the program or one output.
//!
//! A filter that reads an asset (`apply_lut`'s `lut`, a `.cube` file or a tiled PNG, and
//! `image_mask`'s `image`, whose first frame is the mask, and `border`'s `frame`, the image
//! of its 9-slice frame) gets it through the live sources (`filter_assets.rs`). Each sync
//! lists the assets the collection's video filters name, a source's, a scene's, an item's,
//! the master stage's or an output's, enabled or not, so enabling one needs no load. The
//! `jstream-sources` thread reads and decodes each new one, as it builds sources, and an
//! asset no filter names any more is let go. A plan hands each chain filter the asset it
//! names, numbered by its load, and each compositor makes the filter's reference image from
//! it once: the LUT's tile layout (`jstream_render::lut_image`) or the mask or frame
//! uploaded as straight sRGB. A reference kind keeps no state between frames, so a new load
//! makes the filter again with the new image, and the old filter, which holds the old
//! image, is retired through the cache. A file that can't be read or decoded is logged and
//! its filter passes its input through until the setting changes. Its reason is kept on the
//! asset (`LoadError::message`: the file, what is wrong and, for a LUT, that a LUT filter
//! reads a 3D `.cube` text file or a tiled PNG table), and `LiveSources::asset_states`
//! lists every asset as loading, loaded or failed: the engine answers `filter.assets` from
//! it and sends `filter.assets_changed` when it changes (`State::sync_filter_assets`, run
//! after every plan and after a failed load, which changes no plan). Moving the collection
//! file reloads every `collection` asset.
//!
//! A `scene_mask` reads its `scene` as drawn this frame. Planning collects that scene like
//! a nested one, and `Shot` holds the order a frame runs its chains in (`schedule_chains`):
//! each chain after the passes of the scenes it reads, and each such pass after the chains
//! of the sources it places and the scenes it nests, so a chain that masks with a scene of
//! filtered sources sees them filtered this frame. The scene is drawn at depth 1, as a
//! nested scene, into its own layer (`GpuKey::reference`, at the canvas size), and those
//! passes run once per frame with the chains, before any mix draws; `claim_layers` keeps
//! their layers too. That layer is the one a mix nesting the same scene at depth 1 draws
//! into, so a mix pass whose layer the chains already drew this frame reads it as it is
//! instead of drawing it again (`Chains::reuse`): a group shown both as itself and through
//! a `scene` source's chain, as a reflection is, costs one pass. The filter holds a clone
//! of the layer and is made again only when the layer is remade, the old one retired
//! through the cache. A scene pass that fails (its layer can't be made, or the draw fails)
//! fails the frame, as a failed nested pass does, and the chains after it don't run that
//! tick. The graph refuses a cycle through a filter's scene reference. Were one there, the
//! chain that closes it would find no layer on its first frame and draw nothing, logged
//! once, and would read the frame before after that. A `display`, `window` or `webcam`
//! source with no stored frame shows what the pipeline captures for it on the render
//! thread, and nothing in `video.snapshot`, which has no capture; a stored frame wins. The
//! `Shot` lists what the passes of the program, or the tracks of a running transition, and
//! of every mix capture (`Shot::captures`, a `jstream-sources` `CaptureSpec` each: a
//! display or window by its capture-backend target ID, or the primary display; a video
//! device by its ID, or the first one listed), with the source it is for and its
//! `show_cursor` setting (`snapshot::CaptureKey`). Each display or window source has a
//! capture of its own, whichever mixes show it, so a backend that keeps a grant per source
//! (the ScreenCast portal's restore token, `Capture::start_with` with
//! `CaptureOptions::for_source`) keeps each source's apart. The cost: two sources showing
//! the same monitor or window run two captures of it, each with its own stream, mailbox and
//! upload or import; one source shown by several mixes still runs one. A video device opens
//! once, so sources with the same `device` share one capture, whose key names no source.
//! The primary display that fills an output with no scene belongs to no source and has a
//! capture of its own. A window source with no window chosen shows nothing. The capture is
//! part of what the shot draws, so a new target publishes a new snapshot.
//!
//! # Keyframe scenes, groups and cameras in a plan
//!
//! **Warm readiness** (`warm_ready.rs`): `WarmReady`, whether each warm scene is ready (its
//! sources settled and, on a shared GPU context, drawn ahead with what it draws now), for
//! `studio.get`'s `warm` and `studio.warm_changed` (see Program scene). A keyframe scene
//! draws its parent's items at their effective values (`State::shown_items`), effects
//! included where it overrides them, so it follows every edit to the parent; so does what
//! the scene reaches for audio (`activity.rs`). A group in its tree whose children it
//! overrides is planned as a view of the group through the keyframe, with its own layer,
//! chains and boxes, under an internal scene ID (`view_id`, a control character, the
//! group's length and both IDs; a collection scene with that ID wins) and drawn at
//! `State::items_through`; a group it doesn't override is drawn as itself, so the layer
//! stays shared. A placed scene switched to a keyframe of its own (`scene.set_keyframe`,
//! Keyframe tracks) is drawn through the same kind of view, unless the placing keyframe
//! overrides its tree. A Move within the family flattens a group over the whole canvas into
//! its children, which pair by item and move between the two sides' values. A group that
//! doesn't flatten (placed elsewhere, or with a blend, chain, effects or motion) moves as
//! one item. Its children move inside its layer, unless it is shown through its `scene`
//! source's own video chain, which moves it as one picture with nothing inside it moving:
//! `transition.rs` plans them by item between the group's two sides (a view through each
//! keyframe, or the group itself) with the group item's timing, as the `transition::Inside`
//! of its visual, at any depth. The shot draws the group from a scene of its own
//! (`inner_id`, a control character and the track's index; a collection scene with that ID
//! draws the group as it is) whose layers carry their track and the transition's start,
//! sampled when the pass is drawn, through the group's chain and its item's effects. The
//! layers either side planned for the group, with their chains and boxes, are then left out
//! of the shot unless another track reads them (`Shot::keep_read`), so they don't run each
//! frame. A `scene` video mix that shows one of those scenes plans it again in full, chain
//! and boxes, since the mixes are planned after the transition. A switch mid-Move holds the
//! children where they are on screen and moves them on from there. A scene with a camera is
//! planned with it on its pass (`Pass.camera`, the variant's override or its parent's, a
//! live value winning), and every item it draws carries it to the compositor; a Move
//! between two 3D scenes moves the camera too (*Transitions*). A group that shares a 3D
//! scene's space (`snapshot/groups.rs`) has no layer there: `Planner::collect` plans each
//! of its children (nested sharing groups in turn, while fewer than `MAX_NESTING` groups
//! hold it) into the scene's own pass, in the group item's place in stacking order, with
//! its boxes and lights keyed by that scene and the chain of group items (`GroupLink`s) it
//! is placed through. A group shares a scene's space once: a second item of the scene
//! placing the same group draws it flat. As each frame is drawn, every link is resolved as
//! any item is (live values, then motion) and the child's own resolved geometry is placed
//! through them with `jstream_protocol::GroupPose`, its opacity multiplied by theirs, so
//! the scene's sort, lights, models and focus take it as an item of the scene. A child with
//! a legacy transform is placed as the box its transform draws for its image
//! (`groups::legacy_box`), as a transition's ends take it. A transition splits the same
//! groups as the pass (`Planner::visuals_into`, once per scene, the same nesting count) and
//! each child is a track of its own: its ends keep its place in its group's space
//! (`TrackGroups`), and each frame `sample_track` places them through the links as they are
//! then, with the child's own motion in its group's space (`groups::resolved_track`), so
//! the group's live values and motion move it while the transition runs
//! (`a_3d_groups_motion_moves_its_children_during_a_transition`). A scene whose family
//! anchors its camera to such a group item (`PassCamera.anchor`) has its camera, after
//! camera motion and the live aim, placed through that item the same way; `placed_camera`
//! is that camera as committed, where a transition from the scene starts. A family with a
//! follow camera ignores its anchor. Each colour pass a frame draws through a camera (a
//! nested scene's, the root's, the show scene's and a chain phase's) notes that camera in
//! the frame's meter by the pass's scene (`DrawMeter::drew_camera`), which
//! `scene.drawn_camera` reads, unless it draws through an editor's view
//! (`LiveParams::with_view`): `moved_camera` then gives the view itself, for the pass of
//! the scene the view names (`PassCamera::scene`), with no glide, motion, aim, group or
//! autofocus applied. `Shot::chain_cost` is what its scene chains, item effects and, for
//! the running outputs, output stage add to each frame, for `stats.tick`'s `chains`.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::panic::{self, AssertUnwindSafe};
use std::pin::Pin;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jstream_graph::{
    Filter, Graph, Item as GraphItem, Output as GraphOutput, Placement as GraphPlacement,
    Scene as GraphScene, Source, State,
};
use jstream_media::model::{AlphaMode, Lighting};
use jstream_media::{FrameSize, MediaTime, PixelFormat, Rounding, VideoFrame};
use jstream_platform::{ContextKey, GpuFrame};
use jstream_protocol::{
    BlendMode, Blending, CallResult, CameraView, Canvas, ChainCost, Crop as ProtocolCrop, Edit,
    FilterChain, Glide, ItemGeometry, ItemId, ItemTransition, OutputId, OutputKind, ProtocolError,
    QueryResult, Rev, SceneCamera, SceneId, SceneRole, Settings, SourceId, SourceKind, VideoMixId,
};
use jstream_render::transition::{Endpoint, Stops, Timing, Track, Via, move_camera};
use jstream_render::{
    Color, Compositor, Crop, Item, LegacyTransform, OpenOptions, Output, Placement, RenderError,
    ResourceCache, Scene,
};
use jstream_sources::{
    CaptureSpec, LightType, ShownEnvironment, ShownLight, ShownModel, ShownProbe, SpoutAlpha,
};

use crate::chain::{Chain, ChainOwner, Chains, FloorMirror};
use crate::filter_assets::FilterAssets;
use crate::follow::{CameraMotion, CameraMoves, FollowPlan};
use crate::frames::{self, Sheet};
use crate::lock;
use crate::motion::{self, TrackMotion};
use crate::preview::PreviewCapture;
use crate::profile::{self, DrawMeter, Phase};
use crate::runtime::{RenderCaptures, RenderSnapshot, SharedGpu};
use crate::transition::{self, From, Planned, Running, Seen, ShowFade, Visual};

pub(crate) mod frame;
mod groups;
mod probes;

use groups::{GroupEnd, GroupLink, Groups};
pub(crate) use groups::{TrackGroups, placed_camera};
pub(crate) use probes::{ProbeRun, ProbeState};

/// Longest side of a returned PNG, in pixels (ARCH › MCP).
const MAX_EDGE: u32 = 1280;

/// Straight opacity 1: how the program layer is scaled onto a differently sized output.
const OPAQUE: f32 = 1.0;

/// How many levels of scene sources the program mix draws below the program scene, on
/// the render thread and in `video.snapshot` alike. A scene source deeper than this
/// draws nothing. The graph already rejects cycles; the bound caps what one frame can
/// cost, since each level is a canvas-sized FP16 texture. ARCH › Data model states it
/// for clients.
pub(crate) const MAX_NESTING: usize = 8;

/// Why [`crate::Engine::set_source_frame`] refused a frame.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum SourceFrameError {
    /// Width or height was zero.
    #[error("a source frame needs a non-zero width and height")]
    Empty,
    /// `width * height * 4` does not fit in memory.
    #[error("source frame {width}x{height} is too large")]
    TooLarge {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
    },
    /// The buffer length is not `width * height * 4`.
    #[error("RGBA8 frame is {width}x{height} ({expected} bytes) but {len} bytes were given")]
    Length {
        /// Width in pixels.
        width: u32,
        /// Height in pixels.
        height: u32,
        /// `width * height * 4`.
        expected: usize,
        /// Bytes provided.
        len: usize,
    },
}

/// The latest frame of one source: straight-alpha sRGB RGBA8 that `set_source_frame`
/// stored or its live source produced, or a live source's texture on the program stage's
/// GPU device (a browser page).
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    width: u32,
    height: u32,
    /// The size it is placed at: its own, unless its source draws it at a density,
    /// when it has more pixels than that.
    extent: [u32; 2],
    pixels: Pixels,
    /// Which `set_source_frame` stored it or which new frame a live source produced,
    /// counted per engine. Two frames with the same version are the same bytes, so a
    /// shot compares and a cache re-uploads by it.
    version: u64,
    /// The 3D model its source shows, whose layer an item draws in place of
    /// this frame, the model's transparent stand-in.
    model: Option<ShownModel>,
    /// The light its source puts where an item places it, for
    /// the models of a 3D scene lit by their scene. The frame itself is transparent.
    light: Option<ShownLight>,
    /// The reflection probe its source puts where an item places it.
    /// The frame itself is transparent.
    probe: Option<ShownProbe>,
}

/// A frame's tightly packed bytes, shared with whoever made them.
#[derive(Clone, Debug)]
enum Pixels {
    /// Copied from `set_source_frame`.
    Copied(Arc<[u8]>),
    /// A live source's frame, packed `Rgba8` in its first plane.
    Video(Arc<VideoFrame>),
    /// A live source's texture, premultiplied sRGB code values, on the GPU context
    /// `context`. Only a compositor on that context imports it ([`compose`]); others draw
    /// nothing for it.
    Gpu {
        frame: GpuFrame,
        context: ContextKey,
    },
    /// A live source's frame slot: each draw uploads what it holds then,
    /// by that frame's own version, so a new frame of the same size needs no plan.
    Slot(Arc<crate::slot::FrameSlot>),
    /// A live source's still image (#1139): its pixels are held only while a draw
    /// needs them ([`crate::still`]), and each compositor uploads them once.
    Still(Arc<crate::still::ShownStill>),
}

impl PartialEq for Frame {
    fn eq(&self, other: &Self) -> bool {
        self.version == other.version
            && self.width == other.width
            && self.height == other.height
            && self.extent == other.extent
            && model_key(self.model.as_ref()) == model_key(other.model.as_ref())
            && self.light == other.light
            && self.probe == other.probe
    }
}

/// What tells two shown models apart: a new version is a new model to upload, the
/// lighting is drawn with it, and a new pose is a new frame of its
/// animation. Cheaper than comparing the models.
fn model_key(model: Option<&ShownModel>) -> Option<(u64, Lighting, bool, Option<*const u8>)> {
    model.map(|shown| {
        (
            shown.model.version(),
            shown.lighting,
            shown.reflections,
            shown.pose.as_ref().map(|p| p.as_ptr().cast::<u8>()),
        )
    })
}

/// A model's depth in the pixels of `extent`, the size its stand-in is placed at: its
/// bounds front to back, at the scale its width and height are. A
/// model with no width or height but some depth takes the extent's larger side.
/// A model's whole box and its named objects in the model's space, as `source.sizes`
/// lists them (protocol 0.198), with its named materials' base-colour textures
/// (protocol 0.222) and emissive and normal maps (protocol 0.224).
pub(crate) type Objects = (
    jstream_media::model::Bounds,
    Arc<[jstream_media::model::Object]>,
    Arc<[jstream_protocol::MaterialTexture]>,
);

/// The most materials' textures `source.sizes` lists for one model.
const MAX_LISTED_TEXTURES: usize = 256;

/// `shown`'s [`Objects`], `None` when its model names no object and no material with a
/// texture.
pub(crate) fn model_objects(shown: &ShownModel) -> Option<Objects> {
    let model = &shown.model;
    let objects = model.objects();
    let textures: Arc<[jstream_protocol::MaterialTexture]> = model
        .materials()
        .iter()
        .filter(|material| !material.name.is_empty())
        .flat_map(|material| {
            jstream_protocol::TextureMap::ALL
                .into_iter()
                .filter_map(move |map| {
                    let texture = match map {
                        jstream_protocol::TextureMap::BaseColor => material.base_color_texture,
                        jstream_protocol::TextureMap::Emissive => material.emissive_texture,
                        jstream_protocol::TextureMap::Normal => material.normal_texture,
                    }?;
                    let texture = model.textures().get(texture.texture)?;
                    Some(jstream_protocol::MaterialTexture {
                        material: material.name.clone(),
                        map,
                        size: jstream_protocol::PixelSize {
                            width: texture.width(),
                            height: texture.height(),
                        },
                    })
                })
        })
        .take(MAX_LISTED_TEXTURES)
        .collect();
    (!objects.is_empty() || !textures.is_empty())
        .then(|| (model.bounds(), Arc::clone(objects), textures))
}

pub(crate) fn model_depth(shown: &ShownModel, extent: [u32; 2]) -> u32 {
    let [w, h, d] = shown.model.bounds().size();
    let longest = w.max(h);
    let side = extent[0].max(extent[1]) as f32;
    let depth = if longest > 0.0 {
        d.max(0.0) / longest * side
    } else if d > 0.0 {
        side
    } else {
        0.0
    };
    depth.round() as u32
}

impl Frame {
    pub(crate) fn new(
        width: u32,
        height: u32,
        rgba: &[u8],
        version: u64,
    ) -> Result<Self, SourceFrameError> {
        let expected = rgba_len(width, height)?;
        if rgba.len() != expected {
            return Err(SourceFrameError::Length {
                width,
                height,
                expected,
                len: rgba.len(),
            });
        }
        Ok(Self {
            width,
            height,
            extent: [width, height],
            pixels: Pixels::Copied(Arc::from(rgba)),
            version,
            model: None,
            light: None,
            probe: None,
        })
    }

    /// A live source's frame, shared rather than copied when it is packed `Rgba8` (as
    /// every built-in kind's is). Another layout is repacked; a frame that isn't RGBA8
    /// or is empty gives `None`, and the source draws nothing.
    pub(crate) fn from_video(video: Arc<VideoFrame>, version: u64) -> Option<Self> {
        let info = *video.info();
        if info.format != PixelFormat::Rgba8 {
            return None;
        }
        let (width, height) = (info.size.width(), info.size.height());
        let expected = rgba_len(width, height).ok()?;
        let plane = video.plane(0)?;
        let row = width as usize * 4;
        let pixels = if plane.stride() == row && plane.data().len() >= expected {
            Pixels::Video(video)
        } else {
            let mut packed = Vec::with_capacity(expected);
            for y in 0..height {
                packed.extend_from_slice(video.row(0, y)?.get(..row)?);
            }
            Pixels::Copied(Arc::from(packed))
        };
        Some(Self {
            width,
            height,
            extent: [width, height],
            pixels,
            version,
            model: None,
            light: None,
            probe: None,
        })
    }

    /// A live source's frame slot, at the size of the frame it holds now: each draw
    /// shows the slot's latest frame ([`crate::slot`]).
    pub(crate) fn from_slot(slot: Arc<crate::slot::FrameSlot>, version: u64) -> Self {
        let size = slot.size();
        Self {
            width: size.width(),
            height: size.height(),
            extent: [size.width(), size.height()],
            pixels: Pixels::Slot(slot),
            version,
            model: None,
            light: None,
            probe: None,
        }
    }

    /// A live source's still image, at its size ([`crate::still`]).
    pub(crate) fn from_still(still: Arc<crate::still::ShownStill>, version: u64) -> Self {
        let size = still.size();
        Self {
            width: size.width(),
            height: size.height(),
            extent: [size.width(), size.height()],
            pixels: Pixels::Still(still),
            version,
            model: None,
            light: None,
            probe: None,
        }
    }

    /// The size it is placed at, which `source.sizes` reports.
    pub(crate) fn extent(&self) -> Option<FrameSize> {
        FrameSize::new(self.extent[0], self.extent[1]).ok()
    }

    /// The depth of a source with depth, in the pixels of [`Self::extent`]: a model's
    /// bounds front to back, at the scale its width and height are placed at,
    /// which `source.sizes` reports. `None` for any other frame.
    pub(crate) fn depth(&self) -> Option<u32> {
        Some(model_depth(self.model.as_ref()?, self.extent))
    }

    /// A model's named objects, which `source.sizes` lists (protocol 0.198). `None` for
    /// any other frame, and for a model with none.
    pub(crate) fn objects(&self) -> Option<Objects> {
        model_objects(self.model.as_ref()?)
    }

    /// The same frame placed as if it were `extent`: a frame its source drew at a
    /// density ([`jstream_sources::Source::set_density`]).
    pub(crate) fn placed_at(self, extent: FrameSize) -> Self {
        Self {
            extent: [extent.width(), extent.height()],
            ..self
        }
    }

    /// A live source's texture on `context`, the program stage's GPU context: sRGB code
    /// values already multiplied by alpha, as a browser page paints.
    pub(crate) fn from_gpu(frame: GpuFrame, context: ContextKey, version: u64) -> Self {
        let size = frame.info().size;
        Self {
            width: size.width(),
            height: size.height(),
            extent: [size.width(), size.height()],
            pixels: Pixels::Gpu { frame, context },
            version,
            model: None,
            light: None,
            probe: None,
        }
    }

    /// The same frame as the stand-in of `model`, the 3D model its source shows.
    pub(crate) fn with_model(self, model: Option<ShownModel>) -> Self {
        Self { model, ..self }
    }

    /// The same frame as the stand-in of `light`, the light its source puts in a 3D
    /// scene.
    pub(crate) fn with_light(self, light: Option<ShownLight>) -> Self {
        Self { light, ..self }
    }

    /// The same frame as the stand-in of `probe`, the reflection probe its source puts
    /// in a 3D scene.
    pub(crate) fn with_probe(self, probe: Option<ShownProbe>) -> Self {
        Self { probe, ..self }
    }

    /// Which frame it is: two with the same version are the same bytes.
    pub(crate) fn version(&self) -> u64 {
        self.version
    }

    /// The same bytes, as the frame `set_source_frame` stored under `version`.
    pub(crate) fn with_version(self, version: u64) -> Self {
        Self { version, ..self }
    }

    /// The tightly packed RGBA8 bytes, `width * height * 4` of them. Empty for a GPU
    /// frame, which has none on the CPU.
    fn rgba(&self) -> &[u8] {
        let len = self.width as usize * self.height as usize * 4;
        match &self.pixels {
            Pixels::Copied(bytes) => bytes,
            Pixels::Video(video) => video
                .plane(0)
                .and_then(|plane| plane.data().get(..len))
                .unwrap_or_default(),
            // Read through the slot or the still at a draw ([`compose`]); none to
            // borrow here.
            Pixels::Gpu { .. } | Pixels::Slot(_) | Pixels::Still(_) => &[],
        }
    }

    /// Its size in pixels: what it holds on the GPU once uploaded.
    pub(crate) fn pixel_size(&self) -> [u32; 2] {
        [self.width, self.height]
    }

    /// Its size in pixels and the size it is placed at, for tests.
    #[cfg(test)]
    pub(crate) fn sizes(&self) -> ([u32; 2], [u32; 2]) {
        ([self.width, self.height], self.extent)
    }

    /// Every pixel, tightly packed, for tests that compare what a source shows.
    #[cfg(test)]
    pub(crate) fn pixels(&self) -> Vec<u8> {
        match &self.pixels {
            // What a draw would upload now.
            Pixels::Slot(slot) => slot.latest().rgba().to_vec(),
            Pixels::Still(still) => still
                .read()
                .map(|frame| crate::slot::rgba(&frame).to_vec())
                .unwrap_or_default(),
            _ => self.rgba().to_vec(),
        }
    }

    /// The first pixel, for tests that check what a source shows.
    #[cfg(test)]
    pub(crate) fn first_pixel(&self) -> Option<[u8; 4]> {
        self.pixels().get(..4)?.try_into().ok()
    }
}

/// `width * height * 4`, for a frame with no zero side.
fn rgba_len(width: u32, height: u32) -> Result<usize, SourceFrameError> {
    if width == 0 || height == 0 {
        return Err(SourceFrameError::Empty);
    }
    (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or(SourceFrameError::TooLarge { width, height })
}

/// What one visible item shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SourceRef {
    /// A source's latest [`Frame`], kept in [`Shot::frames`].
    Frame(SourceId),
    /// Another scene, composited first and then placed.
    Scene(SceneId),
    /// A `display` or `window` source with no stored frame: what the output pipeline
    /// captures for it, on the render thread. Each source has a capture of its own, so a
    /// backend that keeps a grant per source (the ScreenCast portal's restore token)
    /// keeps each source's apart. `video.snapshot` has no capture, so it draws nothing
    /// there.
    Capture(CaptureKey),
    /// A source's frame or capture after its video chain, kept in [`Shot::chains`].
    Filtered(SourceId),
    /// A `scene` source's video chain over the scene it places, planned under that ID:
    /// [`ChainOwner::Placed`]'s output, kept in [`Shot::chains`].
    Placed(SourceId, SceneId),
    /// An item's box after its effects, as that scene draws the item: what a
    /// transition's track shows for an item with effects.
    Boxed(SceneId, ItemId),
}

/// A light item a scene places, as planning found it: with or without a
/// transition running, so a scene-lit model is lit through a switch too.
#[derive(Clone, Debug, PartialEq)]
struct Lit {
    /// The item that places the light.
    item: ItemId,
    /// The keyframe it is drawn through, as [`Placed::through`].
    through: Option<Through>,
    /// The `light` source it places.
    source: SourceId,
    placement: Placement,
    crop: Crop,
    opacity: f32,
    motion: TrackMotion,
    /// The 3D groups it is placed through, outermost first, or `None` for a
    /// light of the scene itself.
    groups: Groups,
}

#[derive(Debug, PartialEq)]
struct Placed {
    /// The item, whose live values override `placement` and `crop`.
    item: ItemId,
    /// The keyframe scene that draws it, if the scene is one: which live values apply.
    through: Option<Through>,
    source: SourceRef,
    placement: Placement,
    crop: Crop,
    /// The item's straight alpha multiplier, in [0, 1].
    opacity: f32,
    /// How it composites onto what is below it.
    blend: BlendMode,
    /// Its effects' box, when an effect of it runs: the layer then shows the effects'
    /// output in place of `source`.
    effects: Option<Boxed>,
    /// A group's child that a Move within a family moves inside the group's layer:
    /// its track and the transition's start, which replace the fields
    /// above (`placement` holds its end) and its live values.
    moving: Option<Moving>,
    /// An item of the show scene fading in or out on its own ([`ShowFade`]), sampled
    /// over its pose as each frame is drawn.
    fading: Option<ShowFade>,
    /// Its motion modifiers, evaluated as each frame is drawn: both sides'
    /// for a moving child, its own on both sides otherwise.
    motion: TrackMotion,
    /// The 3D groups it is placed through, outermost first: a child of a
    /// group that shares its scene's space, planned into that scene's pass. `None` for
    /// the scene's own items.
    groups: Groups,
}

/// A layer's track inside a group a transition moves, and when the transition started.
type Moving = (MediaTime, Track);

/// The show scene's items fading in or out on their own, by item.
pub(crate) type ShowFades = BTreeMap<ItemId, ShowFade>;

/// The longest side of an item's effects layer, in pixels: a larger box plus outset is
/// drawn into it scaled down uniformly.
const MAX_LAYER_SIDE: u32 = 8192;

/// Layer pixels per canvas pixel for a box whose longest side with its outset on both
/// sides is `padded`: 1, or less to fit [`MAX_LAYER_SIDE`]. With an outset, the box's
/// side and the pad are each rounded up, which can add up to 3 pixels, so it leaves
/// 2 pixels of room: the padded layer never passes the largest side.
fn fit_scale(padded: f32, outset: f32) -> f32 {
    let room = if outset > 0.0 { 2.0 } else { 0.0 };
    ((MAX_LAYER_SIDE as f32 - room) / padded).min(1.0)
}

/// The layer an item with effects is drawn into: its box as planned, in
/// canvas pixels, scaled down to fit [`MAX_LAYER_SIDE`] with the effects' outset on
/// every side when larger. The effects grow it by the outset where the first of them
/// that draws past its input runs (`Chain::pad_at`), and the result is placed over the
/// box grown by the outset. A live resize draws into the same layer, scaled, until
/// the plan is made again.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Boxed {
    /// The box as planned, in canvas pixels.
    size: [f32; 2],
    /// The room the effects need beyond each edge, in canvas pixels.
    outset: f32,
    /// The size in pixels of the layer the item is drawn into: the box's.
    layer: [u32; 2],
    /// Layer pixels per canvas pixel: 1, or less for a layer scaled down to fit.
    scale: f32,
    /// The size of the image the item shows, when known: what turns a legacy transform
    /// into its box.
    input: Option<[u32; 2]>,
    /// Whether the effects run over the canvas after the item is placed: the
    /// layer is then the canvas, `size` is the canvas's and `outset` is 0.
    canvas: bool,
    /// Whether the item shows a 3D model: its layer is the
    /// canvas, which the model is drawn into through the scene's camera, and it is
    /// placed flat as [`Placement::Layer`], sorting by the model's pose.
    model: bool,
    /// Whether the item is a card lit by its 3D scene: what it
    /// shows is drawn flat into a layer of its own, then lit there, texel by texel,
    /// where the box sits in the scene, before any effects run.
    lit: bool,
}

impl Boxed {
    /// The layer for a box placed at `geometry` with effects that need `outset` pixels,
    /// over an image of `input`. `None` for a box that isn't finite.
    fn new(geometry: &ItemGeometry, outset: u32, input: Option<[u32; 2]>) -> Option<Self> {
        let size = [geometry.size.width.get(), geometry.size.height.get()];
        let outset = outset as f32;
        let padded = [size[0] + 2.0 * outset, size[1] + 2.0 * outset];
        if !padded.iter().all(|side| side.is_finite() && *side > 0.0) {
            return None;
        }
        let scale = fit_scale(padded[0].max(padded[1]), outset);
        let side = |px: f32| ((px * scale).ceil() as u32).clamp(1, MAX_LAYER_SIDE);
        Some(Self {
            size,
            outset,
            // The box alone: the effects grow it by the outset where the first of them
            // that draws past its input runs (`Chain::pad_at`).
            layer: [side(size[0]), side(size[1])],
            scale,
            input,
            canvas: false,
            model: false,
            lit: false,
        })
    }

    /// This box with effects that need `outset` pixels instead.
    fn with_outset(self, outset: u32) -> Option<Self> {
        let outset = outset as f32;
        let padded = [self.size[0] + 2.0 * outset, self.size[1] + 2.0 * outset];
        if !padded.iter().all(|side| side.is_finite() && *side > 0.0) {
            return None;
        }
        let scale = fit_scale(padded[0].max(padded[1]), outset);
        let side = |px: f32| ((px * scale).ceil() as u32).clamp(1, MAX_LAYER_SIDE);
        Some(Self {
            outset,
            layer: [side(self.size[0]), side(self.size[1])],
            scale,
            ..self
        })
    }

    /// The layer for an item whose effects run in canvas space: the canvas,
    /// scaled down to fit [`MAX_LAYER_SIDE`] when larger, with no outset, since what the
    /// effects draw outside the canvas is never seen.
    fn over_canvas(canvas: Canvas, input: Option<[u32; 2]>) -> Option<Self> {
        let size = [canvas.width as f32, canvas.height as f32];
        if !size.iter().all(|side| side.is_finite() && *side > 0.0) {
            return None;
        }
        let scale = (MAX_LAYER_SIDE as f32 / size[0].max(size[1])).min(1.0);
        let side = |px: f32| ((px * scale).ceil() as u32).clamp(1, MAX_LAYER_SIDE);
        Some(Self {
            size,
            outset: 0.0,
            layer: [side(size[0]), side(size[1])],
            scale,
            input,
            canvas: true,
            model: false,
            lit: false,
        })
    }

    /// The size in pixels of the layer the item is drawn into: `layer`, or for a model
    /// `percent` of its width and of its height, rounded up. Such a layer
    /// still stands for the whole canvas and is placed over it ([`Self::extent`]).
    fn pixels(&self, percent: u32) -> [u32; 2] {
        if !self.model || percent >= 100 {
            return self.layer;
        }
        let percent = u64::from(percent.max(1));
        self.layer
            .map(|px| (u64::from(px) * percent).div_ceil(100).max(1) as u32)
    }

    /// The size the layer is placed at, which its pixels are sampled across
    /// ([`jstream_render::Image::set_extent`]): its pixels at [`Self::scale`] 1, and the
    /// box's size in canvas pixels for a layer scaled down to fit [`MAX_LAYER_SIDE`], so
    /// that layer's effects count their pixel settings in canvas pixels, as the pad does.
    /// A model's is its layer's, which stands for the canvas however
    /// many pixels it is drawn with.
    fn extent(&self) -> Option<FrameSize> {
        if self.model || self.scale >= 1.0 {
            return FrameSize::new(self.layer[0], self.layer[1]).ok();
        }
        let side = |px: f32| (px.round() as u32).max(1);
        FrameSize::new(side(self.size[0]), side(self.size[1])).ok()
    }

    /// The box `placement` puts an item cropped by `crop` in: its geometry, or a legacy
    /// transform's equivalent over the image's size. `None` when that isn't known or the
    /// placement draws nothing.
    fn geometry_of(&self, placement: Placement, crop: Crop) -> Option<ItemGeometry> {
        match placement {
            Placement::Geometry(geometry) => Some(geometry),
            // A model's layer covers the canvas; its box is the model's pose, not where
            // the layer's pixels are, so it has none to pair by.
            Placement::Layer(_) => None,
            Placement::Legacy(transform) => {
                let [width, height] = self.input?;
                let transform = jstream_protocol::ItemTransform {
                    position: jstream_protocol::Vec2::new(
                        transform.position[0],
                        transform.position[1],
                    )?,
                    scale: jstream_protocol::Vec2::new(transform.scale[0], transform.scale[1])?,
                    rotation_deg: jstream_protocol::Finite32::new(transform.rotation_deg)?,
                };
                let cut = ProtocolCrop {
                    left: crop.left,
                    top: crop.top,
                    right: crop.right,
                    bottom: crop.bottom,
                };
                ItemGeometry::from_legacy(transform, cut, width, height)
                    .ok()
                    .flatten()
                    .map(|boxed| boxed.geometry)
            }
        }
    }

    /// What `by`, an item's motion, moves inside its layer: its crop, cut there, and over
    /// the canvas its placement too, since that layer stays where it is and
    /// [`Self::around`] drops the box. Else the rest moves the box where it is placed.
    fn moved_inside(
        &self,
        by: &jstream_anim::Offsets,
        placement: Placement,
        crop: Crop,
    ) -> (Placement, Crop) {
        let (moved, crop, _) = motion::apply(by, placement, crop, OPAQUE);
        (if self.canvas { moved } else { placement }, crop)
    }

    /// Where the item is drawn inside its layer: centred at the box's planned size,
    /// flat and unrotated, with `geometry`'s fit and flips, so the effects see the
    /// cropped, fitted box in its own frame.
    fn inside(&self, geometry: &ItemGeometry) -> Option<ItemGeometry> {
        if self.canvas {
            // Placed where it is on the canvas, turned, tilted and flipped as it is, in
            // layer pixels.
            let px = |value: f32| jstream_protocol::Finite32::new(value * self.scale);
            return Some(ItemGeometry {
                center: jstream_protocol::Vec2::new(
                    geometry.center.x.get() * self.scale,
                    geometry.center.y.get() * self.scale,
                )?,
                size: jstream_protocol::Size::try_new(
                    geometry.size.width.get() * self.scale,
                    geometry.size.height.get() * self.scale,
                )
                .ok()?,
                depth_px: px(geometry.depth_px.get())?,
                perspective_px: match geometry.perspective_px {
                    Some(perspective) => Some(px(perspective.get())?),
                    None => None,
                },
                ..*geometry
            });
        }
        let centre =
            jstream_protocol::Vec2::new(self.layer[0] as f32 * 0.5, self.layer[1] as f32 * 0.5)?;
        Some(ItemGeometry {
            center: centre,
            size: jstream_protocol::Size::try_new(
                self.size[0] * self.scale,
                self.size[1] * self.scale,
            )
            .ok()?,
            fit_mode: geometry.fit_mode,
            flip_h: geometry.flip_h,
            flip_v: geometry.flip_v,
            ..ItemGeometry::covering_canvas(1, 1).ok()?
        })
    }

    /// Where the layer is placed for an item at `geometry`: its box grown by the outset
    /// on every side, in proportion to the box the layer was planned for, the whole
    /// layer stretched over it, turned and projected as the box is.
    fn around(&self, geometry: &ItemGeometry) -> Option<ItemGeometry> {
        if self.canvas {
            // The whole canvas, flat: the item's own transform is inside the layer.
            return Some(ItemGeometry {
                fit_mode: jstream_protocol::FitMode::Stretch,
                ..ItemGeometry::covering_canvas(self.size[0] as u32, self.size[1] as u32).ok()?
            });
        }
        let grow = |live: f32, planned: f32| live * (planned + 2.0 * self.outset) / planned;
        Some(ItemGeometry {
            size: jstream_protocol::Size::try_new(
                grow(geometry.size.width.get(), self.size[0]),
                grow(geometry.size.height.get(), self.size[1]),
            )
            .ok()?,
            fit_mode: jstream_protocol::FitMode::Stretch,
            flip_h: false,
            flip_v: false,
            ..*geometry
        })
    }
}

/// An item with effects as a shot draws it: what the item shows, where
/// it is placed as planned, and its layer.
#[derive(Clone, Debug, PartialEq)]
struct ItemBox {
    item: ItemId,
    /// The keyframe scene that draws it, if the scene is one: which live values apply.
    through: Option<Through>,
    source: SourceRef,
    placement: Placement,
    crop: Crop,
    boxed: Boxed,
    /// Its motion modifiers: their crop is cut inside the box, and the rest
    /// moves the box where it is placed, except over the canvas, where they
    /// move the item inside its layer ([`Boxed::moved_inside`]).
    motion: motion::Motion,
    /// For a model's layer or a lit card's, the camera
    /// of the scene it is in, which the model is drawn through or the card is lit from,
    /// as a pass resolves its own; `None` in a 2D scene.
    camera: Option<PassCamera>,
    /// The 3D groups it is placed through, as [`Placed::groups`].
    groups: Groups,
}

/// The program mix and every video mix, copied out of the collection so they can be
/// drawn without the collection lock: what each reachable scene places, the frames they
/// show, and the passes that draw them. Immutable once [`plan`] returns it; the engine
/// publishes it to the render thread through `arc-swap`. The default is an empty
/// collection's.
#[derive(Debug)]
pub(crate) struct Shot {
    /// The collection's canvas: the size every scene, nested ones included, is drawn at.
    canvas: Canvas,
    /// The space every scene of the collection mixes in.
    blending: Blending,
    /// The scene on program. `None` when the collection has no scene.
    program: Option<SceneId>,
    scenes: BTreeMap<SceneId, Vec<Placed>>,
    /// The light items each scene places, bottom first, whether it was copied
    /// whole or planned as a transition's end. A scene placing none isn't here.
    lights: BTreeMap<SceneId, Vec<Lit>>,
    /// The arrival pictures of each environment light with some, by its
    /// source: what each visible item of its `sky_pictures` scene shows, bottom first,
    /// one arrival each: a picture, or the pictures of a nested scene, whose frames are
    /// in [`Self::frames`].
    pub(crate) sky_pictures: BTreeMap<SourceId, Vec<Vec<SkyPart>>>,
    /// The reflection probe items each copied scene places, in
    /// stacking order, as [`Self::lights`] holds its lights.
    probes: BTreeMap<SceneId, Vec<Lit>>,
    /// The copied scenes whose surfaces reflect each other (`reflections`): a keyframe
    /// scene's is its parent's.
    reflective: BTreeSet<SceneId>,
    /// The background each copied scene has, by scene, straight sRGB: a
    /// keyframe scene's is its parent's, and a group, or a group's view, has none. A
    /// scene without one isn't here, and is transparent.
    backgrounds: BTreeMap<SceneId, Color>,
    /// The pixels each copied scene with a `resolution` of its own is drawn with where it
    /// is nested: a keyframe scene's is its parent's. A scene without one isn't
    /// here.
    resolutions: BTreeMap<SceneId, FrameSize>,
    /// The own size of each copied scene that has one, in canvas pixels: a
    /// keyframe scene's is its parent's. A scene without one isn't here.
    sizes: BTreeMap<SceneId, FrameSize>,
    /// How each nested 3D scene with a resolution or a size of its own is seen where it
    /// is nested: the pixels its camera draws it with and what frames that
    /// camera on its box. A scene drawn whole somewhere this shot (the program, a mix's
    /// scene, the show scene) isn't here, nor is a 2D scene or one without either option.
    seen: BTreeMap<SceneId, OwnPixels>,
    /// The camera each copied 3D scene draws through, by scene. A scene
    /// without one isn't here, and is 2D.
    cameras: BTreeMap<SceneId, PassCamera>,
    /// The frames the copied scenes place, by source.
    frames: BTreeMap<SourceId, Frame>,
    /// The video chains of the sources they place that have one, and of the
    /// scenes they draw that have one.
    chains: BTreeMap<ChainOwner, Chain>,
    /// [`schedule`] of the program scene, made once here so drawing a frame schedules
    /// nothing. Empty without a program scene.
    passes: Vec<Pass>,
    /// The scene each `scene` video mix shows. A `program` or `preview` mix, and a mix
    /// not in the collection, shows the program.
    mixes: BTreeMap<VideoMixId, SceneId>,
    /// [`schedule`] of each scene a mix shows, other than the program scene.
    mix_passes: BTreeMap<SceneId, Vec<Pass>>,
    /// [`schedule`] of the internal show scene, drawn over program wherever the program
    /// mix is drawn: the program, transitions included, goes into
    /// [`GpuKey::UnderShow`] and is placed under the show scene's items. Empty without
    /// a show scene, or while it shows nothing, when program is drawn as it is.
    show: Vec<Pass>,
    /// The cache key of each frame in `frames`, built once so a frame's uploads look
    /// them up without allocating.
    uploads: Vec<(GpuKey, SourceId)>,
    /// What the output pipeline captures for this shot: what the program's passes (or a
    /// running transition's tracks) and each mix's place, or the primary display, which
    /// fills the output, when there is no program scene.
    captures: BTreeSet<CaptureKey>,
    /// The transition running on program, which replaces the program pass: `passes`
    /// then holds only the nested scenes its tracks show.
    transition: Option<Transitioning>,
    /// [`schedule_chains`]: the order the video chains run in once per frame, with the
    /// passes of the scenes they read, made once here like `passes`.
    chain_steps: Vec<ChainStep>,
    /// The items with effects, by their chain's owner.
    boxes: BTreeMap<ChainOwner, ItemBox>,
    /// The output stage's video chains: the master stage's over each mix an
    /// output may draw, and each output's own, with the image each reads. They run as
    /// an output's frame is drawn ([`compose`] with [`View::stage`]), not in the chain
    /// phase, and never on the editing canvas or a preview.
    stages: BTreeMap<ChainOwner, Chain>,
    /// Whether an item it draws has a motion modifier, so what it draws
    /// changes with time.
    moves: bool,
    /// When each item it draws was first drawn, the origin of its `shown` clock,
    /// as the engine set it ([`Shot::set_shown`]). An item missing here is
    /// at its start.
    shown: BTreeMap<ItemId, MediaTime>,
    /// The effect settings each item chain's motion drives.
    driven: BTreeMap<ChainOwner, crate::driven::Driven>,
    /// The source settings each light or model item's motion drives.
    sourced: BTreeMap<ItemId, crate::sourced::SourceDrives>,
    /// The engine's MIDI inputs, whose clock gives the song's position each frame
    /// ([`FilterClock::beat`](jstream_render::FilterClock)); `None` in a
    /// shot planned without them, which is always at the start of the song.
    tempo: Option<crate::tempo::Tempo>,
    /// The 3D rendering switches it was planned with: with
    /// `shadows` off, no light casts a shadow.
    features: jstream_protocol::RenderFeatures,
    /// Its items' audio modifiers, with the level the render thread's
    /// follower stores for each tick ([`crate::reactive`]).
    audio: crate::reactive::Bindings,
    /// When each item's `triggered` modifiers were last fired (#1107), as the engine set
    /// it ([`Shot::set_fired`]). A modifier never fired here is still.
    fired: motion::Fired,
    /// What each model source it draws shows on its surfaces and reflects,
    /// by the model's source. A model with neither isn't here.
    maps: BTreeMap<SourceId, ModelMaps>,
    /// Each scene's models that can share its scene pass, worked out once
    /// for the shot the first time a frame asks ([`Shot::scene_models`]), so no frame
    /// walks a pass's layers, boxes and frames again for each model (#1870).
    scene_models: std::sync::OnceLock<BTreeMap<SceneId, SceneModels>>,
}

/// The models of one scene's pass that can be drawn into its shared colour and depth,
/// whatever its camera: each one's item and source have a model, the item
/// and its source run no filters, and its blend is `normal` or `additive`. Whether the
/// camera lets them share ([`camera_shares`]) is asked of each frame's camera.
#[derive(Debug, Default)]
struct SceneModels {
    /// By item id. Who draws them walks the pass's layers and looks each one up here.
    models: BTreeMap<ItemId, SceneModel>,
}

/// A model of [`SceneModels`].
#[derive(Debug)]
struct SceneModel {
    owner: ChainOwner,
    source: SourceId,
    /// Whether it is lit by its scene (`Lighting::Scene`).
    lit: bool,
    /// Whether a running transition's track draws it through the track's camera into
    /// its own layer, so the shared pass doesn't draw it. It still
    /// counts towards the two that make a scene share, so its neighbour keeps the same
    /// draw while a Move runs.
    tracked: bool,
    /// Whether it writes its scene's surface buffer as it is drawn: it is lit by the
    /// scene, reflects, and its scene's chain reads the buffer.
    /// Its own layer then holds the whole canvas.
    surfaces: bool,
}

impl SceneModels {
    /// Whether the scene's models share, seen through `camera`:
    /// two or more can. One alone shares only where its own layer would hold the whole
    /// canvas ([`Self::shares_focused`]); otherwise it keeps a layer that
    /// may hold only the part of the canvas it covers, which costs less.
    fn shares(&self, camera: SceneCamera) -> bool {
        self.shares_focused(has_depth_of_field(camera))
    }

    /// [`Self::shares`], for a camera with depth of field or without. The scene's one
    /// model shares where its own layer would hold the whole canvas: it
    /// writes the scene's surface buffer, or the camera has depth of field, either of
    /// which keeps its layer from holding only the part of the canvas it covers.
    /// The shared pass draws it for less then.
    fn shares_focused(&self, focus: bool) -> bool {
        match self.models.len() {
            0 => false,
            1 => focus || self.models.values().any(|model| model.surfaces),
            _ => true,
        }
    }

    /// `item`'s model when the shared pass draws it, given that the scene shares.
    fn sharing(&self, item: &ItemId) -> Option<&SceneModel> {
        self.models.get(item).filter(|model| !model.tracked)
    }
}

/// Whether a scene seen through `camera` can draw its models into one shared depth: it
/// is 3D. Depth of field blurs the shared models once, so it doesn't stop
/// them sharing.
fn camera_shares(camera: Option<SceneCamera>) -> bool {
    camera.is_some()
}

/// Whether `camera` has depth of field (`blur_px` above 0, or a fixed aperture), which
/// blurs a scene's shared models once after the pass.
fn has_depth_of_field(camera: SceneCamera) -> bool {
    camera.blur_px.get() > 0.0 || camera.fixed_aperture
}

/// The pictures a model's texture slots and `reflection` setting name, as the shot shows
/// them: after their own filters, a scene source's scene drawn as it is placed. `None`
/// for a source that shows nothing, or a reflection that names nothing.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct ModelMaps {
    /// One per live texture of the model's source, in its order.
    textures: Vec<Option<SourceRef>>,
    reflection: Option<SourceRef>,
}

impl ModelMaps {
    /// Every picture it reads: its textures', then its reflection's.
    fn all(&self) -> impl Iterator<Item = &SourceRef> {
        self.textures.iter().flatten().chain(&self.reflection)
    }
}

/// One of a running transition's tracks: the image it draws, the track, the camera its
/// visual is seen through, its motion modifiers and the 3D groups its ends are placed
/// through.
type TrackEntry = (GpuKey, Track, Seen, TrackMotion, TrackGroups);

/// A transition as a shot draws it: each item's track in drawing order and
/// the image it shows, sampled at the frame's time since `start`.
#[derive(Debug, PartialEq)]
struct Transitioning {
    start: MediaTime,
    /// Each track with the camera its visual is seen through, its motion modifiers,
    /// and the 3D groups its ends are placed through.
    tracks: Vec<TrackEntry>,
    /// The backgrounds it fades between, from the scene it leaves to the one it shows,
    /// over `end_ms`.
    backgrounds: (Color, Color),
    /// The cameras its tracks are seen through.
    cameras: TrackCameras,
    /// What moves the cameras of the scene it leaves and the one it shows:
    /// a Move into or out of a follow camera moves with it.
    moves: (Option<Arc<CameraMoves>>, Option<Arc<CameraMoves>>),
    /// The scene families of the scene it leaves and the one it shows, whose live aims
    /// turn their cameras as it runs; `None` for what was on screen when a
    /// transition was cut short.
    families: (Option<SceneId>, Option<SceneId>),
    /// The scenes it leaves and shows, whose sky backdrops it draws under its tracks;
    /// `None` for what was on screen when a transition was cut short.
    skies: (Option<SceneId>, Option<SceneId>),
    /// The item chains whose settings a Move blends between two looks.
    blends: Vec<EffectBlend>,
    end_ms: f32,
    /// The pictures of whole scenes among its tracks ([`Visual::is_whole_scene`]): each
    /// is already seen through its scene's camera, so it is drawn flat over the canvas.
    whole: BTreeSet<GpuKey>,
}

impl Transitioning {
    /// The camera the track drawing `key` is seen through `elapsed_ms` into it: none
    /// for a whole scene's picture, else as [`TrackCameras::camera`] says.
    fn camera(
        &self,
        cameras: &TrackCameras,
        (key, track, seen): (&GpuKey, &Track, Seen),
        elapsed_ms: f32,
    ) -> Option<SceneCamera> {
        if self.whole.contains(key) {
            return None;
        }
        cameras.camera(track, seen, elapsed_ms)
    }
}

/// One item's effects as a Move blends their settings: from the leaving
/// side's to the arriving chain's, with the item's own progress.
#[derive(Debug, PartialEq)]
struct EffectBlend {
    /// The arriving item's chain, which draws the pair.
    owner: ChainOwner,
    /// The settings it blends from, one per filter of the chain.
    from: Arc<[Settings]>,
    /// The settings it blends to: the chain's own, one per filter.
    to: Vec<Settings>,
    /// Each filter's `int` parameters, which stay whole.
    whole: Vec<Vec<String>>,
    /// The item's timing, whose eased progress the blend follows.
    timing: Timing,
}

impl Transitioning {
    /// Each blended chain's settings `at`, one per filter.
    fn blended(&self, at: MediaTime) -> Vec<(&ChainOwner, Vec<Settings>)> {
        self.blended_ms(transition::elapsed_ms(self.start, at))
    }

    /// [`Self::blended`], `elapsed_ms` after its start.
    fn blended_ms(&self, elapsed_ms: f32) -> Vec<(&ChainOwner, Vec<Settings>)> {
        self.blends
            .iter()
            .map(|blend| {
                let k = blend.timing.progress(elapsed_ms);
                let settings = blend
                    .from
                    .iter()
                    .zip(&blend.to)
                    .zip(&blend.whole)
                    .map(|((from, to), whole)| {
                        jstream_render::transition::blend_settings(from, to, k, whole)
                    })
                    .collect();
                (&blend.owner, settings)
            })
            .collect()
    }
}

/// The blends of `tracks` and of the children moving inside each group among them,
/// for the chains `chains` holds.
fn effect_blends(
    tracks: &[(Visual, Track)],
    chains: &BTreeMap<ChainOwner, Chain>,
    blends: &mut Vec<EffectBlend>,
) {
    for (visual, track) in tracks {
        if let Some(inside) = &visual.inside {
            effect_blends(&inside.planned.tracks, chains, blends);
        }
        let (Some(from), SourceRef::Boxed(scene, item), Track::Pair { timing, .. }) =
            (&visual.blend_from, &visual.image, track)
        else {
            continue;
        };
        let owner = ChainOwner::Item(scene.clone(), item.clone());
        let Some(chain) = chains.get(&owner) else {
            continue;
        };
        if chain.filters.len() != from.len() {
            continue;
        }
        blends.push(EffectBlend {
            to: chain.filters.iter().map(|f| f.settings.clone()).collect(),
            whole: chain.whole_params(),
            owner,
            from: Arc::clone(from),
            timing: *timing,
        });
    }
}

/// Grows the layer of `owner`'s item, and its chain's pad, to hold what its effects
/// draw at the settings `from` a Move blends from as well as at their own: an effect's
/// outset follows its settings, and the blend passes through
/// both looks.
fn widen(shot: &mut Shot, owner: &ChainOwner, from: &[Settings]) {
    let (Some(chain), Some(planned)) = (shot.chains.get_mut(owner), shot.boxes.get_mut(owner))
    else {
        return;
    };
    let boxed = planned.boxed;
    // What motion drives keeps its room too.
    // From the chain's own settings and from the look the Move leaves, since what
    // motion drives adds to the blend between them.
    let driven: Vec<Vec<Settings>> = shot
        .driven
        .get(owner)
        .map(|driven| {
            let own = chain.own_settings();
            [driven.extremes(&own), driven.extremes(from)]
                .into_iter()
                .flatten()
                .collect()
        })
        .unwrap_or_default();
    let mut also = vec![from];
    also.extend(driven.iter().map(Vec::as_slice));
    let outset = chain.outset_also(&also);
    if boxed.canvas || boxed.model || outset as f32 <= boxed.outset {
        return;
    }
    let Some(boxed) = boxed.with_outset(outset) else {
        return;
    };
    planned.boxed = boxed;
    chain.pad = chain.pad_at_also(boxed.scale, &also);
}

/// The cameras a transition's tracks are seen through.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TrackCameras {
    /// The cameras it moves between, from the scene it leaves (or the one camera of what
    /// was on screen) to the one it shows, `None` for a 2D side.
    ends: (Option<SceneCamera>, Option<SceneCamera>),
    /// The camera a stinger's scene is seen through, over both sides: its own, `None`
    /// for a 2D stinger scene or another kind.
    overlay: Option<SceneCamera>,
    /// The preset's own timing, which a moving camera follows.
    timing: Timing,
    /// Whether it is a Move, whose tracks share one moving camera; a Fade's leaving
    /// tracks keep the camera they leave from.
    pairs: bool,
    /// The depth run a stinger's items sort in: one past every run held from the
    /// screen, so a stinger's never sort with those of one it cut short.
    overlay_run: u32,
    /// The cameras of the keyframes a Move passes through on its way,
    /// a 2D one seen through the framing camera.
    via: Via<SceneCamera>,
    /// Whether the moving camera circles its target.
    orbit: bool,
}

impl TrackCameras {
    /// The camera `track` is seen through `elapsed_ms` into the transition: a Move's
    /// tracks share the camera moving between the two ends; a Fade's leaving tracks keep
    /// the one they leave from, and the rest take the one it shows. A stinger's items
    /// take their own scene's. Outside a Move, what was taken from the screen keeps the
    /// camera it was seen through then (`seen`); a Move only starts from a screen seen
    /// through one camera, its first end, so all its tracks share the moving one.
    fn camera(&self, track: &Track, seen: Seen, elapsed_ms: f32) -> Option<SceneCamera> {
        if matches!(track, Track::Through { .. }) {
            return self.overlay;
        }
        if let Seen::Held { camera, .. } = seen
            && !self.pairs
        {
            return camera;
        }
        let (from, to) = self.ends;
        if !self.pairs {
            return match track {
                Track::Disappear { .. } => from,
                _ => to,
            };
        }
        match (from, to) {
            (Some(from), Some(to)) if from != to || self.via.iter().any(|c| c != to) => {
                let k = self.timing.progress(elapsed_ms);
                Some(move_camera(&from, &self.via, &to, k, self.orbit))
            }
            _ => to,
        }
    }
}

impl TrackCameras {
    /// The camera the sky backdrop of one end of the transition is seen through
    /// `elapsed_ms` into it: a Move's one moving camera for either end, as its
    /// tracks share it; a Fade's own camera of that end, the scene it leaves's when
    /// `leaving`.
    fn sky_camera(&self, leaving: bool, elapsed_ms: f32) -> Option<SceneCamera> {
        let (from, to) = self.ends;
        if !self.pairs {
            return if leaving { from } else { to };
        }
        match (from, to) {
            (Some(from), Some(to)) if from != to || self.via.iter().any(|c| c != to) => {
                let k = self.timing.progress(elapsed_ms);
                Some(move_camera(&from, &self.via, &to, k, self.orbit))
            }
            _ => to,
        }
    }

    /// The depth run `track` sorts in: a stinger's items one of
    /// their own (`overlay_run`), kept when a switch takes them from the screen, so they
    /// stay over the scenes under them through an equal camera; everything else `0`.
    fn depth_run(&self, track: &Track, seen: Seen) -> u32 {
        match seen {
            Seen::Held { depth_run, .. } => depth_run,
            Seen::AsPlanned if matches!(track, Track::Through { .. }) => self.overlay_run,
            Seen::AsPlanned => 0,
        }
    }
}

impl Transitioning {
    /// The background shown under its tracks at `at`: the scene it leaves's, mixed
    /// toward the shown scene's in the project's `blending` space as the transition runs.
    fn background(&self, at: MediaTime, blending: Blending) -> Color {
        let (from, to) = self.backgrounds;
        if from == to || self.end_ms <= 0.0 {
            return to;
        }
        match transition::elapsed_ms(self.start, at) / self.end_ms {
            t if t >= 1.0 => to,
            t if t <= 0.0 => from,
            t => from.mix(to, t, blending),
        }
    }
}

/// One picture of an arrival: what its item shows, how wide and where.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SkyPart {
    /// The source whose frame it shows.
    pub(crate) source: SourceId,
    /// How much its item scales `sky_picture_deg`: its box's width over the canvas's, or
    /// a legacy transform's horizontal scale ([`picture_scale`]).
    pub(crate) scale: f32,
    /// Its turn (to the right) and tilt (up) from the arrival's first picture, in
    /// degrees: its item's; 0 for the first.
    pub(crate) offset_deg: [f32; 2],
}

impl Default for Shot {
    /// No scene: the primary display's capture fills the output.
    fn default() -> Self {
        Self {
            canvas: Canvas::default(),
            blending: Blending::default(),
            program: None,
            scenes: BTreeMap::new(),
            lights: BTreeMap::new(),
            sky_pictures: BTreeMap::new(),
            probes: BTreeMap::new(),
            reflective: BTreeSet::new(),
            backgrounds: BTreeMap::new(),
            resolutions: BTreeMap::new(),
            sizes: BTreeMap::new(),
            seen: BTreeMap::new(),
            cameras: BTreeMap::new(),
            frames: BTreeMap::new(),
            chains: BTreeMap::new(),
            passes: Vec::new(),
            mixes: BTreeMap::new(),
            mix_passes: BTreeMap::new(),
            show: Vec::new(),
            uploads: Vec::new(),
            captures: captures(&[]),
            transition: None,
            chain_steps: Vec::new(),
            boxes: BTreeMap::new(),
            stages: BTreeMap::new(),
            moves: false,
            shown: BTreeMap::new(),
            driven: BTreeMap::new(),
            sourced: BTreeMap::new(),
            tempo: None,
            features: jstream_protocol::RenderFeatures::DEFAULT,
            audio: crate::reactive::Bindings::default(),
            fired: motion::Fired::default(),
            maps: BTreeMap::new(),
            scene_models: std::sync::OnceLock::new(),
        }
    }
}

impl Shot {
    /// The effects box of item `item` of scene `scene`, found by its key rather than
    /// by walking every box. Its key's ids share their text with these (`opaque_id!`),
    /// so building it allocates nothing.
    fn box_of(&self, scene: &SceneId, item: &ItemId) -> Option<&ItemBox> {
        self.boxes
            .get(&ChainOwner::Item(scene.clone(), item.clone()))
    }

    /// Scene `scene`'s [`SceneModels`], or `None` for a scene no pass composites.
    fn scene_models(&self, scene: &SceneId) -> Option<&SceneModels> {
        self.scene_models
            .get_or_init(|| plan_scene_models(self))
            .get(scene)
    }
}

/// Every composited scene's [`SceneModels`], from the pass [`scene_pass`] finds for it.
fn plan_scene_models(shot: &Shot) -> BTreeMap<SceneId, SceneModels> {
    let mut out = BTreeMap::new();
    let passes = shot
        .chain_steps
        .iter()
        .filter_map(|step| match step {
            ChainStep::Pass(pass) => Some(&**pass),
            _ => None,
        })
        .chain(shot.drawn_passes());
    for pass in passes {
        let std::collections::btree_map::Entry::Vacant(slot) = out.entry(pass.scene.clone()) else {
            continue;
        };
        let mut models = BTreeMap::new();
        let reads_surface = shot
            .chains
            .get(&ChainOwner::Scene(pass.scene.clone()))
            .is_some_and(Chain::reads_surface);
        for layer in &pass.layers {
            let Some((scene_id, item_id)) = layer.image.boxed_item() else {
                continue;
            };
            if scene_id != &pass.scene || models.contains_key(item_id) {
                continue;
            }
            // The shared pass draws `normal` source-over and `additive` added. Any other
            // blend reads the picture under the whole model, so it keeps its layer.
            // A model that reflects its scene shares too: the pass writes
            // the scene's surface buffer as it shades it.
            if !matches!(layer.blend, BlendMode::Normal | BlendMode::Additive) {
                continue;
            }
            let owner = ChainOwner::Item(scene_id.clone(), item_id.clone());
            if shot.chains.contains_key(&owner) || shot.shown_chain(&owner).is_some() {
                continue;
            }
            let Some(boxed) = shot.boxes.get(&owner) else {
                continue;
            };
            let SourceRef::Frame(source) = &boxed.source else {
                continue;
            };
            let Some(shown) = shot
                .frames
                .get(source)
                .and_then(|frame| frame.model.as_ref())
            else {
                continue;
            };
            let tracked = shot.transition.as_ref().is_some_and(|transition| {
                transition
                    .tracks
                    .iter()
                    .any(|(key, ..)| key.boxed_item() == Some((scene_id, item_id)))
            });
            models.insert(
                item_id.clone(),
                SceneModel {
                    owner,
                    source: source.clone(),
                    lit: shown.lighting == Lighting::Scene,
                    tracked,
                    surfaces: shown.lighting == Lighting::Scene
                        && shown.reflections
                        && reads_surface,
                },
            );
        }
        slot.insert(SceneModels { models });
    }
    out
}

impl Shot {
    /// How many pixels the rendering switches ask 3D models to be drawn with
    /// (`RenderFeatures::model_resolution`): 0 for the render thread to choose.
    pub(crate) fn model_resolution(&self) -> u32 {
        self.features.model_resolution
    }

    /// The smallest size the render thread may lower 3D models to while it chooses
    /// (`RenderFeatures::min_model_resolution`).
    pub(crate) fn min_model_resolution(&self) -> u32 {
        self.features.min_model_resolution
    }
}

impl Shot {
    /// What moves the camera item `item` of scene `scene` is drawn through, when it is
    /// boxed with one.
    #[cfg(test)]
    pub(crate) fn item_camera_moves(
        &self,
        scene: &SceneId,
        item: &ItemId,
    ) -> Option<&Arc<CameraMoves>> {
        let owner = ChainOwner::Item(scene.clone(), item.clone());
        self.boxes.get(&owner)?.camera.as_ref()?.moves.as_ref()
    }

    /// Whether the shot draws on the engine's MIDI clock.
    #[cfg(test)]
    pub(crate) fn follows_tempo(&self) -> bool {
        self.tempo.is_some()
    }

    /// The song's position at `at`, in quarter notes since its start, from the engine's
    /// MIDI clock or a DAW's clock over JTunnel: 0 without one.
    #[cfg(test)]
    fn beat_at(&self, at: MediaTime) -> f64 {
        self.song_at(at).beat
    }

    /// The song's position, tempo and transport at `at`: at rest without a
    /// clock.
    fn song_at(&self, at: MediaTime) -> crate::tempo::Song {
        self.tempo
            .as_ref()
            .map_or_else(Default::default, |tempo| tempo.song_at(at))
    }

    /// What the copied scene `id` clears to under its items: its background, or
    /// transparent.
    fn background(&self, id: &SceneId) -> Color {
        self.backgrounds
            .get(id)
            .copied()
            .unwrap_or(Color::TRANSPARENT)
    }

    /// The passes that draw `mix`: the program's for `None`, for a mix that shows the
    /// program or the preview (which is the program until studio mode exists), and for a
    /// mix the collection no longer has.
    fn passes_of(&self, mix: Option<&VideoMixId>) -> &[Pass] {
        mix.and_then(|id| self.mixes.get(id))
            .and_then(|scene| self.mix_passes.get(scene))
            .unwrap_or(&self.passes)
    }

    /// Every pass a frame of the shot may draw: the program's, each mix's and the show
    /// scene's.
    fn drawn_passes(&self) -> impl Iterator<Item = &Pass> {
        self.passes
            .iter()
            .chain(self.mix_passes.values().flatten())
            .chain(&self.show)
    }

    /// Whether `mix` shows the program mix, and so a running transition.
    fn shows_program(&self, mix: Option<&VideoMixId>) -> bool {
        mix.and_then(|id| self.mixes.get(id))
            .and_then(|scene| self.mix_passes.get(scene))
            .is_none()
    }

    /// The show scene's passes when `mix` draws them over program: its root last, the
    /// scenes its items nest before it. `None` when `mix` shows a scene of its own, or
    /// the show scene shows nothing.
    fn show_of(&self, mix: Option<&VideoMixId>) -> Option<(&Pass, &[Pass])> {
        if !self.shows_program(mix) {
            return None;
        }
        self.show.split_last()
    }

    /// The scene `mix` shows, for tests: [`Shot::passes_of`]'s root.
    #[cfg(test)]
    pub(crate) fn root_of(&self, mix: Option<&VideoMixId>) -> Option<&SceneId> {
        self.passes_of(mix).last().map(|pass| &pass.scene)
    }

    /// The program scene, for tests that follow what the render thread drew.
    #[cfg(test)]
    pub(crate) fn program(&self) -> Option<&SceneId> {
        self.program.as_ref()
    }

    /// The frame the shot shows for `source_id`, for tests.
    #[cfg(test)]
    pub(crate) fn frame(&self, source_id: &SourceId) -> Option<&Frame> {
        self.frames.get(source_id)
    }

    /// What the output pipeline captures for this shot, in order.
    pub(crate) fn captures(&self) -> &BTreeSet<CaptureKey> {
        &self.captures
    }

    /// Whether a transition is running in this shot, so what it draws changes with time.
    pub(crate) fn transitioning(&self) -> bool {
        self.transition.is_some()
    }

    /// What the frame slots this shot draws hold now ([`crate::slot`]): it changes when
    /// any of them takes a new frame, so a stream that skips an unchanged picture draws
    /// one that changed only there. Zero with no slot.
    pub(crate) fn slot_stamp(&self) -> u64 {
        self.frames
            .values()
            .filter_map(|frame| match &frame.pixels {
                Pixels::Slot(slot) => Some(slot.latest().version()),
                _ => None,
            })
            .fold(0, u64::wrapping_add)
    }

    /// What each of its frame slots holds now: a frame sheet draws its
    /// pictures later, and each must show the frames it was taken with.
    pub(crate) fn pin(&self) -> Pinned {
        Pinned(
            self.frames
                .iter()
                .filter_map(|(source, frame)| match &frame.pixels {
                    Pixels::Slot(slot) => Some((source.clone(), slot.latest())),
                    _ => None,
                })
                .collect(),
        )
    }

    /// Whether what this shot draws may change with time alone: a transition runs, a
    /// source has a video chain, whose filters may move or hold frames (scroll, video
    /// delay), or an item it draws has motion. Every chain counts, which
    /// redraws a still filtered picture too.
    pub(crate) fn changes_with_time(&self) -> bool {
        self.transitioning() || !self.chains.is_empty() || !self.stages.is_empty() || self.moves
    }

    /// What the model item whose layer (or effects' output) is `image` shows this frame:
    /// its model, as posed now. `None` for another layer, or a model with no frame yet.
    fn shown_model(&self, image: &GpuKey) -> Option<&ShownModel> {
        let (scene, item) = image.boxed_item()?;
        let boxed = self
            .boxes
            .get(&ChainOwner::Item(scene.clone(), item.clone()))?;
        let SourceRef::Frame(source) = &boxed.source else {
            return None;
        };
        self.frames.get(source)?.model.as_ref()
    }

    /// Whether `image` is the layer of an item that shows a 3D model: drawn
    /// in the canvas's pixels, so placed flat as [`Placement::Layer`].
    fn is_model_box(&self, image: &GpuKey) -> bool {
        let Some((scene, item)) = image.boxed_item() else {
            return false;
        };
        self.boxes
            .get(&ChainOwner::Item(scene.clone(), item.clone()))
            .is_some_and(|boxed| boxed.boxed.model)
    }

    /// The chain of its source's video filters over the layer of the model item
    /// `owner`, when the shot runs one.
    fn shown_chain(&self, owner: &ChainOwner) -> Option<ChainOwner> {
        let ChainOwner::Item(scene, item) = owner else {
            return None;
        };
        let SourceRef::Frame(source) = &self.boxes.get(owner)?.source else {
            return None;
        };
        let shown = ChainOwner::Shown(source.clone(), scene.clone(), item.clone());
        self.chains.contains_key(&shown).then_some(shown)
    }

    /// Whether `image` is the layer of an item whose effects run over the canvas. A
    /// model's layer covers the canvas too, but is not one: its track carries the
    /// model's pose, which its motion moves.
    fn is_canvas_box(&self, image: &GpuKey) -> bool {
        // A track or layer draws a box through its chain's output, `Filtered`; its
        // `ItemBox` is the layer the item is drawn into first (#1125 review N16).
        let owner = match image {
            GpuKey::Filtered(owner @ ChainOwner::Item(..)) => owner.clone(),
            GpuKey::ItemBox(scene, item) => ChainOwner::Item(scene.clone(), item.clone()),
            _ => return false,
        };
        self.boxes
            .get(&owner)
            .is_some_and(|boxed| boxed.boxed.canvas && !boxed.boxed.model)
    }

    /// Whether an item this shot draws has a motion modifier: in a pass, a chain
    /// phase's pass, a box or a transition track.
    fn has_motion(&self) -> bool {
        let chain_passes = self.chain_steps.iter().filter_map(|step| match step {
            ChainStep::Pass(pass) => Some(&**pass),
            ChainStep::Run(_) | ChainStep::Box(_) => None,
        });
        self.drawn_passes()
            .chain(chain_passes)
            .flat_map(|pass| &pass.layers)
            .any(|layer| !layer.motion.is_still() || links_move(layer.groups.as_deref()))
            || self.boxes.values().any(|boxed| !boxed.motion.is_empty())
            // A light or model whose source settings its motion drives.
            || !self.sourced.is_empty()
            || self
                .transition
                .iter()
                .flat_map(|t| &t.tracks)
                .any(|(_, _, _, motion, groups)| {
                    !motion.is_still()
                        || [&groups.from, &groups.to]
                            .into_iter()
                            .flatten()
                            .any(|end| links_move(Some(&end.links)))
                })
            || self.cameras_move()
    }

    /// Whether a camera it draws through moves on its own: a follow camera,
    /// camera motion, or a glide through a Move.
    fn cameras_move(&self) -> bool {
        let moves = |moves: &Option<Arc<CameraMoves>>| moves.as_ref().is_some_and(|m| m.moves());
        // A camera gliding through a Move moves too.
        self.cameras
            .values()
            .any(|camera| moves(&camera.moves) || camera.glide.is_some())
            || self
                .transition
                .as_ref()
                .is_some_and(|t| moves(&t.moves.0) || moves(&t.moves.1))
    }

    /// When the items of `pass` were first drawn: the earliest, the origin of its
    /// camera's `shown` clock.
    fn pass_shown(&self, pass: &Pass) -> Option<MediaTime> {
        pass.layers
            .iter()
            .filter_map(|layer| self.shown_at(&layer.item))
            .min_by(|a, b| a.as_secs_f64().total_cmp(&b.as_secs_f64()))
    }

    /// Every item this shot draws, in any pass or transition track: whose `shown`
    /// clock runs.
    pub(crate) fn drawn_items(&self) -> BTreeSet<ItemId> {
        // A scene with a chain is drawn by a chain phase's pass, its items with it.
        let chain_passes = self.chain_steps.iter().filter_map(|step| match step {
            ChainStep::Pass(pass) => Some(&**pass),
            ChainStep::Run(_) | ChainStep::Box(_) => None,
        });
        let layers = self
            .drawn_passes()
            .chain(chain_passes)
            .flat_map(|pass| &pass.layers)
            // A 3D group's item is drawn through its children.
            .flat_map(|layer| {
                std::iter::once(&layer.item).chain(
                    layer
                        .groups
                        .iter()
                        .flat_map(|links| links.iter().map(|link| &link.item)),
                )
            });
        let tracks =
            self.transition
                .iter()
                .flat_map(|t| &t.tracks)
                .flat_map(|(_, _, _, motion, groups)| {
                    // A 3D group's item is drawn through its children's tracks too.
                    let links = [&groups.from, &groups.to]
                        .into_iter()
                        .flatten()
                        .flat_map(|end| end.links.iter().map(|link| &link.item));
                    [&motion.from.0, &motion.to.0].into_iter().chain(links)
                });
        layers
            .chain(tracks)
            .filter(|item| !item.as_str().is_empty())
            .cloned()
            .collect()
    }

    /// Sets when each item it draws was first drawn ([`motion::ShownSince`]).
    pub(crate) fn set_shown(&mut self, shown: BTreeMap<ItemId, MediaTime>) {
        self.shown = shown;
    }

    /// When `item` was first drawn, if this shot knows.
    fn shown_at(&self, item: &ItemId) -> Option<MediaTime> {
        self.shown.get(item).copied()
    }

    /// Its items' audio modifiers, whose levels the render thread's follower sets once a
    /// tick.
    pub(crate) fn audio(&self) -> &crate::reactive::Bindings {
        &self.audio
    }

    /// The level of `item`'s audio modifier `modifier` this tick.
    fn heard(&self, item: &ItemId, modifier: &str) -> Option<f32> {
        self.audio.level(item, modifier)
    }

    /// Sets when each item's `triggered` modifiers were last fired ([`motion::Fired`]).
    pub(crate) fn set_fired(&mut self, fired: motion::Fired) {
        self.fired = fired;
    }

    /// What `item`'s `motion` adds at `at`, on its clocks as this shot knows them.
    fn motion_at(
        &self,
        item: &ItemId,
        motion: &[jstream_anim::Modifier],
        at: MediaTime,
    ) -> jstream_anim::Offsets {
        let amounts = self.audio.amounts(item);
        motion::offsets_scaled(
            motion,
            at,
            self.shown_at(item),
            self.fired.of(item),
            |id| self.heard(item, id),
            |id| crate::reactive::amount_of(amounts, id),
        )
    }

    /// What `item`'s modifier `modifier` makes of a setting's `own` value at `at`, alone,
    /// as an effect's or a source setting's drive reads it:
    /// `own` plus its value, or for a `replace` modifier the value it sets, pulled
    /// toward `own` by its amount.
    fn source_value(
        &self,
        item: &ItemId,
        modifier: &jstream_anim::Modifier,
        at: MediaTime,
        own: f64,
    ) -> f64 {
        let by = self.motion_at(item, std::slice::from_ref(modifier), at);
        let x = jstream_anim::Property::X;
        if modifier.replace {
            let own32 = own as f32;
            let set = by.base(x, own32);
            if set == own32 { own } else { f64::from(set) }
        } else {
            own + f64::from(by.x)
        }
    }

    /// Whether `item`'s modifier `modifier` paints a colour setting, with the colour it
    /// sets now.
    fn tint(&self, item: &ItemId, modifier: &jstream_anim::Modifier) -> crate::sourced::Tint {
        self.audio.tint(item, &modifier.id)
    }

    /// The modifiers `item` drives its source's settings with;
    /// empty for none.
    fn source_drives(
        &self,
        item: &ItemId,
    ) -> &[(jstream_protocol::MotionSetting, jstream_anim::Modifier)] {
        self.sourced.get(item).map_or(&[], |d| d)
    }

    /// `blended`, each chain a Move blends with its settings this frame, with
    /// the settings motion drives moved by their modifiers at `at`: on the
    /// blend for a chain that has one, else on the plan's. A chain whose driven settings
    /// all add 0 is left as it was.
    fn drive<'a>(
        &'a self,
        mut blended: Vec<(&'a ChainOwner, Vec<Settings>)>,
        at: MediaTime,
    ) -> Vec<(&'a ChainOwner, Vec<Settings>)> {
        for (owner, driven) in &self.driven {
            let Some(chain) = self.chains.get(owner) else {
                continue;
            };
            let value = |modifier: &jstream_anim::Modifier, own: f64| {
                self.source_value(&driven.item, modifier, at, own)
            };
            let tint = |modifier: &jstream_anim::Modifier| self.tint(&driven.item, modifier);
            match blended.iter_mut().find(|(o, _)| *o == owner) {
                Some((_, settings)) => {
                    if let Some(moved) = driven.settings(settings, |s| s, value, tint) {
                        *settings = moved;
                    }
                }
                // Read in place: settings are cloned only on a frame that moves one.
                None => {
                    if let Some(moved) =
                        driven.settings(&chain.filters, |f| &f.settings, value, tint)
                    {
                        blended.push((owner, moved));
                    }
                }
            }
        }
        blended
    }

    /// The settings chain `owner` draws with `at`, motion's included, for
    /// tests: `None` when the shot has no such chain.
    #[cfg(test)]
    pub(crate) fn drawn_settings(
        &self,
        owner: &ChainOwner,
        at: MediaTime,
    ) -> Option<Vec<Settings>> {
        let chain = self.chains.get(owner)?;
        Some(
            self.drive(Vec::new(), at)
                .into_iter()
                .find(|(o, _)| *o == owner)
                .map_or_else(|| chain.own_settings(), |(_, settings)| settings),
        )
    }

    /// The output stage's chains in this shot, for tests.
    #[cfg(test)]
    pub(crate) fn stage_chain(&self, owner: &ChainOwner) -> Option<&Chain> {
        self.stages.get(owner)
    }

    /// The output stage an output's frame of `mix` goes through: the mix's
    /// layer, the master chain over it and `owner`'s own chain, or `None` when neither
    /// chain runs, so the mix is drawn straight to the output as before.
    fn stage_of(&self, mix: Option<&VideoMixId>, owner: Option<&OutputId>) -> Option<Stage<'_>> {
        let master_owner = ChainOwner::Master(mix.cloned());
        let master = self.stages.get_key_value(&master_owner);
        let output = owner.and_then(|id| {
            self.stages
                .get_key_value(&ChainOwner::Output(id.clone()))
                // Drawn after this mix's master stage only: an output whose mix changed
                // since it started is drawn without it until its next start.
                .filter(|(_, chain)| match (&chain.input, master) {
                    (GpuKey::Filtered(read), Some(_)) => *read == master_owner,
                    (GpuKey::Mixed(read), None) => read.as_ref() == mix,
                    _ => false,
                })
        });
        if master.is_none() && output.is_none() {
            return None;
        }
        Some(Stage {
            mixed: GpuKey::Mixed(mix.cloned()),
            master,
            output,
        })
    }

    /// How many sources have a video chain in this shot, for tests.
    #[cfg(test)]
    pub(crate) fn chain_count(&self) -> usize {
        self.chains.len()
    }

    /// The effect-pack kinds this shot's chains draw, its sources', scenes' and items'
    /// and its master and output stages', which a GPU device loss while it is
    /// drawn is blamed on (#349).
    pub(crate) fn pack_kinds(&self) -> std::collections::BTreeSet<String> {
        self.chains
            .values()
            .chain(self.stages.values())
            .flat_map(|chain| chain.pack_kinds())
            .map(str::to_owned)
            .collect()
    }

    /// The video chain of `source_id` in this shot, for tests.
    #[cfg(test)]
    pub(crate) fn chain(&self, source_id: &SourceId) -> Option<&Chain> {
        self.chains.get(&ChainOwner::Source(source_id.clone()))
    }

    /// The video chain `scene` source `source_id` runs over scene `scene_id` where it
    /// places it, for tests.
    #[cfg(test)]
    pub(crate) fn placed_chain(&self, source_id: &SourceId, scene_id: &SceneId) -> Option<&Chain> {
        self.chains
            .get(&ChainOwner::Placed(source_id.clone(), scene_id.clone()))
    }

    /// The effects chain of item `item_id` as scene `scene_id` draws it, for tests.
    #[cfg(test)]
    pub(crate) fn item_chain(&self, scene_id: &SceneId, item_id: &ItemId) -> Option<&Chain> {
        self.chains
            .get(&ChainOwner::Item(scene_id.clone(), item_id.clone()))
    }

    /// The video chain of the scene `scene_id` in this shot, for tests.
    #[cfg(test)]
    pub(crate) fn scene_chain(&self, scene_id: &SceneId) -> Option<&Chain> {
        self.chains.get(&ChainOwner::Scene(scene_id.clone()))
    }

    /// The scenes the chain phase composites, with their depths, in order, for tests.
    #[cfg(test)]
    pub(crate) fn chain_passes(&self) -> Vec<(String, usize)> {
        self.chain_steps
            .iter()
            .filter_map(|step| match step {
                ChainStep::Pass(pass) => Some((pass.scene.to_string(), pass.depth)),
                _ => None,
            })
            .collect()
    }

    /// How many tracks the running transition draws, or `None` without one, for tests.
    #[cfg(test)]
    pub(crate) fn transition_tracks(&self) -> Option<usize> {
        self.transition.as_ref().map(|t| t.tracks.len())
    }

    /// Whether it draws the internal show scene over program, for tests.
    #[cfg(test)]
    pub(crate) fn draws_show(&self) -> bool {
        !self.show.is_empty()
    }

    /// The camera each of the running transition's tracks is seen through
    /// `elapsed_ms` into it, in drawing order, or `None` without one, for tests.
    #[cfg(test)]
    pub(crate) fn track_cameras(&self, elapsed_ms: f32) -> Option<Vec<Option<SceneCamera>>> {
        self.transition.as_ref().map(|t| {
            t.tracks
                .iter()
                .map(|(key, track, seen, _, _)| {
                    t.camera(&t.cameras, (key, track, *seen), elapsed_ms)
                })
                .collect()
        })
    }

    /// The camera scene `scene` glides through `elapsed_ms` into the Move it glides with,
    /// before its camera motion, or `None` when it doesn't glide, for tests.
    #[cfg(test)]
    pub(crate) fn gliding_camera(&self, scene: &SceneId, elapsed_ms: f32) -> Option<SceneCamera> {
        let glide = self.cameras.get(scene)?.glide.as_ref()?;
        glide.cameras.sky_camera(false, elapsed_ms)
    }

    /// Whether the running transition moves its held screen's camera as its shown
    /// scene's motion moves that scene's, or `None` without one, for tests.
    #[cfg(test)]
    pub(crate) fn held_camera_moves(&self) -> Option<bool> {
        self.transition.as_ref().map(|t| match &t.moves {
            (Some(from), Some(to)) => Arc::ptr_eq(from, to),
            _ => false,
        })
    }

    /// The running transition's two end cameras as a frame `elapsed_ms` into it moves
    /// them (`moving_cameras`), the end it leaves first, or `None` without one, for
    /// tests (#1797).
    #[cfg(test)]
    pub(crate) fn moved_end_cameras(
        &self,
        elapsed_ms: i64,
    ) -> Option<(Option<SceneCamera>, Option<SceneCamera>)> {
        struct NoCaptures;
        impl Captures for NoCaptures {
            fn frame(&self, _: &CaptureKey) -> Option<CaptureFrame<'_>> {
                None
            }
        }
        let transition = self.transition.as_ref()?;
        let start = transition.start;
        let elapsed = MediaTime::new(elapsed_ms, jstream_media::Timebase::MILLIS)
            .rescale(start.timebase(), Rounding::Nearest)
            .ok()?;
        let at = start.checked_add(elapsed).ok()?;
        let chains = Chains::default();
        let live = LiveParams::default();
        Some(moving_cameras((self, transition), &chains, at, (&live, &NoCaptures)).ends)
    }

    /// The cameras the sky backdrops of the running transition's ends, the scene it
    /// leaves's first, are seen through `elapsed_ms` into it, or `None` without one, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn sky_cameras(
        &self,
        elapsed_ms: f32,
    ) -> Option<(Option<SceneCamera>, Option<SceneCamera>)> {
        self.transition.as_ref().map(|t| {
            (
                t.cameras.sky_camera(true, elapsed_ms),
                t.cameras.sky_camera(false, elapsed_ms),
            )
        })
    }

    /// The settings each chain a running Move blends draws with `elapsed_ms` after its
    /// start, or `None` without a transition.
    #[cfg(test)]
    pub(crate) fn blended_effects(
        &self,
        elapsed_ms: f32,
    ) -> Option<Vec<(ChainOwner, Vec<Settings>)>> {
        let transition = self.transition.as_ref()?;
        Some(
            transition
                .blended_ms(elapsed_ms)
                .into_iter()
                .map(|(owner, settings)| (owner.clone(), settings))
                .collect(),
        )
    }

    /// The depth run each of the running transition's tracks sorts in, in drawing order,
    /// or `None` without one, for tests.
    #[cfg(test)]
    pub(crate) fn track_depth_runs(&self) -> Option<Vec<u32>> {
        self.transition.as_ref().map(|t| {
            t.tracks
                .iter()
                .map(|(_, track, seen, _, _)| t.cameras.depth_run(track, *seen))
                .collect()
        })
    }

    /// The running transition's tracks in drawing order, or `None` without one, for
    /// tests.
    #[cfg(test)]
    pub(crate) fn tracks(&self) -> Option<Vec<Track>> {
        self.transition.as_ref().map(|t| {
            t.tracks
                .iter()
                .map(|(_, track, _, _, _)| track.clone())
                .collect()
        })
    }

    /// The layers a transition moves inside a group's layer, each item
    /// with its track, ordered by the scene that holds them, for tests.
    #[cfg(test)]
    pub(crate) fn moving(&self) -> Vec<(ItemId, Track)> {
        self.scenes
            .values()
            .flatten()
            .filter_map(|p| p.moving.clone().map(|(_, track)| (p.item.clone(), track)))
            .collect()
    }

    /// What scene `id` places, bottom first: each item with its placement and opacity,
    /// or `None` when the shot doesn't draw the scene, for tests.
    #[cfg(test)]
    pub(crate) fn placed(&self, id: &SceneId) -> Option<Vec<(ItemId, Placement, f32)>> {
        self.scenes.get(id).map(|placed| {
            placed
                .iter()
                .map(|p| (p.item.clone(), p.placement, p.opacity))
                .collect()
        })
    }

    /// What the program pass of scene `id` draws at `at`, bottom first, with each
    /// item's motion and no live values: each item with its placement, crop
    /// and opacity, or `None` when no program pass draws the scene, for tests.
    #[cfg(test)]
    pub(crate) fn moved_at(
        &self,
        id: &SceneId,
        at: MediaTime,
    ) -> Option<Vec<(ItemId, Placement, Crop, f32)>> {
        let pass = self.passes.iter().find(|pass| pass.scene == *id)?;
        Some(
            pass.layers
                .iter()
                .map(|layer| {
                    let (item, modifiers) = &layer.motion.to;
                    let by = self.motion_at(item, modifiers, at);
                    let (placement, crop, opacity) =
                        motion::apply(&by, layer.placement, layer.crop, layer.opacity);
                    (layer.item.clone(), placement, crop, opacity)
                })
                .collect(),
        )
    }

    /// What autofocus measures for scene family `family`'s `camera` at `at`,
    /// for tests.
    #[cfg(test)]
    pub(crate) fn centre_distance(
        &self,
        family: &SceneId,
        camera: SceneCamera,
        at: MediaTime,
    ) -> Option<f64> {
        centre_distance(self, family, camera, at)
    }

    /// The running transition's tracks sampled `elapsed_ms` into it at `at`, with their
    /// motion and their 3D groups', in drawing order, or `None`
    /// without one, for tests.
    #[cfg(test)]
    pub(crate) fn tracks_moved_at(
        &self,
        elapsed_ms: f32,
        at: MediaTime,
    ) -> Option<Vec<Option<jstream_render::transition::Endpoint>>> {
        let canvas = canvas_size(self.canvas);
        let live = LiveParams::default();
        self.transition.as_ref().map(|t| {
            t.tracks
                .iter()
                .map(|(key, track, _, moved, groups)| {
                    sample_track(
                        self,
                        (key, track, moved, groups),
                        (elapsed_ms, canvas),
                        at,
                        &live,
                    )
                })
                .collect()
        })
    }

    /// When each item this shot draws was first drawn, for tests.
    #[cfg(test)]
    pub(crate) fn shown(&self) -> &BTreeMap<ItemId, MediaTime> {
        &self.shown
    }

    /// When `item`'s `triggered` modifier `id` was last fired, for tests.
    #[cfg(test)]
    pub(crate) fn fired_at(&self, item: &ItemId, id: &str) -> Option<MediaTime> {
        self.fired.of(item)?.at(id)
    }

    /// What scene `id` places, bottom first, as it is drawn with the live values in
    /// `live`: each item with its placement and crop, or `None` when the shot doesn't
    /// draw the scene, for tests.
    #[cfg(test)]
    pub(crate) fn drawn(
        &self,
        id: &SceneId,
        live: &LiveParams,
    ) -> Option<Vec<(ItemId, Placement, Crop)>> {
        self.scenes.get(id).map(|placed| {
            placed
                .iter()
                .map(|p| {
                    let (placement, crop) =
                        live.apply_to(&p.item, p.through.as_ref(), p.placement, p.crop);
                    (p.item.clone(), placement, crop)
                })
                .collect()
        })
    }
}

/// Two shots are equal when they draw the same thing: the passes and keys follow from
/// the rest.
impl PartialEq for Shot {
    fn eq(&self, other: &Self) -> bool {
        self.canvas == other.canvas
            && self.blending == other.blending
            && self.program == other.program
            && self.mixes == other.mixes
            && self.scenes == other.scenes
            && self.lights == other.lights
            && self.probes == other.probes
            && self.reflective == other.reflective
            && self.backgrounds == other.backgrounds
            && self.resolutions == other.resolutions
            && self.sizes == other.sizes
            && self.seen == other.seen
            && self.cameras == other.cameras
            && self.frames == other.frames
            && self.chains == other.chains
            && self.captures == other.captures
            && self.transition == other.transition
            && self.show == other.show
            && self.boxes == other.boxes
            && self.stages == other.stages
            && self.moves == other.moves
            && self.shown == other.shown
            && self.audio == other.audio
            && self.fired == other.fired
            // An edit to an effect modifier alone changes only this.
            && self.driven == other.driven
            // And an edit to a source modifier alone this.
            && self.sourced == other.sourced
            && self.tempo == other.tempo
            && self.features == other.features
            && self.maps == other.maps
    }
}

/// Copies `graph`'s first scene, as the program scene, and the scenes it nests, and
/// schedules them. Items show the frames in `frames`.
#[cfg(test)]
pub(crate) fn plan(graph: &Graph, frames: &BTreeMap<SourceId, Frame>) -> Shot {
    let show = graph.state().show_scene();
    let first = graph
        .state()
        .scenes()
        .iter()
        .map(|scene| scene.id())
        .find(|id| Some(*id) != show)
        .cloned();
    plan_with(
        graph,
        first.as_ref(),
        None,
        &mut |id| frames.get(id).map(|f| Look::frame(f.clone(), None)),
        &FilterAssets::default(),
    )
    .shot
}

/// What [`plan_program`] returns.
pub(crate) struct Planning {
    pub(crate) shot: Shot,
    /// When the shot should be planned again: the earliest time a frame it shows is
    /// replaced, or the running transition ends.
    pub(crate) wake: Option<MediaTime>,
    /// Whether the running transition it was given has ended, so the shot shows the
    /// program scene alone and the studio can let the transition go.
    pub(crate) finished: bool,
    /// How long the transition the shot draws lasts, in milliseconds from its start.
    pub(crate) end_ms: Option<f32>,
}

/// Copies the program scene `program`, the scene each `scene` video mix
/// shows, and the scenes they nest out of `graph`, and schedules them, asking `look`
/// what each source an item they reach places shows: its frame and when that frame is
/// next replaced, or what the pipeline captures for it. A video filter that reads an
/// asset gets it from `assets`, the ones loaded now.
///
/// With a `running` transition toward `program` that has not ended at `now`,
/// the shot draws the transition instead of the program scene: its tracks, planned from
/// what it starts from and the program scene as the collection holds them now, and the
/// nested scenes they show. A video mix that shows the program shows the transition too.
///
/// With `fades`, the internal show scene's items fading in or out on their own, apart
/// from `running` ([`ShowFade`]): each such item of the show scene carries its fade on
/// its layer, drawn on its way in or out over its pose, one going is planned until its
/// fade ends, and the plan wakes when each ends.
pub(crate) fn plan_program(
    graph: &Graph,
    program: Option<&SceneId>,
    (running, fades): (Option<(&Running, MediaTime)>, &ShowFades),
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Planning {
    plan_inner(graph, program, (running, fades), look, assets, true)
}

/// [`plan_program`] with no show scene item fading, for the tests.
#[cfg(test)]
pub(crate) fn plan_with(
    graph: &Graph,
    program: Option<&SceneId>,
    running: Option<(&Running, MediaTime)>,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Planning {
    plan_program(graph, program, (running, &ShowFades::new()), look, assets)
}

/// Copies the scene `scene_id` and the scenes it nests out of `graph` as the program
/// scene of a shot of its own, with no transition and no video mix, for a preview
/// stream of that scene. The preview thread captures the displays and
/// windows it shows itself; the program stage never reads this shot.
pub(crate) fn plan_scene(
    graph: &Graph,
    scene_id: &SceneId,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Planning {
    plan_inner(
        graph,
        Some(scene_id),
        (None, &ShowFades::new()),
        look,
        assets,
        false,
    )
}

/// The scene and item a source's preview stream draws it through, in a copy of the
/// collection, each with a number added while the collection holds that ID.
const SOURCE_SCENE: &str = "jstream-source-preview";
const SOURCE_ITEM: &str = "jstream-source-preview-item";

/// The copies of the collection [`plan_source`] plans each previewed source on, one per
/// source, each kept for the revision it was made at. The collection's state changes
/// only through [`Graph::apply`], which moves the revision on, so a re-plan at the same
/// revision (a new frame, an installed asset, a timed wake) reuses the copy instead of
/// copying the whole collection again under the engine's lock. A collection replaced
/// wholesale, not edited, is a new revision line: [`Self::clear`] forgets every copy.
/// Live values change what is drawn without an edit, so they too make the
/// copies again ([`Self::values_changed`]), or a source's preview would hold its filters'
/// settings until the gesture was committed.
#[derive(Default)]
pub(crate) struct SourceCopies {
    copies: BTreeMap<SourceId, SourceCopy>,
    /// Moved on each time the live values drawn over the collection change.
    values: u64,
    /// How many copies have been made, for the tests to tell a reuse from a rebuild.
    #[cfg(test)]
    built: usize,
}

/// One source's copy: the revision of the collection and the live values it was made
/// from, and the copy with the source's own scene added, or `None` when the copy
/// refused that scene (it is not tried again at that revision and values).
struct SourceCopy {
    rev: (Rev, u64),
    planned: Option<(Graph, SceneId)>,
}

impl SourceCopies {
    /// Lets go of the copies of the sources not in `previewed`.
    pub(crate) fn retain(&mut self, previewed: &BTreeSet<SourceId>) {
        self.copies.retain(|id, _| previewed.contains(id));
    }

    /// Forgets every copy, for a collection replaced rather than edited, whose
    /// revisions may repeat the old one's.
    pub(crate) fn clear(&mut self) {
        self.copies.clear();
    }

    /// Notes that the live values drawn over the collection changed, so the next plan
    /// of each source copies the collection as now drawn.
    pub(crate) fn values_changed(&mut self) {
        self.values = self.values.wrapping_add(1);
    }

    /// The copy of `graph` for `source_id` at `graph`'s revision and the current live
    /// values, made now if there is none yet.
    ///
    /// Kind changes don't move the revision: an effect pack's poll changes the graph's
    /// kinds (`Graph::with_kinds`, `without_kinds`) with no edit, so a copy can keep the
    /// kinds it was made with. That is safe only because planning reads a pack kind's
    /// effect from `assets.effects()`, never from the graph's kinds. A plan that read the
    /// kinds would need the copy made again when they change.
    fn copy(&mut self, graph: &Graph, source_id: &SourceId) -> Option<(&Graph, &SceneId)> {
        let rev = (graph.rev(), self.values);
        let stale = self
            .copies
            .get(source_id)
            .is_none_or(|copy| copy.rev != rev);
        if stale {
            #[cfg(test)]
            {
                self.built += 1;
            }
            let planned = source_copy(graph, source_id);
            self.copies
                .insert(source_id.clone(), SourceCopy { rev, planned });
        }
        self.copies
            .get(source_id)
            .and_then(|copy| copy.planned.as_ref())
            .map(|(graph, scene_id)| (graph, scene_id))
    }
}

/// Plans the source `source_id` alone, for a preview stream of it (a projector of the
/// source): on a copy of `graph`, one scene of its own whose one item places the source
/// over the whole canvas, as an item filling it would show it, so the source's own
/// filters draw and no item's do. Like [`plan_scene`], nothing here reaches the
/// collection or the program's plan. The copy comes from `copies`, made again only when
/// the collection's revision has moved on. `None` when the copy refuses the scene, which
/// a source the collection holds never makes it do.
pub(crate) fn plan_source(
    copies: &mut SourceCopies,
    graph: &Graph,
    source_id: &SourceId,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Option<Planning> {
    let (own, scene_id) = copies.copy(graph, source_id)?;
    Some(plan_inner(
        own,
        Some(scene_id),
        (None, &ShowFades::new()),
        look,
        assets,
        false,
    ))
}

/// A copy of `graph` with one scene added whose one item places `source_id` over the
/// whole canvas, and that scene: the scene and item IDs each get a number added while
/// the collection holds them.
fn source_copy(graph: &Graph, source_id: &SourceId) -> Option<(Graph, SceneId)> {
    let canvas = graph.state().canvas();
    let geometry = ItemGeometry::covering_canvas(canvas.width, canvas.height).ok()?;
    let mut scene_id = SceneId::new(SOURCE_SCENE);
    let mut n = 1;
    while graph.state().scene(&scene_id).is_some() {
        n += 1;
        scene_id = SceneId::new(format!("{SOURCE_SCENE}-{n}"));
    }
    let mut item_id = ItemId::new(SOURCE_ITEM);
    let mut n = 1;
    while graph.state().item(&item_id).is_some() {
        n += 1;
        item_id = ItemId::new(format!("{SOURCE_ITEM}-{n}"));
    }
    let mut own = graph.clone();
    let edits = [
        Edit::SceneCreate {
            scene_id: scene_id.clone(),
            name: "Source preview".into(),
            role: None,
        },
        Edit::ItemAdd {
            scene_id: scene_id.clone(),
            item_id,
            source_id: source_id.clone(),
            transform: None,
            geometry: Some(geometry),
            opacity: None,
            blend: None,
        },
    ];
    own.apply(&edits, None).ok()?;
    Some((own, scene_id))
}

/// [`plan_program`], drawing the scene each `scene` video mix shows when `mixes`.
fn plan_inner(
    graph: &Graph,
    program: Option<&SceneId>,
    (running, fades): (Option<(&Running, MediaTime)>, &ShowFades),
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
    mixes: bool,
) -> Planning {
    let state = graph.state();
    let program = program.cloned();
    let mut shot = Shot {
        canvas: state.canvas(),
        blending: state.blending(),
        program: program.clone(),
        tempo: assets.tempo().cloned(),
        features: assets.features(),
        ..Shot::default()
    };
    let mut planner = Planner {
        state,
        look,
        assets,
        wake: None,
        quiet: false,
        fades: None,
        glide: None,
        appearing: None,
        moves: Vec::new(),
    };
    let mut finished = running.is_some();
    let mut end_ms = None;
    if let Some((running, now)) =
        running.filter(|(running, _)| Some(&running.to) == program.as_ref())
    {
        let (planned, pairs) = planner.transition(running, &mut shot);
        let end = end_time(running.start, planned.end_ms);
        let glides = end
            .is_some_and(|end| now < end)
            .then(|| planner.moves_only_the_camera(running, &planned, &shot))
            .flatten();
        if let Some(fades) = glides {
            // Only the camera moves, and items only appear or go where they
            // are: the program scene is drawn as it is, with its chain,
            // through a camera that follows the Move's, those items fading in its pass.
            finished = false;
            end_ms = Some(planned.end_ms);
            let glide = CameraGlide {
                start: running.start,
                cameras: planner.track_cameras(running, pairs),
            };
            // Planned again from nothing: the transition's plan left frames, chains,
            // boxes and arrival pictures that the scene at rest plans its own way.
            shot = Shot {
                canvas: state.canvas(),
                blending: state.blending(),
                program: program.clone(),
                tempo: assets.tempo().cloned(),
                features: assets.features(),
                ..Shot::default()
            };
            planner.wake = end;
            // What the transition's plan worked out of the cameras' moves went into the
            // shot it left: this one records them again (#2054).
            planner.moves.clear();
            planner.glide = Some((running.to.clone(), Arc::new(glide)));
            planner.appearing = Some((running.to.clone(), fades));
        } else if end.is_some_and(|end| now < end) {
            finished = false;
            end_ms = Some(planned.end_ms);
            planner.wake = earliest(planner.wake, end);
            let mut blends = Vec::new();
            effect_blends(&planned.tracks, &shot.chains, &mut blends);
            for blend in &blends {
                widen(&mut shot, &blend.owner, &blend.from);
            }
            let whole = planned
                .tracks
                .iter()
                .filter(|(visual, _)| visual.is_whole_scene())
                .map(|(visual, _)| key(&visual.image, &shot))
                .collect();
            let tracks = planned
                .tracks
                .into_iter()
                .map(|(visual, track)| {
                    (
                        key(&visual.image, &shot),
                        track,
                        visual.seen,
                        visual.motion,
                        visual.groups,
                    )
                })
                .collect();
            let to = planner
                .background(&running.to)
                .unwrap_or(Color::TRANSPARENT);
            // What was on screen when a transition was cut short has no background of
            // its own: the shown scene's stands in.
            let from = match &running.from {
                transition::From::Scene(from) => planner.background(from),
                transition::From::OnScreen(_) => Some(to),
            };
            // What was on screen is held through its camera before its motion: within
            // one family (an item shown or hidden, or a keyframe placed, on program) the
            // family's motion moved it there, so it moves it here too, and the Move
            // starts from the camera the screen showed rather than gliding in from the
            // camera without it.
            let to_moves = planner.camera_moves(&running.to, &mut shot);
            let to_family = planner.family(&running.to);
            let moves = (
                match &running.from {
                    transition::From::Scene(from) => planner.camera_moves(from, &mut shot),
                    transition::From::OnScreen(_) if running.by_item => to_moves.clone(),
                    transition::From::OnScreen(_) => None,
                },
                to_moves,
            );
            let families = (
                match &running.from {
                    transition::From::Scene(from) => planner.family(from),
                    transition::From::OnScreen(_) if running.by_item => to_family.clone(),
                    transition::From::OnScreen(_) => None,
                },
                to_family,
            );
            shot.transition = Some(Transitioning {
                start: running.start,
                tracks,
                backgrounds: (from.unwrap_or(Color::TRANSPARENT), to),
                cameras: planner.track_cameras(running, pairs),
                moves,
                families,
                skies: (
                    match &running.from {
                        transition::From::Scene(from) => Some(from.clone()),
                        transition::From::OnScreen(_) => None,
                    },
                    Some(running.to.clone()),
                ),
                blends,
                end_ms: planned.end_ms,
                whole,
            });
            shot.passes = schedule_tracks(&shot);
        } else {
            // Ended: plan the program scene alone, without the transition's leftovers.
            shot.scenes.clear();
            shot.frames.clear();
            shot.chains.clear();
            // An item's box goes with its chain: a box left over would be found again
            // without its effects' chain being planned (#960).
            shot.boxes.clear();
            planner.wake = None;
            // A follow camera's moves placed its chain and wake, cleared with the rest.
            planner.moves.clear();
        }
    }
    if shot.transition.is_none()
        && let Some(id) = &program
    {
        let mut path = BTreeSet::new();
        planner.collect(id, &mut shot, &mut path);
        shot.passes = schedule(&shot, id);
    }
    for mix in state.video_mixes().filter(|_| mixes) {
        if let Some(scene_id) = mix.mix().scene() {
            shot.mixes.insert(mix.id().clone(), scene_id.clone());
        }
    }
    let roots: BTreeSet<SceneId> = shot
        .mixes
        .values()
        // While a transition replaces the program pass, a mix of the program scene
        // draws that scene from passes of its own.
        .filter(|scene| shot.transition.is_some() || Some(*scene) != program.as_ref())
        .cloned()
        .collect();
    for root in roots {
        let mut path = BTreeSet::new();
        planner.collect(&root, &mut shot, &mut path);
        let passes = schedule(&shot, &root);
        shot.mix_passes.insert(root, passes);
    }
    // The show scene over program, for every output: only when it shows something, so
    // a frame without overlays is drawn as it always was. A shot of one scene alone
    // (`mixes` false: a preview stream) never draws it.
    if mixes
        && let Some(show) = state.show_scene()
        && program.as_ref() != Some(show)
    {
        let mut path = BTreeSet::new();
        planner.fades = Some((show, fades));
        planner.collect(show, &mut shot, &mut path);
        planner.fades = None;
        let passes = schedule(&shot, show);
        if passes.last().is_some_and(|root| !root.layers.is_empty()) {
            shot.show = passes;
        }
    }
    shot.uploads = shot
        .frames
        .keys()
        .map(|id| (GpuKey::Frame(id.clone()), id.clone()))
        .collect();
    shot.captures = match &shot.transition {
        Some(transition) => placed_captures(shot.passes.iter())
            .chain(transition.tracks.iter().filter_map(|(key, ..)| match key {
                GpuKey::Capture(spec) => Some(spec.clone()),
                _ => None,
            }))
            .collect(),
        None => captures(&shot.passes),
    };
    shot.captures.extend(placed_captures(
        shot.mix_passes.values().flatten().chain(&shot.show),
    ));
    // An item's effects read what the item shows, though the layers show their output.
    shot.captures
        .extend(shot.boxes.values().filter_map(|boxed| match &boxed.source {
            SourceRef::Capture(spec) => Some(spec.clone()),
            _ => None,
        }));
    // A chain over a capture reads it, though the layers show the chain's output.
    shot.captures
        .extend(shot.chains.values().filter_map(|chain| match &chain.input {
            GpuKey::Capture(spec) => Some(spec.clone()),
            _ => None,
        }));
    // A model's texture or reflection reads a capture though no layer shows it.
    shot.captures.extend(
        shot.maps
            .values()
            .flat_map(ModelMaps::all)
            .filter_map(|map| match map {
                SourceRef::Capture(spec) => Some(spec.clone()),
                _ => None,
            }),
    );
    shot.chain_steps = schedule_chains(&shot);
    let read = placed_captures(shot.chain_steps.iter().filter_map(|step| match step {
        ChainStep::Pass(pass) => Some(&**pass),
        ChainStep::Run(_) | ChainStep::Box(_) => None,
    }))
    .collect::<Vec<_>>();
    shot.captures.extend(read);
    see_nested(&mut shot);
    if mixes {
        shot.stages = plan_stages(state, assets);
    }
    shot.moves = shot.has_motion();
    Planning {
        shot,
        wake: planner.wake,
        finished,
        end_ms,
    }
}

/// Works out [`Shot::seen`]: each 3D scene with a resolution or a size of its
/// own that only nested passes draw (a scene, video mix, filter, model texture or
/// reflection that places it), not the program, a mix's scene, the show scene or a
/// running transition's ends. Its models' own layers then hold its pixels, as its pass
/// does, so they are placed in them as they are in the canvas's.
fn see_nested(shot: &mut Shot) {
    let mut whole: BTreeSet<&SceneId> = shot.program.iter().chain(shot.mixes.values()).collect();
    if let Some(transition) = &shot.transition {
        let (from, to) = &transition.families;
        whole.extend(from.iter().chain(to));
    }
    let mut nested = BTreeSet::new();
    let chained = shot.chain_steps.iter().filter_map(|step| match step {
        ChainStep::Pass(pass) => Some(&**pass),
        ChainStep::Run(_) | ChainStep::Box(_) => None,
    });
    for pass in shot.drawn_passes().chain(chained) {
        match pass.key {
            // A scene's composite for its chain is drawn once, wherever it is placed.
            GpuKey::Composite(_) => nested.insert(&pass.scene),
            GpuKey::Layer(_, depth) if depth > 0 => nested.insert(&pass.scene),
            _ => whole.insert(&pass.scene),
        };
    }
    let Ok(canvas) = shot.canvas() else {
        return;
    };
    let seen: BTreeMap<SceneId, OwnPixels> = nested
        .into_iter()
        .filter(|scene| !whole.contains(scene) && shot.cameras.contains_key(*scene))
        .filter_map(|scene| {
            let size = shot.sizes.get(scene).copied();
            let asked = shot.resolutions.get(scene).copied().or(size)?;
            let seen = OwnPixels::new(shot.canvas, size.unwrap_or(canvas), asked)?;
            Some((scene.clone(), seen))
        })
        .collect();
    for (owner, boxed) in &mut shot.boxes {
        let ChainOwner::Item(scene, _) = owner else {
            continue;
        };
        if let Some(seen) = seen.get(scene).filter(|_| boxed.boxed.model)
            && let Some(over) = Boxed::over_canvas(seen.canvas(), boxed.boxed.input)
        {
            boxed.boxed = Boxed {
                model: true,
                ..over
            };
        }
    }
    shot.seen = seen;
}

/// The output stage's video chains: the master stage's over the program and
/// over each video mix, when it has an enabled filter, and each output's own over what
/// the master stage made of the mix it shows ([`shown_mix`]), as its encoder session is
/// keyed (`engine::encode_key`).
fn plan_stages(state: &State, assets: &FilterAssets) -> BTreeMap<ChainOwner, Chain> {
    let master = state.master().chain(FilterChain::Video);
    let mut stages = BTreeMap::new();
    let mixes = std::iter::once(None).chain(state.video_mixes().map(|mix| Some(mix.id().clone())));
    for mix in mixes {
        let owner = ChainOwner::Master(mix.clone());
        if let Some(chain) = Chain::of_filters(&owner, master, GpuKey::Mixed(mix), assets) {
            stages.insert(owner, chain);
        }
    }
    for output in state.outputs() {
        let mix = shown_mix(state, output);
        let master_owner = ChainOwner::Master(mix.clone());
        let input = if stages.contains_key(&master_owner) {
            GpuKey::Filtered(master_owner)
        } else {
            GpuKey::Mixed(mix)
        };
        let owner = ChainOwner::Output(output.id().clone());
        let filters = output.filters().chain(FilterChain::Video);
        if let Some(chain) = Chain::of_filters(&owner, filters, input, assets) {
            stages.insert(owner, chain);
        }
    }
    stages
}

/// The video mix an output's frames are drawn from, as its encoder session is keyed
/// (`engine::encode_key`) and its output stage planned ([`plan_stages`]): its mix if the
/// collection has it, else the program (`None`). A virtual camera always shows the
/// program at the canvas size, whatever mix it names (#1006).
pub(crate) fn shown_mix(state: &State, output: &GraphOutput) -> Option<VideoMixId> {
    if matches!(output.kind(), OutputKind::VirtualCam) {
        return None;
    }
    output
        .video_mix()
        .filter(|id| state.video_mix(id).is_some())
        .cloned()
}

/// What is on screen at `now` while `running` runs toward `program`, as the starting
/// point of a switch that retargets it: the items its tracks still draw
/// then, sampled with the function the render thread draws them with.
pub(crate) fn on_screen(
    graph: &Graph,
    running: &Running,
    now: MediaTime,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Vec<Visual> {
    on_screen_until_end(graph, running, now, look, assets, false).unwrap_or_default()
}

/// [`on_screen`] while `running` still runs at `now`; `None` once it has ended, though
/// no plan has let it go yet ([`Planning::finished`]). A switch then starts from the
/// program scene itself, which is all that is on screen: what an ended transition
/// leaves is the scene at rest, and taken from the screen it would be its tracks, a
/// whole scene's picture among them, seen through no camera (#1598, #1632).
pub(crate) fn still_on_screen(
    graph: &Graph,
    running: &Running,
    now: MediaTime,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Option<Vec<Visual>> {
    on_screen_until_end(graph, running, now, look, assets, true)
}

/// The fades still running at `now` of `running`, an in-place Move that draws the
/// program scene as it is: what another item's show or hide that cuts it short
/// carries on. Empty when it has ended; `None` when it is drawn track by track, so the
/// next one must be too, to go on from where its items are.
pub(crate) fn glide_fades(
    graph: &Graph,
    running: &Running,
    now: MediaTime,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
) -> Option<ShowFades> {
    let state = graph.state();
    let mut shot = Shot {
        canvas: state.canvas(),
        ..Shot::default()
    };
    let mut planner = Planner {
        state,
        look,
        assets,
        wake: None,
        quiet: false,
        fades: None,
        glide: None,
        appearing: None,
        moves: Vec::new(),
    };
    let (planned, _) = planner.transition(running, &mut shot);
    if end_time(running.start, planned.end_ms).is_none_or(|end| now >= end) {
        return Some(ShowFades::new());
    }
    let mut fades = planner.moves_only_the_camera(running, &planned, &shot)?;
    fades.retain(|_, fade| !fade.ended(now));
    Some(fades)
}

fn on_screen_until_end(
    graph: &Graph,
    running: &Running,
    now: MediaTime,
    look: &mut LookUp<'_>,
    assets: &FilterAssets,
    until_end: bool,
) -> Option<Vec<Visual>> {
    let state = graph.state();
    let mut shot = Shot {
        canvas: state.canvas(),
        ..Shot::default()
    };
    let mut planner = Planner {
        state,
        look,
        assets,
        wake: None,
        quiet: false,
        fades: None,
        glide: None,
        appearing: None,
        moves: Vec::new(),
    };
    let (planned, pairs) = planner.transition(running, &mut shot);
    // Ended as [`plan_program`] finds it.
    if until_end && end_time(running.start, planned.end_ms).is_none_or(|end| now >= end) {
        return None;
    }
    let cameras = planner.track_cameras(running, pairs);
    let elapsed_ms = running.elapsed_ms(now);
    let planner = &planner;
    Some(
        planned.on_screen_seen(elapsed_ms, canvas_size(state.canvas()), |visual, track| {
            let camera = match &visual.image {
                // A whole scene's picture is drawn flat, already seen through its own
                // scene's camera: what a Move from it moves
                // from, not the framing camera of a 2D side.
                SourceRef::Scene(scene) if visual.is_whole_scene() => planner
                    .camera(scene)
                    .and_then(|camera| camera.placed(state.canvas())),
                _ => cameras.camera(track, visual.seen, elapsed_ms),
            };
            Seen::Held {
                camera,
                depth_run: cameras.depth_run(track, visual.seen),
            }
        }),
    )
}

fn canvas_size(canvas: Canvas) -> [f32; 2] {
    [canvas.width as f32, canvas.height as f32]
}

/// The size a planned scene's picture is: the canvas, through the scene's chain when it
/// has one.
fn scene_size(out: &Shot, scene: &SceneId, canvas: Canvas) -> [u32; 2] {
    let (width, height) = match out.chains.get(&ChainOwner::Scene(scene.clone())) {
        Some(chain) => chain.output_size(canvas.width, canvas.height),
        None => (canvas.width, canvas.height),
    };
    [width, height]
}

/// The size source `id`'s planned chain draws for its frame. `None` when either isn't
/// in the shot.
fn filtered_size(out: &Shot, id: &SourceId) -> Option<[u32; 2]> {
    let chain = out.chains.get(&ChainOwner::Source(id.clone()))?;
    let [width, height] = out.frames.get(id)?.extent;
    let (width, height) = chain.output_size(width, height);
    Some([width, height])
}

/// The size `scene` source `id`'s chain draws over `scene`: the scene's
/// picture, through the chain.
fn placed_size(out: &Shot, id: &SourceId, scene: &SceneId, canvas: Canvas) -> [u32; 2] {
    let [width, height] = scene_size(out, scene, canvas);
    let owner = ChainOwner::Placed(id.clone(), scene.clone());
    let (width, height) = out
        .chains
        .get(&owner)
        .map_or((width, height), |chain| chain.output_size(width, height));
    [width, height]
}

/// When a transition that started at `start` and lasts `end_ms` ends, on the same clock.
fn end_time(start: MediaTime, end_ms: f32) -> Option<MediaTime> {
    let ms = MediaTime::new(
        end_ms.ceil() as i64,
        jstream_media::Timebase::new(1, 1000).ok()?,
    );
    let ms = ms.rescale(start.timebase(), Rounding::Up).ok()?;
    start.checked_add(ms).ok()
}

pub(crate) fn earliest(wake: Option<MediaTime>, at: Option<MediaTime>) -> Option<MediaTime> {
    match (wake, at) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The cached image a visual shows: a frame's upload, the capture's, a nested scene's
/// layer one level below the program, or its chain's output when `shot` runs one.
fn key(image: &SourceRef, shot: &Shot) -> GpuKey {
    match image {
        SourceRef::Frame(id) => GpuKey::Frame(id.clone()),
        SourceRef::Capture(spec) => GpuKey::Capture(spec.clone()),
        SourceRef::Scene(id) => {
            let owner = ChainOwner::Scene(id.clone());
            if shot.chains.contains_key(&owner) {
                GpuKey::Filtered(owner)
            } else {
                GpuKey::Layer(id.clone(), 1)
            }
        }
        SourceRef::Filtered(id) => GpuKey::Filtered(ChainOwner::Source(id.clone())),
        SourceRef::Placed(id, scene) => {
            GpuKey::Filtered(ChainOwner::Placed(id.clone(), scene.clone()))
        }
        SourceRef::Boxed(scene, item) => {
            let owner = ChainOwner::Item(scene.clone(), item.clone());
            // A model's layer with no effects is shown as drawn, or as its
            // source's filters drew over it.
            if shot.chains.contains_key(&owner) {
                GpuKey::Filtered(owner)
            } else if let Some(shown) = shot.shown_chain(&owner) {
                GpuKey::Filtered(shown)
            } else {
                GpuKey::ItemBox(scene.clone(), item.clone())
            }
        }
    }
}

/// The passes a transition shot draws before its tracks: every nested scene a track
/// shows, at depth 1, and the scenes they nest. A scene with a chain is drawn before
/// any mix, with the chains ([`schedule_chains`]).
fn schedule_tracks(shot: &Shot) -> Vec<Pass> {
    let mut passes = Vec::new();
    let mut done = BTreeSet::new();
    let mut path = BTreeSet::new();
    for (key, ..) in shot.transition.iter().flat_map(|t| &t.tracks) {
        if let GpuKey::Layer(scene, depth) = key {
            visit(shot, scene, *depth, &mut path, &mut done, &mut passes);
        }
    }
    passes
}

/// What the passes place from the pipeline's capture, or the primary display, which
/// fills the output, without a program scene.
fn captures(passes: &[Pass]) -> BTreeSet<CaptureKey> {
    if passes.is_empty() {
        return BTreeSet::from([CaptureKey::primary()]);
    }
    placed_captures(passes.iter()).collect()
}

/// What `passes` place from the pipeline's capture.
fn placed_captures<'a>(
    passes: impl Iterator<Item = &'a Pass> + 'a,
) -> impl Iterator<Item = CaptureKey> + 'a {
    passes
        .flat_map(|pass| &pass.layers)
        .filter_map(|layer| match &layer.image {
            GpuKey::Capture(spec) => Some(spec.clone()),
            _ => None,
        })
}

/// What a source shows, as [`plan_program`] asks for it.
pub(crate) enum Look {
    /// Its frame now, and when that frame is next replaced.
    Frame(Box<Frame>, Option<MediaTime>),
    /// What the output pipeline captures for it.
    Capture(CaptureKey),
}

impl Look {
    /// [`Look::Frame`]: `frame`, next replaced at `next`.
    pub(crate) fn frame(frame: Frame, next: Option<MediaTime>) -> Self {
        Self::Frame(Box::new(frame), next)
    }
}

/// What [`plan_program`] asks for each source it reaches; `None` shows nothing.
pub(crate) type LookUp<'a> = dyn FnMut(&SourceId) -> Option<Look> + 'a;

/// A scene, and whether it was planned quiet: what [`Planner::camera_moves`] keeps its
/// answer by.
type KeptMovesKey = (SceneId, bool);

struct Planner<'a, 'f> {
    state: &'a State,
    look: &'f mut LookUp<'f>,
    /// The assets loaded for video filters.
    assets: &'a FilterAssets,
    /// The earliest time a frame in the shot is replaced.
    wake: Option<MediaTime>,
    /// Plans without reaching any source: set while a Move's
    /// `via` stops are planned, which are read only for their values, so a source only
    /// a stop shows isn't shown, heard or woken by `look`.
    quiet: bool,
    /// The show scene and its items fading on their own, set while it is planned.
    fades: Option<(&'a SceneId, &'a ShowFades)>,
    /// The scene whose camera glides, and along what, while a Move moves only its
    /// camera: the scene the Move goes to, which a mix of that scene shares.
    /// Another scene of its family a mix shows keeps its own camera.
    glide: Option<(SceneId, Arc<CameraGlide>)>,
    /// The program scene and its items that appear or go where they are, while a Move
    /// that draws it as it is runs: each fades in the scene's own pass as
    /// its track would draw it.
    appearing: Option<(SceneId, ShowFades)>,
    /// What moves each scene's camera ([`Self::camera_moves`]), by the scene and whether
    /// it was planned [`Self::quiet`]: worked out once a plan, though every model and lit
    /// card of the scene asks (#2054).
    moves: Vec<(KeptMovesKey, Option<Arc<CameraMoves>>)>,
}

impl<'a> Planner<'a, '_> {
    /// The fade of `item_id` when it is an item of the show scene's own pass, or of the
    /// program scene's while a Move draws it as it is, placed from the scene
    /// itself (never through a 3D group), and fading on its own; its end wakes the
    /// plan, which then plans the item at rest.
    fn fading(&mut self, scene: &SceneId, from: &SceneId, item_id: &ItemId) -> Option<ShowFade> {
        let show = self.fades;
        let appearing = self.appearing.as_ref().map(|(scene, fades)| (scene, fades));
        let fade = [show, appearing]
            .into_iter()
            .flatten()
            .find(|(owner, _)| scene == *owner && from == *owner)
            .and_then(|(_, fades)| fades.get(item_id).copied())?;
        self.wake = earliest(self.wake, end_time(fade.start, fade.end_ms()));
        Some(fade)
    }

    /// The scene a planned ID draws, and the keyframe scene whose overrides its items
    /// show: a scene of the collection, a keyframe scene of its own, or a group's
    /// [`view_id`] through a keyframe scene.
    fn drawn(&self, id: &SceneId) -> Option<(&'a GraphScene, Option<&'a GraphScene>)> {
        let state = self.state;
        if let Some(scene) = state.scene(id) {
            return Some((scene, scene.variant_of().is_some().then_some(scene)));
        }
        let (group, keyframe) = view_of(id)?;
        Some((state.scene(&group)?, Some(state.scene(&keyframe)?)))
    }

    /// The items the planned scene `id` draws, bottom first, at their effective values.
    fn items_of(&self, id: &SceneId) -> Vec<std::borrow::Cow<'a, GraphItem>> {
        match self.drawn(id) {
            Some((scene, Some(keyframe))) if scene.variant_of().is_none() => {
                State::items_through(scene, keyframe)
            }
            Some((scene, _)) => self.state.shown_items(scene),
            None => Vec::new(),
        }
    }

    /// The ID to plan scene `scene_id` under, placed by an item of a scene drawn
    /// through `keyframe`: the group's view when the keyframe overrides one of its
    /// children, at any depth; else its view through the keyframe scene
    /// its placements draw it through, when it has one (keyframe tracks);
    /// else the scene itself.
    fn nested(&self, keyframe: Option<&GraphScene>, scene_id: &SceneId) -> SceneId {
        let state = self.state;
        if let Some(keyframe) = keyframe {
            let group = state
                .scene(scene_id)
                .is_some_and(|scene| scene.role() == SceneRole::Group);
            let view = view_id(scene_id, keyframe.id());
            if group && state.overrides_within(keyframe, scene_id) && state.scene(&view).is_none() {
                return view;
            }
        }
        match state.placed_keyframe(scene_id) {
            Some(placed) => {
                let view = view_id(scene_id, placed.id());
                if state.scene(&view).is_none() {
                    view
                } else {
                    scene_id.clone()
                }
            }
            None => scene_id.clone(),
        }
    }

    /// The camera the planned scene `id` draws through, if it is a 3D scene:
    /// its own, or a keyframe scene's parent's where it has no override.
    ///
    /// A keyframe scene always has one, even of a 2D parent, so that a live camera on
    /// the parent reaches it.
    fn camera(&self, id: &SceneId) -> Option<PassCamera> {
        let (scene, _) = self.drawn(id)?;
        let own = scene.camera().copied();
        let parent = scene.variant_of().map(|parent| {
            let committed = self
                .state
                .scene(parent)
                .and_then(|parent| parent.camera().copied());
            (parent.clone(), committed)
        });
        // A follow camera on a scene with no camera of its own supplies the framing
        // camera, so the scene draws as it does in 2D until the pointer moves it.
        let family = scene.variant_of().unwrap_or(scene.id()).clone();
        let supplied = self
            .state
            .scene(&family)
            .and_then(|family| family.camera_follow())
            .map(|_| SceneCamera::framing(self.state.canvas()));
        let glide = self
            .glide
            .as_ref()
            .filter(|(glides, _)| glides == id)
            .map(|(_, glide)| Arc::clone(glide));
        (own.is_some() || parent.is_some() || supplied.is_some()).then_some(PassCamera {
            own,
            parent,
            supplied,
            moves: None,
            family,
            scene: id.clone(),
            anchor: groups::anchor_of(self.state, scene),
            glide,
        })
    }

    /// The scene family of the planned scene `id`: its parent for a keyframe scene,
    /// else itself.
    fn family(&self, id: &SceneId) -> Option<SceneId> {
        let (scene, _) = self.drawn(id)?;
        Some(scene.variant_of().unwrap_or(scene.id()).clone())
    }

    /// The camera motion and follow camera of the planned scene `id`'s family,
    /// `None` when it has neither. The followed item is the one the scene
    /// draws, at its effective geometry, and its capture the one the shot places for it.
    fn camera_moves(&mut self, id: &SceneId, out: &mut Shot) -> Option<Arc<CameraMoves>> {
        let key = (id.clone(), self.quiet);
        if let Some((_, moves)) = self.moves.iter().find(|(k, _)| *k == key) {
            return moves.clone();
        }
        let moves = self.work_out_camera_moves(id, out);
        self.moves.push((key, moves.clone()));
        moves
    }

    fn work_out_camera_moves(&mut self, id: &SceneId, out: &mut Shot) -> Option<Arc<CameraMoves>> {
        let state = self.state;
        let (scene, _) = self.drawn(id)?;
        let family = scene.variant_of().unwrap_or(scene.id()).clone();
        let parent = state.scene(&family)?;
        let motion = CameraMotion::of(parent.camera_motion());
        let follow = parent.camera_follow();
        if motion.is_still() && follow.is_none() {
            return None;
        }
        // Its controllers and live data follow as an item's do.
        out.audio.record_camera(
            &family,
            parent.camera_motion(),
            self.assets.tempo().map(|tempo| tempo.0.as_ref()),
            self.assets.data(),
        );
        let follow = follow.and_then(|follow| {
            let item = self
                .items_of(id)
                .into_iter()
                .find(|item| item.id() == &follow.item_id)?;
            let GraphPlacement::Geometry(geometry) = item.placement() else {
                return None;
            };
            let c = item.crop();
            let capture = state.source(item.source_id()).and_then(|source| {
                match self.shown(source, out)? {
                    SourceRef::Capture(spec) => Some(spec),
                    SourceRef::Filtered(source) => {
                        match &out.chains.get(&ChainOwner::Source(source))?.input {
                            GpuKey::Capture(spec) => Some(spec.clone()),
                            _ => None,
                        }
                    }
                    _ => None,
                }
            });
            Some(FollowPlan::new(
                follow,
                geometry,
                [c.left, c.top, c.right, c.bottom],
                capture,
            ))
        });
        Some(Arc::new(CameraMoves {
            family,
            motion,
            follow,
        }))
    }

    /// The cameras `running`'s tracks are seen through.
    /// The cameras `running`'s tracks are seen through. `pairs` is whether it moves
    /// ([`Self::transition`]'s answer): a Move between a 2D side and a 3D one sees the 2D
    /// side through the framing camera, which draws it as 2D does.
    fn track_cameras(&self, running: &Running, pairs: bool) -> TrackCameras {
        let canvas = self.state.canvas();
        let committed = |id: &SceneId| self.camera(id).and_then(|camera| camera.placed(canvas));
        let ends = self.move_ends(running);
        let ends = match ends {
            (None, Some(_)) | (Some(_), None) if pairs => {
                let framing = SceneCamera::framing(self.state.canvas());
                (ends.0.or(Some(framing)), ends.1.or(Some(framing)))
            }
            ends => ends,
        };
        // A path's stops, only where the Move moves within a
        // family and has a camera to move.
        let via = if pairs && running.by_item && ends.0.is_some() && ends.1.is_some() {
            let framing = SceneCamera::framing(self.state.canvas());
            Via::new(
                running
                    .via
                    .iter()
                    .filter(|id| self.drawn(id).is_some())
                    .map(|id| committed(id).unwrap_or(framing)),
            )
        } else {
            Via::NONE
        };
        TrackCameras {
            ends,
            overlay: running
                .run
                .stinger
                .as_ref()
                .and_then(|stinger| stinger.scene.as_ref())
                .and_then(committed),
            timing: Timing {
                delay_ms: 0.0,
                duration_ms: running.run.duration_ms as f32,
                easing: running.run.easing,
            },
            pairs,
            overlay_run: match &running.from {
                From::OnScreen(visuals) => visuals
                    .iter()
                    .filter_map(|visual| match visual.seen {
                        Seen::Held { depth_run, .. } => Some(depth_run),
                        Seen::AsPlanned => None,
                    })
                    .max()
                    .map_or(1, |run| run.saturating_add(1)),
                From::Scene(_) => 1,
            },
            via,
            orbit: running.run.orbit,
        }
    }

    /// The background the planned scene `id` draws under its items, if it has one: a
    /// keyframe scene shows its parent's, and a group none, since it is drawn in the
    /// scene that holds it.
    fn background(&self, id: &SceneId) -> Option<Color> {
        let (scene, _) = self.drawn(id)?;
        if scene.role() == SceneRole::Group {
            return None;
        }
        let scene = scene
            .variant_of()
            .and_then(|parent| self.state.scene(parent))
            .unwrap_or(scene);
        scene.options().background_rgba().map(Color::from_rgba8)
    }

    /// The pixels the planned scene `id` is drawn with where it is nested, if it has a
    /// resolution of its own: a keyframe scene's parent's.
    fn resolution(&self, id: &SceneId) -> Option<FrameSize> {
        self.parents_option(id, |options| options.resolution)
    }

    /// The own size of the planned scene `id`, if it has one: a keyframe
    /// scene's parent's.
    fn own_size(&self, id: &SceneId) -> Option<FrameSize> {
        self.parents_option(id, |options| options.size)
    }

    /// A size option of the planned scene `id`, as `option` reads it from its options:
    /// a keyframe scene's parent's.
    fn parents_option(
        &self,
        id: &SceneId,
        option: impl Fn(&jstream_protocol::SceneOptions) -> Option<jstream_protocol::PixelSize>,
    ) -> Option<FrameSize> {
        let (scene, _) = self.drawn(id)?;
        let scene = scene
            .variant_of()
            .and_then(|parent| self.state.scene(parent))
            .unwrap_or(scene);
        let size = option(scene.options())?;
        FrameSize::new(size.width, size.height).ok()
    }

    /// Whether the planned scene `id`'s surfaces reflect each other:
    /// its parent's option for a keyframe scene.
    fn reflective(&self, id: &SceneId) -> bool {
        let Some((scene, _)) = self.drawn(id) else {
            return false;
        };
        scene
            .variant_of()
            .and_then(|parent| self.state.scene(parent))
            .unwrap_or(scene)
            .options()
            .reflections
    }

    /// The keyframe scene whose overrides the planned scene `id` shows, if any.
    fn keyframe_of(&self, id: &SceneId) -> Option<&'a GraphScene> {
        self.drawn(id).and_then(|(_, keyframe)| keyframe)
    }

    /// Plans `running`: what it starts from, paired with the program scene's items. The
    /// frames and nested scenes either side shows go into `out`.
    ///
    /// Within a family, a group that moves as one item carries its children's tracks
    /// inside its layer, from their values on one side to those on the other,
    /// and is drawn from a scene of the shot that holds them.
    /// The committed cameras `running` moves between: what was on screen's, and the
    /// shown scene's, `None` for a 2D side.
    fn move_ends(&self, running: &Running) -> (Option<SceneCamera>, Option<SceneCamera>) {
        let committed = self
            .camera(&running.to)
            .and_then(|camera| camera.placed(self.state.canvas()));
        (running.from_camera, committed)
    }

    /// Whether every one of `visuals`, the 2D side of a Move into or out of 3D, draws the
    /// same through the framing camera as in 2D: flat, with no tilt, turn or
    /// depth, and not a billboard. A tilted item's own perspective projects about its own
    /// centre, the camera about the canvas's, so even at the framing camera's focal
    /// length an item off the centre would jump; and a billboard, flat in 2D, turns to
    /// face any camera.
    fn framed_alike(visuals: &[Visual]) -> bool {
        visuals.iter().all(|visual| {
            let g = &visual.at.geometry;
            g.tilt_deg.get() == 0.0
                && g.turn_deg.get() == 0.0
                && g.depth_px.get() == 0.0
                && !g.billboard
        })
    }

    /// Whether `running`, planned as `planned` into `out`, moves nothing but the camera
    /// within a 3D scene's family whose scene has a video chain: a Move
    /// within the family ([`Self::moves_within_3d_family`]) whose every track is an item
    /// staying where it is (or, for one that can't glide, going and coming back the
    /// same), or one of the scene's own items appearing or going on its own where the
    /// shown scene places it, with no effect to blend, and whose camera rides
    /// with no 3D group. Such a Move is drawn as the scene itself, chain and all,
    /// through a gliding camera, rather than track by track with its chain paused.
    /// `Some` gives the items that appear or go, each with its fade, which
    /// its layer in the scene's pass samples as its track would; `None` when the Move
    /// is drawn track by track.
    fn moves_only_the_camera(
        &self,
        running: &Running,
        planned: &Planned,
        out: &Shot,
    ) -> Option<ShowFades> {
        // An item that can't glide (one whose effects cover the canvas) goes and comes
        // back: still when it comes back as it went, with the same effects.
        fn comes_back(tracks: &[(Visual, Track)], visual: &Visual, at: &Endpoint) -> bool {
            tracks.iter().any(|(other, track)| {
                matches!(track, Track::Appear { to, .. } if to == at)
                    && other.item_id == visual.item_id
                    && other.effects == visual.effects
                    && other.inside.is_none()
            })
        }
        // Whether another track of `tracks` draws the item `visual` draws.
        fn partnered(tracks: &[(Visual, Track)], visual: &Visual, track: &Track) -> bool {
            tracks
                .iter()
                .any(|(other, theirs)| other.item_id == visual.item_id && theirs != track)
        }
        // `in_place`: an item shown or hidden where the program scene was drawn, whose
        // other items differ at their ends only by the live values that moved since it
        // started; the scene drawn as it is shows them as they are now.
        fn still(tracks: &[(Visual, Track)], in_place: bool) -> bool {
            tracks.iter().all(|(visual, track)| match track {
                Track::Pair { from, to, via, .. } => {
                    (in_place || from == to)
                        && via.iter().all(|stop| stop == to)
                        && (in_place || visual.blend_from.is_none())
                        && visual
                            .inside
                            .as_ref()
                            .is_none_or(|inside| still(&inside.planned.tracks, in_place))
                }
                // In place, the two halves of an item that goes and comes back can
                // differ by live values too, and a Move cut short leaves the half that
                // was going on screen beside the one coming back. One whose effects
                // cover the canvas can't glide, so it goes and comes back on any Move,
                // which the scene draws as its other side: drawn track by track, it
                // would only swap halves.
                Track::Disappear { from, .. } => {
                    visual.inside.is_none()
                        && if in_place || visual.covers_canvas {
                            tracks.iter().any(|(other, track)| {
                                matches!(track, Track::Appear { .. })
                                    && other.item_id == visual.item_id
                                    && other.inside.is_none()
                            })
                        } else {
                            comes_back(tracks, visual, from)
                        }
                }
                Track::Appear { to, .. } => {
                    visual.inside.is_none()
                        && tracks.iter().any(|(other, track)| {
                            matches!(
                                track,
                                Track::Disappear { from, .. }
                                    if in_place || visual.covers_canvas || from == to
                            ) && other.item_id == visual.item_id
                        })
                }
                Track::Through { .. } => false,
            })
        }
        if !self.moves_within_3d_family(running) || self.scene_chain(&running.to).is_none() {
            return None;
        }
        let camera = self.camera(&running.to)?;
        let mut blends = Vec::new();
        effect_blends(&planned.tracks, &out.chains, &mut blends);
        if camera.anchor.is_some() || (!blends.is_empty() && !running.in_place) {
            tracing::debug!(
                scene = %running.to,
                anchored = camera.anchor.is_some(),
                blends = blends.len(),
                in_place = running.in_place,
                "a Move within a 3D family pauses its chain"
            );
            return None;
        }
        // An item of the scene itself that appears or goes on its own, where the shown
        // scene places it, fades in the scene's pass; every other track
        // stays still.
        let shown: BTreeSet<ItemId> = self
            .items_of(&running.to)
            .iter()
            .map(|item| item.as_ref().id().clone())
            .collect();
        let mut fades = ShowFades::new();
        let mut rest = Vec::with_capacity(planned.tracks.len());
        for (visual, track) in &planned.tracks {
            let alone = visual.inside.is_none()
                && visual.groups.is_none()
                && shown.contains(&visual.item_id)
                && !partnered(&planned.tracks, visual, track);
            let fade = match track {
                Track::Appear { effect, timing, .. } if alone => Some((true, *effect, *timing)),
                Track::Disappear { effect, timing, .. } if alone => Some((false, *effect, *timing)),
                _ => None,
            };
            match fade {
                Some((visible, effect, timing)) => {
                    fades.insert(
                        visual.item_id.clone(),
                        ShowFade {
                            start: running.start,
                            visible,
                            effect,
                            timing,
                        },
                    );
                }
                None => rest.push((visual.clone(), track.clone())),
            }
        }
        // The fades of the Move this one cut short go on from where they were: one going
        // the same way keeps its course, and one turned back picks up where it is.
        for (item, before) in &running.carried {
            match fades.get_mut(item) {
                Some(fade) if fade.visible == before.visible => *fade = *before,
                Some(fade) => *fade = fade.after(Some(before), running.start),
                None => {
                    fades.insert(item.clone(), *before);
                }
            }
        }
        let kept = still(&rest, running.in_place);
        if !kept {
            tracing::debug!(
                scene = %running.to,
                in_place = running.in_place,
                "a Move within a 3D family pauses its chain: an item moves or comes alone"
            );
        }
        kept.then_some(fades)
    }

    /// Whether `running` is a Move within the family of a 3D scene: from one
    /// of its members, or from what was on screen, to another. Its items pair by item
    /// and the camera moves, even when the family has a video chain, which then waits
    /// for the Move to end.
    fn moves_within_3d_family(&self, running: &Running) -> bool {
        running.by_item
            && running.run.pairs
            && self.camera(&running.to).is_some()
            && match &running.from {
                From::Scene(from) => {
                    self.family(from).is_some() && self.family(from) == self.family(&running.to)
                }
                From::OnScreen(_) => true,
            }
    }

    /// What a transition shows of scene `id` at one end, as [`Self::endpoint`] does,
    /// but its items one by one in a Move within a 3D family.
    fn end_of(&mut self, id: &SceneId, flatten: bool, within: bool, out: &mut Shot) -> Vec<Visual> {
        if within {
            self.visuals(id, flatten, out)
        } else {
            self.endpoint(id, flatten, out)
        }
    }

    fn transition(&mut self, running: &Running, out: &mut Shot) -> (Planned, bool) {
        let flatten = running.run.pairs;
        let within = self.moves_within_3d_family(running);
        let mut from: Vec<Visual> = match &running.from {
            From::Scene(scene) => self.end_of(scene, flatten, within, out),
            // A group whose children were moving is drawn once its track is known.
            From::OnScreen(items) => items
                .iter()
                .filter(|visual| visual.inside.is_some() || self.shows(&visual.image, out))
                .cloned()
                .collect(),
        };
        let mut to = self.end_of(&running.to, flatten, within, out);
        // A Move between 2D and 3D sees the 2D side through the framing camera;
        // where that side can't be drawn the same through it, it fades.
        let mut pairs = running.run.pairs;
        let faded;
        let mut run = &running.run;
        if pairs {
            let two_d = match self.move_ends(running) {
                (None, Some(_)) => Some(&from),
                (Some(_), None) => Some(&to),
                _ => None,
            };
            if two_d.is_some_and(|side| !Self::framed_alike(side)) {
                pairs = false;
                // A fade draws each side whole, as a Fade preset would: nested scenes
                // stay one picture.
                if let From::Scene(scene) = &running.from {
                    from = self.endpoint(scene, false, out);
                }
                to = self.endpoint(&running.to, false, out);
                faded = transition::Run {
                    pairs: false,
                    ..running.run.clone()
                };
                run = &faded;
            }
        }
        // A keyframe's timing applies to switches into it.
        let into = self
            .keyframe_of(&running.to)
            .map(|keyframe| keyframe.overrides());
        let (mut planned, partners) = transition::plan(&from, &to, run, running.by_item, into);
        if running.by_item && pairs {
            self.move_inside(&mut planned, &from, &partners, run, out);
            self.pass_through(&mut planned, running, flatten);
        }
        // Each group with children inside it gets a scene of the shot that draws them.
        let tracks = std::mem::take(&mut planned.tracks);
        let mut redrawn = false;
        for (index, (visual, track)) in tracks.into_iter().enumerate() {
            if visual.inside.is_none() {
                planned.tracks.push((visual, track));
                continue;
            }
            redrawn = true;
            match self.reshown(&visual, &inner_id(index), running.start, out) {
                Some(visual) => planned.tracks.push((visual, track)),
                // A group arriving is drawn as it is: its children show the new side's
                // values.
                None if partners[index].is_some() => {
                    let shown = Visual {
                        inside: None,
                        ..visual
                    };
                    if self.shows(&shown.image, out) {
                        planned.tracks.push((shown, track));
                    }
                }
                // A group leaving that can't be drawn any more is left out.
                None => {}
            }
        }
        // The layers either side planned each such group with, their chains and its
        // item's effects are no longer shown: they no longer run each frame, unless
        // another track reads them.
        if redrawn {
            out.keep_read(planned.tracks.iter().map(|(visual, _)| &visual.image));
        }
        // A stinger's scene plays over all of it, its items drawn as they are placed.
        if let Some(stinger) = &running.run.stinger {
            let cut_ms = stinger.cut_ms as f32;
            if let Some(scene) = stinger.scene.as_ref().filter(|id| self.drawn(id).is_some()) {
                let overlay = self.endpoint(scene, false, out);
                planned
                    .tracks
                    .extend(transition::through(&overlay, &running.run, cut_ms));
            }
            planned.end_ms = planned.end_ms.max(running.run.duration_ms as f32);
        }
        (planned, pairs)
    }

    /// Gives each pair of `planned` the stops of `running`'s path:
    /// its values in each `via` scene that shows it, in order, so it follows one curve
    /// through them. A stop that doesn't show the item is passed by. The stops are only
    /// read for their values: they are planned quietly, without reaching a source, into
    /// a shot of their own, which is dropped, so nothing they alone show is drawn, heard,
    /// shown or woken.
    fn pass_through(&mut self, planned: &mut Planned, running: &Running, flatten: bool) {
        if running.via.is_empty() {
            return;
        }
        let mut scratch = Shot::default();
        let mut stops: Vec<Vec<Visual>> = Vec::with_capacity(running.via.len());
        let (quiet, wake) = (self.quiet, self.wake);
        self.quiet = true;
        let within = self.moves_within_3d_family(running);
        for id in &running.via {
            if self.drawn(id).is_some() {
                stops.push(self.end_of(id, flatten, within, &mut scratch));
            }
        }
        (self.quiet, self.wake) = (quiet, wake);
        for (visual, track) in &mut planned.tracks {
            let Track::Pair { via, .. } = track else {
                continue;
            };
            *via = Stops::new(stops.iter().filter_map(|side| {
                side.iter()
                    .find(|stop| stop.item_id == visual.item_id)
                    .map(|stop| stop.at)
            }));
        }
    }

    /// Gives each pair of `planned` that moves a group as one image, between two views
    /// of it through members of a family, its children's tracks inside the group's
    /// layer: planned by item from their values on the `from` side to the new side's,
    /// with the group item's progress, and the same again for a group among them.
    /// `partners` is each track's partner in `from`.
    fn move_inside(
        &mut self,
        planned: &mut Planned,
        from: &[Visual],
        partners: &[Option<usize>],
        run: &transition::Run,
        out: &mut Shot,
    ) {
        for ((visual, track), partner) in planned.tracks.iter_mut().zip(partners) {
            let (Some(partner), Track::Pair { timing, .. }) = (partner, &*track) else {
                continue;
            };
            let outgoing = &from[*partner];
            let Some(to_layer) = self.group_layer(&visual.image, out) else {
                continue;
            };
            let Some((group, _)) = self.drawn(&to_layer) else {
                continue;
            };
            let children = match &outgoing.inside {
                Some(inside) if inside.group == *group.id() => inside
                    .planned
                    .tracks
                    .iter()
                    .map(|(child, _)| child.clone())
                    .collect(),
                Some(_) => continue,
                None => {
                    let Some(from_layer) = self.group_layer(&outgoing.image, out) else {
                        continue;
                    };
                    let same = self
                        .drawn(&from_layer)
                        .is_some_and(|(scene, _)| scene.id() == group.id());
                    if !same || from_layer == to_layer {
                        continue;
                    }
                    self.visuals(&from_layer, false, out)
                }
            };
            let arriving = self.visuals(&to_layer, false, out);
            // The children follow the group item's progress, whatever their own timing.
            let (mut inner, inner_partners) =
                transition::plan(&children, &arriving, run, true, None);
            for (_, track) in &mut inner.tracks {
                *track = transition::with_timing(track.clone(), *timing);
            }
            inner.end_ms = timing.end_ms();
            self.move_inside(&mut inner, &children, &inner_partners, run, out);
            visual.inside = Some(Arc::new(transition::Inside {
                group: group.id().clone(),
                boxed_in: match &visual.image {
                    SourceRef::Boxed(scene, _) => Some(scene.clone()),
                    _ => None,
                },
                planned: inner,
            }));
        }
    }

    /// The scene the layer of `image` draws, for a nested scene placed as one image:
    /// the scene itself, or the one its item's effects read.
    fn group_layer(&self, image: &SourceRef, out: &Shot) -> Option<SceneId> {
        match image {
            SourceRef::Scene(id) => Some(id.clone()),
            SourceRef::Boxed(scene, item) => {
                match &out
                    .boxes
                    .get(&ChainOwner::Item(scene.clone(), item.clone()))?
                    .source
                {
                    SourceRef::Scene(id) => Some(id.clone()),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `visual` as the shot can draw it, or `None` when it can't. A group whose children
    /// move inside its layer ([`transition::Inside`]) is drawn from scene `id` of the
    /// shot, which places each child by its track, through the group's video chain and
    /// the group item's effects; a group among its children the same way, below `id`.
    fn reshown(
        &mut self,
        visual: &Visual,
        id: &SceneId,
        start: MediaTime,
        out: &mut Shot,
    ) -> Option<Visual> {
        let Some(inside) = visual.inside.as_deref() else {
            return self.shows(&visual.image, out).then(|| visual.clone());
        };
        let state = self.state;
        if state.scene(id).is_some() {
            // A scene of the collection has the ID: the group shows as it is.
            return None;
        }
        let mut placed = Vec::new();
        let mut tracks = Vec::new();
        for (index, (child, track)) in inside.planned.tracks.iter().enumerate() {
            let Some(child) = self.reshown(child, &nested_inner_id(id, index), start, out) else {
                continue;
            };
            placed.push(Placed {
                item: child.item_id.clone(),
                through: None,
                source: child.image.clone(),
                placement: Placement::Geometry(child.at.geometry),
                crop: child.at.crop,
                opacity: child.at.opacity,
                blend: child.at.blend,
                effects: None,
                moving: Some((start, track.clone())),
                fading: None,
                motion: child.motion.clone(),
                groups: None,
            });
            tracks.push((child, track.clone()));
        }
        out.scenes.insert(id.clone(), placed);
        if let Some(group) = state.scene(&inside.group)
            && let Some(chain) = Chain::of_filters(
                &ChainOwner::Scene(id.clone()),
                scene_filters(state, group),
                GpuKey::Composite(id.clone()),
                self.assets,
            )
        {
            self.add_chain(ChainOwner::Scene(id.clone()), chain, out);
        }
        let layer = SourceRef::Scene(id.clone());
        let image = match &inside.boxed_in {
            None => layer,
            Some(scene) => {
                let item = self
                    .items_of(scene)
                    .into_iter()
                    .find(|item| item.as_ref().id() == &visual.item_id)?;
                self.boxed(id, item.as_ref(), &layer, out)?;
                SourceRef::Boxed(id.clone(), visual.item_id.clone())
            }
        };
        Some(Visual {
            image,
            inside: Some(Arc::new(transition::Inside {
                planned: Planned {
                    tracks,
                    end_ms: inside.planned.end_ms,
                },
                ..inside.clone()
            })),
            ..visual.clone()
        })
    }

    /// What a transition shows of scene `id` at one end: its items as
    /// [`Self::visuals`] gives them or, for a scene with a chain, its filtered picture
    /// as one visual over the canvas, which pairs with nothing: Fade
    /// crossfades it and Move falls back to that.
    fn endpoint(&mut self, id: &SceneId, flatten: bool, out: &mut Shot) -> Vec<Visual> {
        if self.scene_chain(id).is_none() {
            return self.visuals(id, flatten, out);
        }
        self.collect(id, out, &mut BTreeSet::new());
        let canvas = self.state.canvas();
        let Ok(geometry) = ItemGeometry::covering_canvas(canvas.width, canvas.height) else {
            return Vec::new();
        };
        vec![Visual {
            image: SourceRef::Scene(id.clone()),
            item_id: ItemId::new(""),
            source_id: SourceId::new(""),
            at: Endpoint {
                geometry,
                crop: Crop::NONE,
                opacity: OPAQUE,
                blend: BlendMode::Normal,
            },
            size: Some([canvas.width, canvas.height]),
            // One picture that pairs with nothing crossfades, whatever
            // the preset's `unmatched` effect.
            settings: ItemTransition {
                glide: Glide::Never,
                appear: jstream_protocol::TransitionEffect::Fade,
                disappear: jstream_protocol::TransitionEffect::Fade,
                ..ItemTransition::default()
            },
            covers_canvas: false,
            effects: Vec::new(),
            blend_from: None,
            inside: None,
            seen: Seen::AsPlanned,
            motion: TrackMotion::same(ItemId::new(""), Arc::from([])),
            groups: TrackGroups::default(),
        }]
    }

    /// The video chain of scene `id` as the collection holds it, over its composite: a
    /// keyframe scene's is its parent's. `None` when no filter of it runs.
    fn scene_chain(&self, id: &SceneId) -> Option<Chain> {
        let (scene, _) = self.drawn(id)?;
        let input = GpuKey::Composite(id.clone());
        let chain = Chain::of_filters(
            &ChainOwner::Scene(id.clone()),
            scene_filters(self.state, scene),
            input.clone(),
            self.assets,
        );
        // A 3D scene whose surfaces reflect each other starts its chain with what they
        // reflect of the screen, while the switch for it is on.
        let features = self.assets.features();
        if features.screen_space_reflections && self.reflective(id) && self.camera(id).is_some() {
            return Some(Chain::with_screen_reflections(
                chain,
                input,
                features.screen_space_steps,
            ));
        }
        chain
    }

    /// Puts `chain`, `owner`'s, in `out`, with the scenes its filters read planned like
    /// nested scenes, and each filter that reads a scene with a chain of its own pointed
    /// at that chain's output.
    fn add_chain(&mut self, owner: ChainOwner, chain: Chain, out: &mut Shot) {
        let scenes: Vec<SceneId> = chain.scenes().cloned().collect();
        out.chains.insert(owner.clone(), chain);
        for scene in &scenes {
            self.collect(scene, out, &mut BTreeSet::new());
        }
        let filtered: BTreeSet<SceneId> = scenes
            .into_iter()
            .filter(|scene| out.chains.contains_key(&ChainOwner::Scene(scene.clone())))
            .collect();
        if let Some(chain) = out.chains.get_mut(&owner) {
            chain.read_filtered(|scene| filtered.contains(scene));
        }
    }

    /// Whether `image` can be drawn now, putting its frame or scene in `out`.
    fn shows(&mut self, image: &SourceRef, out: &mut Shot) -> bool {
        match image {
            SourceRef::Frame(id) => self.look(id, out).is_some(),
            SourceRef::Capture(_) => true,
            // The chain as the collection holds it now; a source that has since lost
            // every filter that runs is left out.
            SourceRef::Filtered(id) => {
                let state = self.state;
                state.source(id).is_some_and(|source| {
                    matches!(self.shown(source, out), Some(SourceRef::Filtered(_)))
                })
            }
            // Over the ID the scene was planned under, a group's view included.
            SourceRef::Placed(id, scene) => {
                let state = self.state;
                state.source(id).is_some_and(|source| {
                    matches!(
                        self.scened(source, scene.clone(), out, &mut BTreeSet::new()),
                        SourceRef::Placed(..)
                    )
                })
            }
            SourceRef::Scene(id) => {
                self.collect(id, out, &mut BTreeSet::new());
                true
            }
            // The item's effects as the collection holds them now.
            SourceRef::Boxed(scene, item) => self.reboxed(scene, item, out),
        }
    }

    /// Plans the effects of item `item_id` as scene `scene_id` draws it, for a
    /// transition that retargets one with it on screen: whether they still run. The
    /// item is one of the scene's own or, in a 3D scene, a child of a 3D group it
    /// places ([`Self::drawn_item`]), whose box is keyed by the 3D scene.
    fn reboxed(&mut self, scene_id: &SceneId, item_id: &ItemId, out: &mut Shot) -> bool {
        let state = self.state;
        let Some((item, keyframe)) = self.drawn_item(scene_id, item_id) else {
            return false;
        };
        let item = item.as_ref();
        let Some(source) = state.source(item.source_id()) else {
            return false;
        };
        let image = match source.kind() {
            SourceKind::Scene { scene_id } => {
                let nested = self.nested(keyframe, scene_id);
                self.scened(source, nested, out, &mut BTreeSet::new())
            }
            _ => match self.shown(source, out) {
                Some(image) => image,
                None => return false,
            },
        };
        self.boxed(scene_id, item, &image, out).is_some()
    }

    /// Item `item_id` as scene `scene_id` draws it, with the keyframe of the scene
    /// that holds it: one of the scene's own items or, when the scene is 3D, a child of
    /// a 3D group that shares its space, at any depth below `MAX_NESTING`, found
    /// through the views the scene's keyframes give the groups, as
    /// [`Self::visuals_into`] finds it.
    fn drawn_item(
        &self,
        scene_id: &SceneId,
        item_id: &ItemId,
    ) -> Option<(std::borrow::Cow<'a, GraphItem>, Option<&'a GraphScene>)> {
        let three_d = self.camera(scene_id).is_some();
        let mut path = BTreeSet::new();
        let mut scenes = vec![(scene_id.clone(), 0)];
        while let Some((id, depth)) = scenes.pop() {
            if !path.insert(id.clone()) {
                continue;
            }
            let keyframe = self.keyframe_of(&id);
            for item in self.items_of(&id) {
                if item.as_ref().id() == item_id {
                    return Some((item, keyframe));
                }
                if three_d
                    && depth + 1 < MAX_NESTING
                    && let Some((group, _)) = GroupLink::of(
                        self.state,
                        item.as_ref(),
                        keyframe.and_then(|keyframe| Through::of(keyframe, item.as_ref().id())),
                    )
                {
                    scenes.push((self.nested(keyframe, &group), depth + 1));
                }
            }
        }
        None
    }

    /// Plans the effects of `item`, as scene `scene` draws it over `source`, into `out`:
    /// their chain over the item's box, and the box. `None` when no effect
    /// of it runs, or when its box isn't known (a legacy transform over a capture,
    /// whose size isn't known when planning), which draws it as if it had none.
    fn boxed(
        &mut self,
        scene: &SceneId,
        item: &GraphItem,
        source: &SourceRef,
        out: &mut Shot,
    ) -> Option<Boxed> {
        let owner = ChainOwner::Item(scene.clone(), item.id().clone());
        if let Some(planned) = out.boxes.get(&owner) {
            return Some(planned.boxed);
        }
        // A model is drawn into a layer of its own, effects or not.
        let model = matches!(source, SourceRef::Frame(id)
            if out.frames.get(id).is_some_and(|frame| frame.model.is_some()));
        // Its source's video filters run over that layer first, once per item that
        // shows it (decision 6), and the item's effects read what they draw.
        let shown = match source {
            SourceRef::Frame(id) if model => self.state.source(id).and_then(|source| {
                let owner = ChainOwner::Shown(id.clone(), scene.clone(), item.id().clone());
                let chain = Chain::of_filters(
                    &owner,
                    source.filters().chain(FilterChain::Video),
                    GpuKey::ItemBox(scene.clone(), item.id().clone()),
                    self.assets,
                )?;
                Some((owner, chain))
            }),
            _ => None,
        };
        let mut chain = Chain::of_filters(
            &owner,
            item.effects(),
            match &shown {
                Some((shown, _)) => GpuKey::Filtered(shown.clone()),
                None => GpuKey::ItemBox(scene.clone(), item.id().clone()),
            },
            self.assets,
        );
        // A card lit by its 3D scene is lit in a layer of its own,
        // when what it shows is a source's own frame, drawn before the passes are.
        let lit = !model
            && matches!(source, SourceRef::Frame(_))
            && item.effects_space() != jstream_protocol::EffectsSpace::Canvas
            && self.camera(scene).is_some()
            && match item.placement() {
                GraphPlacement::Geometry(geometry) => {
                    geometry.surface.is_some_and(|surface| surface.lit)
                }
                _ => false,
            };
        if chain.is_none() && !model && !lit {
            return None;
        }
        let canvas = self.state.canvas();
        let input = match source {
            SourceRef::Frame(id) => out.frames.get(id).map(|frame| frame.extent),
            SourceRef::Filtered(id) => filtered_size(out, id),
            SourceRef::Placed(id, scene) => Some(placed_size(out, id, scene, canvas)),
            SourceRef::Scene(id) => Some(scene_size(out, id, canvas)),
            SourceRef::Capture(_) | SourceRef::Boxed(..) => None,
        };
        let geometry = match item.placement() {
            GraphPlacement::Geometry(geometry) => *geometry,
            GraphPlacement::Legacy(transform) => {
                let Some([width, height]) = input else {
                    tracing::debug!(
                        item = %item.id(),
                        "a legacy transform over a capture has no known box; its effects are bypassed"
                    );
                    return None;
                };
                ItemGeometry::from_legacy(*transform, *item.crop(), width, height)
                    .ok()??
                    .geometry
            }
            _ => return None,
        };
        // The settings motion drives, and the least and the most they reach,
        // which the layer makes room for.
        let driven = chain
            .as_ref()
            .and_then(|chain| crate::driven::Driven::of(item.id(), item.motion(), chain));
        let extremes = chain
            .as_ref()
            .zip(driven.as_ref())
            .map(|(chain, driven)| driven.extremes(&chain.own_settings()));
        let also: Vec<&[Settings]> = extremes.iter().flatten().map(Vec::as_slice).collect();
        let boxed = match (&chain, item.effects_space()) {
            _ if model => Boxed {
                model: true,
                ..Boxed::over_canvas(canvas, input)?
            },
            (_, jstream_protocol::EffectsSpace::Canvas) => Boxed::over_canvas(canvas, input)?,
            (Some(chain), _) => Boxed {
                lit,
                ..Boxed::new(&geometry, chain.outset_also(&also), input)?
            },
            (None, _) if lit => Boxed {
                lit,
                ..Boxed::new(&geometry, 0, input)?
            },
            (None, _) => return None,
        };
        let camera = match model || lit {
            true => self.camera(scene).map(|mut camera| {
                camera.moves = self.camera_moves(scene, out);
                camera
            }),
            false => None,
        };
        if let Some(chain) = chain.as_mut() {
            chain.pad = (!boxed.canvas)
                .then(|| chain.pad_at_also(boxed.scale, &also))
                .flatten();
        }
        if let Some(driven) = driven {
            out.driven.insert(owner.clone(), driven);
        }
        if model && let Some(drives) = crate::sourced::of(item) {
            out.sourced.insert(item.id().clone(), drives);
        }
        out.boxes.insert(
            owner.clone(),
            ItemBox {
                item: item.id().clone(),
                through: self
                    .keyframe_of(scene)
                    .and_then(|keyframe| Through::of(keyframe, item.id())),
                source: source.clone(),
                placement: Placement::Geometry(geometry),
                crop: crop(item.crop()),
                boxed,
                motion: motion::of(item),
                camera,
                groups: None,
            },
        );
        out.audio.record(
            item.id(),
            item.motion(),
            self.assets.motion_heard(),
            self.assets.tempo().map(|tempo| tempo.0.as_ref()),
            self.assets.data(),
        );
        if let Some((shown, chain)) = shown {
            self.add_chain(shown, chain, out);
        }
        if let Some(chain) = chain {
            self.add_chain(owner, chain, out);
        }
        Some(boxed)
    }

    /// The visible items of scene `id`, bottom first, as transition endpoints, each at
    /// its own opacity. With `flatten`, a nested scene placed over the whole canvas,
    /// uncropped and opaque, is replaced by its own items: it then draws
    /// exactly what its layer would, so its items can pair one by one. Nesting stops at
    /// [`MAX_NESTING`] levels.
    fn visuals(&mut self, id: &SceneId, flatten: bool, out: &mut Shot) -> Vec<Visual> {
        let mut visuals = Vec::new();
        let mut path = BTreeSet::new();
        self.visuals_into(
            (id, None),
            flatten,
            0,
            (&mut path, &mut BTreeSet::new(), out),
            &mut visuals,
        );
        visuals
    }

    /// [`Self::visuals`] of `id`, or, with `within`, of a 3D group's children: the 3D
    /// scene they are placed in and the group items they are placed through, each child
    /// a visual of its own at the geometry its groups place it at as planned, which keeps
    /// its place in its group's space for the transition to place it each frame
    /// ([`TrackGroups`]). A group splits into its children here exactly
    /// when the scene's own pass splits it ([`Self::place_items`]): once per scene, in
    /// `shared`, and while fewer than [`MAX_NESTING`] groups hold it; `depth` counts the
    /// nested scenes flattened into their parent, which a group's children don't add to.
    fn visuals_into(
        &mut self,
        (id, within): (&SceneId, Option<(&SceneId, &[GroupLink])>),
        flatten: bool,
        depth: usize,
        (path, shared, out): (&mut BTreeSet<SceneId>, &mut BTreeSet<SceneId>, &mut Shot),
        visuals: &mut Vec<Visual>,
    ) {
        let state = self.state;
        if self.drawn(id).is_none() || !path.insert(id.clone()) {
            return;
        }
        // The scene a child's box, light and camera are the 3D scene's.
        let (scene, links) = within.unwrap_or((id, &[]));
        let three_d = self.camera(scene).is_some();
        let groups: Groups = (!links.is_empty()).then(|| Arc::from(links));
        let pose = groups
            .as_deref()
            .and_then(|links| groups::pose_committed(links, state.canvas()));
        if groups.is_some() && pose.is_none() {
            path.remove(id);
            return;
        }
        let keyframe = self.keyframe_of(id);
        let canvas = state.canvas();
        for item in self.items_of(id) {
            let item = item.as_ref();
            if !item.visible() {
                continue;
            }
            let Some(source) = state.source(item.source_id()) else {
                continue;
            };
            // A 3D group's children are visuals of the 3D scene, as the
            // scene's pass places them.
            if three_d
                && links.len() + 1 < MAX_NESTING
                && let Some((group, link)) = GroupLink::of(
                    state,
                    item,
                    keyframe.and_then(|keyframe| Through::of(keyframe, item.id())),
                )
                && !path.contains(&group)
                && shared.insert(group.clone())
            {
                let nested = self.nested(keyframe, &group);
                let mut inner = links.to_vec();
                inner.push(link);
                // Its audio bindings move its children while the transition runs.
                out.audio.record(
                    item.id(),
                    item.motion(),
                    self.assets.motion_heard(),
                    self.assets.tempo().map(|tempo| tempo.0.as_ref()),
                    self.assets.data(),
                );
                self.visuals_into(
                    (&nested, Some((scene, &inner))),
                    flatten,
                    depth,
                    (path, shared, out),
                    visuals,
                );
                continue;
            }
            let (image, size) = match source.kind() {
                SourceKind::Scene { scene_id } => {
                    // A group's children a keyframe overrides are drawn, and paired,
                    // through it.
                    let scene_id = &self.nested(keyframe, scene_id);
                    // A scene with a chain is one picture, and so is one
                    // placed with a blend mode or holding an item that has one: its
                    // items blend with its own layer, not the scene it is placed in.
                    if flatten
                        && depth + 1 < MAX_NESTING
                        && covers(item, canvas)
                        && item.opacity().get() >= OPAQUE
                        && item.blend().is_normal()
                        && self
                            .items_of(scene_id)
                            .iter()
                            .all(|inner| inner.blend().is_normal())
                        && self.scene_chain(scene_id).is_none()
                        // One drawn with pixels or a size of its own is one picture.
                        && self.resolution(scene_id).is_none()
                        && self.own_size(scene_id).is_none()
                        && !self.filters_scene(source)
                        && !item.effects().iter().any(|effect| {
                            effect.enabled()
                                && effect.kind() != jstream_protocol::FOLLOW_POINTER_KIND
                        })
                        // A group that moves on its own is one picture.
                        && item.motion().is_empty()
                    {
                        // Its own pass would place its items: groups share once
                        // per scene there.
                        self.visuals_into(
                            (scene_id, within),
                            flatten,
                            depth + 1,
                            (path, &mut BTreeSet::new(), out),
                            visuals,
                        );
                        continue;
                    }
                    match self.scened(source, scene_id.clone(), out, &mut BTreeSet::new()) {
                        SourceRef::Placed(id, scene) => {
                            let size = placed_size(out, &id, &scene, canvas);
                            (SourceRef::Placed(id, scene), Some(size))
                        }
                        image => (image, Some([canvas.width, canvas.height])),
                    }
                }
                _ => match self.shown(source, out) {
                    Some(SourceRef::Frame(id)) => {
                        let size = out.frames.get(&id).map(|frame| frame.extent);
                        (SourceRef::Frame(id), size)
                    }
                    // A filtered frame is the size the chain draws for it.
                    Some(SourceRef::Filtered(id)) => {
                        let size = filtered_size(out, &id);
                        (SourceRef::Filtered(id), size)
                    }
                    // A capture's size isn't known when planning: the canvas stands in.
                    Some(capture @ SourceRef::Capture(_)) => (capture, None),
                    Some(SourceRef::Scene(_) | SourceRef::Placed(..) | SourceRef::Boxed(..))
                    | None => continue,
                },
            };
            let through = keyframe.and_then(|keyframe| Through::of(keyframe, item.id()));
            note_light(out, scene, item, through.as_ref(), &image, &groups);
            self.look_sky(&image, out);
            self.look_maps(&image, out, path);
            let Some(geometry) = endpoint_geometry(item, size, canvas) else {
                continue;
            };
            // An item with effects is its effects' layer over its grown box, uncropped.
            let boxed = self.boxed(scene, item, &image, out);
            if groups.is_some()
                && let Some(planned) = out
                    .boxes
                    .get_mut(&ChainOwner::Item(scene.clone(), item.id().clone()))
            {
                planned.through.clone_from(&through);
                planned.groups.clone_from(&groups);
            }
            // An item whose effects run over the canvas covers the canvas on both sides
            // of a switch, so it can't glide: it disappears and appears. A model's layer
            // covers the canvas too, but what it shows is the model drawn at its pose,
            // so it glides: its track carries the model's pose, which the model is drawn
            // at as it moves (`model_pose`).
            let mut settings = *item.transition();
            let covers_canvas = boxed.is_some_and(|boxed| boxed.canvas && !boxed.model);
            if covers_canvas {
                settings.glide = jstream_protocol::Glide::Never;
            }
            let (image, geometry, cut, size, effects) = match boxed {
                Some(boxed) => {
                    let owner = ChainOwner::Item(scene.clone(), item.id().clone());
                    let look = out.chains.get(&owner).map(Chain::look).unwrap_or_default();
                    let around = if boxed.model {
                        Some(geometry)
                    } else {
                        boxed.around(&geometry)
                    };
                    let Some(around) = around else {
                        continue;
                    };
                    (
                        SourceRef::Boxed(scene.clone(), item.id().clone()),
                        around,
                        Crop::NONE,
                        Some(boxed.layer),
                        look,
                    )
                }
                None => (image, geometry, crop(item.crop()), size, Vec::new()),
            };
            // A 3D group's child, where its groups place it; its place in
            // its group's space is kept for the transition to place it each frame.
            let own = Endpoint {
                geometry,
                crop: cut,
                opacity: item.opacity().get(),
                blend: item.blend(),
            };
            let (geometry, opacity, ends) = match (&pose, &groups) {
                (Some((pose, theirs)), Some(links)) => match pose.place(geometry) {
                    Ok(placed) => (
                        placed,
                        own.opacity * theirs,
                        TrackGroups::same(GroupEnd {
                            links: Arc::clone(links),
                            at: own,
                        }),
                    ),
                    Err(_) => continue,
                },
                _ => (geometry, own.opacity, TrackGroups::default()),
            };
            visuals.push(Visual {
                image,
                item_id: item.id().clone(),
                source_id: item.source_id().clone(),
                at: Endpoint {
                    geometry,
                    crop: cut,
                    opacity,
                    blend: item.blend(),
                },
                size,
                settings,
                covers_canvas,
                effects,
                blend_from: None,
                inside: None,
                seen: Seen::AsPlanned,
                motion: TrackMotion::same(item.id().clone(), motion::of(item)),
                groups: ends,
            });
            out.audio.record(
                item.id(),
                item.motion(),
                self.assets.motion_heard(),
                self.assets.tempo().map(|tempo| tempo.0.as_ref()),
                self.assets.data(),
            );
        }
        path.remove(id);
    }

    fn collect(&mut self, id: &SceneId, out: &mut Shot, path: &mut BTreeSet<SceneId>) {
        if out.scenes.contains_key(id) || !path.insert(id.clone()) {
            return;
        }
        let mut placed = Vec::new();
        if self.drawn(id).is_some() {
            self.place_items(
                (id, id),
                &[],
                (out, path),
                &mut placed,
                &mut BTreeSet::new(),
            );
        }
        out.scenes.insert(id.clone(), placed);
        if let Some(background) = self.background(id) {
            out.backgrounds.insert(id.clone(), background);
        }
        if let Some(resolution) = self.resolution(id) {
            out.resolutions.insert(id.clone(), resolution);
        }
        if let Some(size) = self.own_size(id) {
            out.sizes.insert(id.clone(), size);
        }
        if self.reflective(id) {
            out.reflective.insert(id.clone());
        }
        if let Some(mut camera) = self.camera(id) {
            camera.moves = self.camera_moves(id, out);
            out.cameras.insert(id.clone(), camera);
        }
        if let Some(chain) = self.scene_chain(id) {
            self.add_chain(ChainOwner::Scene(id.clone()), chain, out);
        }
        path.remove(id);
    }

    /// Plans the items of `from` into `placed`, the items of scene `scene`'s pass: `from`
    /// is `scene` itself, or a 3D group it places, through `links`. A keyframe
    /// scene draws its parent's items at their effective values, and a group's view its
    /// children at theirs. In a 3D scene, an item that places a group sharing its space
    /// is replaced by the group's children, each placed through it; a group shares it
    /// once per scene, nested to [`MAX_NESTING`], and draws flat past either.
    fn place_items(
        &mut self,
        (scene, from): (&SceneId, &SceneId),
        links: &[GroupLink],
        (out, path): (&mut Shot, &mut BTreeSet<SceneId>),
        placed: &mut Vec<Placed>,
        shared: &mut BTreeSet<SceneId>,
    ) {
        let state = self.state;
        let keyframe = self.keyframe_of(from);
        let three_d = self.camera(scene).is_some();
        let groups: Groups = (!links.is_empty()).then(|| Arc::from(links));
        for item in self.items_of(from) {
            let item = item.as_ref();
            // An item of the show scene fading on its own; one going still draws until
            // its fade ends.
            let fading = self.fading(scene, from, item.id());
            if !item.visible() && !fading.is_some_and(|fade| !fade.visible) {
                continue;
            }
            let Some(source) = state.source(item.source_id()) else {
                continue;
            };
            let through = keyframe.and_then(|keyframe| Through::of(keyframe, item.id()));
            if three_d
                && links.len() + 1 < MAX_NESTING
                && let Some((group, link)) = GroupLink::of(state, item, through.clone())
                && !path.contains(&group)
                && shared.insert(group.clone())
            {
                let nested = self.nested(keyframe, &group);
                let mut inner = links.to_vec();
                inner.push(link);
                out.audio.record(
                    item.id(),
                    item.motion(),
                    self.assets.motion_heard(),
                    self.assets.tempo().map(|tempo| tempo.0.as_ref()),
                    self.assets.data(),
                );
                path.insert(group.clone());
                self.place_items((scene, &nested), &inner, (out, path), placed, shared);
                path.remove(&group);
                continue;
            }
            let source = match source.kind() {
                SourceKind::Scene { scene_id } => {
                    let nested = self.nested(keyframe, scene_id);
                    self.scened(source, nested, out, path)
                }
                _ => match self.shown(source, out) {
                    Some(source) => source,
                    None => continue,
                },
            };
            let effects = self.boxed(scene, item, &source, out);
            // A child's box is the scene's, keyed by the scene, but its live values are
            // the group's view's, and it is placed through its groups.
            if groups.is_some()
                && let Some(boxed) = out
                    .boxes
                    .get_mut(&ChainOwner::Item(scene.clone(), item.id().clone()))
            {
                boxed.through.clone_from(&through);
                boxed.groups.clone_from(&groups);
            }
            note_light(out, scene, item, through.as_ref(), &source, &groups);
            self.look_sky(&source, out);
            self.look_maps(&source, out, path);
            placed.push(Placed {
                item: item.id().clone(),
                through,
                source,
                placement: placement(item.placement()),
                crop: crop(item.crop()),
                opacity: item.opacity().get(),
                blend: item.blend(),
                effects,
                moving: None,
                fading,
                motion: TrackMotion::same(item.id().clone(), motion::of(item)),
                groups: groups.clone(),
            });
            out.audio.record(
                item.id(),
                item.motion(),
                self.assets.motion_heard(),
                self.assets.tempo().map(|tempo| tempo.0.as_ref()),
                self.assets.data(),
            );
        }
    }

    /// The picture of `source`'s sky when it is an environment light with one:
    /// that source's frame goes in `out` too, so it is uploaded with the
    /// shot's, though no item shows it. A source captured by the pipeline isn't drawn
    /// for a sky alone.
    fn look_sky(&mut self, source: &SourceRef, out: &mut Shot) {
        let SourceRef::Frame(id) = source else {
            return;
        };
        let Some(sky) = out
            .frames
            .get(id)
            .and_then(|frame| frame.light.as_ref())
            .and_then(|light| light.environment.as_ref())
        else {
            return;
        };
        let (image, pictures) = (sky.image.clone(), sky.sky_pictures.clone());
        if let Some(image) = image
            && &image != id
        {
            self.look(&image, out);
        }
        // Its arrival pictures: what each visible item of their scene shows,
        // once per shot, though no item places them.
        if let Some(scene) = pictures
            && !out.sky_pictures.contains_key(id)
        {
            let mut shown = Vec::new();
            for item in self.items_of(&scene) {
                if !item.visible() || item.source_id() == id {
                    continue;
                }
                let state = self.state;
                // A nested scene is one arrival of several pictures: its first is the
                // one ahead, and the others are placed by their turn and tilt from it.
                let parts = match state.source(item.source_id()).map(Source::kind) {
                    Some(SourceKind::Scene { scene_id }) if scene_id != &scene => {
                        let mut parts = Vec::new();
                        for inner in self.items_of(scene_id) {
                            if parts.len() == jstream_render::MAX_SKY_PICTURES {
                                break;
                            }
                            if inner.visible()
                                && inner.source_id() != id
                                && let Some(part) = self.sky_part(inner.as_ref(), out)
                            {
                                parts.push(part);
                            }
                        }
                        if let Some(main) = parts.first_mut() {
                            main.offset_deg = [0.0; 2];
                        }
                        parts
                    }
                    _ => self
                        .sky_part(item.as_ref(), out)
                        .map(|part| SkyPart {
                            offset_deg: [0.0; 2],
                            ..part
                        })
                        .into_iter()
                        .collect(),
                };
                if !parts.is_empty() {
                    shown.push(parts);
                }
            }
            out.sky_pictures.insert(id.clone(), shown);
        }
    }

    /// What arrival picture item `item` shows: its frame, uploaded though no
    /// item places it, with its width and its turn and tilt; `None` for an item showing
    /// a light, a model, a probe, a scene or a capture.
    fn sky_part(&mut self, item: &GraphItem, out: &mut Shot) -> Option<SkyPart> {
        let state = self.state;
        if state
            .source(item.source_id())
            .is_some_and(|source| matches!(source.kind(), SourceKind::Scene { .. }))
        {
            return None;
        }
        let Some(SourceRef::Frame(picture)) = self.look(item.source_id(), out) else {
            return None;
        };
        out.frames
            .get(&picture)
            .is_some_and(|frame| {
                frame.light.is_none() && frame.model.is_none() && frame.probe.is_none()
            })
            .then(|| SkyPart {
                scale: picture_scale(item.placement(), out.canvas),
                offset_deg: match item.placement() {
                    GraphPlacement::Geometry(geometry) => {
                        [geometry.turn_deg.get(), geometry.tilt_deg.get()]
                    }
                    _ => [0.0; 2],
                },
                source: picture,
            })
    }

    /// What a model `image` shows on its surfaces and reflects, when it names other
    /// sources: each as an item would show it, its frame, chain or
    /// scene going in `out` too though no item shows it, once per shot. A model naming
    /// itself, or a scene being planned above it, shows nothing there: the graph
    /// refuses such a cycle, so only a collection loaded around that check has one.
    fn look_maps(&mut self, image: &SourceRef, out: &mut Shot, path: &mut BTreeSet<SceneId>) {
        let (SourceRef::Frame(id) | SourceRef::Filtered(id)) = image else {
            return;
        };
        if out.maps.contains_key(id) {
            return;
        }
        let Some((textures, reflection)) = out
            .frames
            .get(id)
            .and_then(|frame| frame.model.as_ref())
            .filter(|shown| !shown.textures.is_empty() || shown.reflection.is_some())
            .map(|shown| (shown.textures.clone(), shown.reflection.clone()))
        else {
            return;
        };
        // Marked first, so a map that reaches this model again stops here.
        out.maps.insert(id.clone(), ModelMaps::default());
        let maps = ModelMaps {
            textures: textures
                .into_iter()
                .map(|texture| self.map_of(id, &texture.source, out, path))
                .collect(),
            reflection: reflection.and_then(|named| self.map_of(id, &named, out, path)),
        };
        out.maps.insert(id.clone(), maps);
    }

    /// What `named`, a source model `model` names for a map, shows.
    fn map_of(
        &mut self,
        model: &SourceId,
        named: &SourceId,
        out: &mut Shot,
        path: &mut BTreeSet<SceneId>,
    ) -> Option<SourceRef> {
        if named == model {
            return None;
        }
        let source = self.state.source(named)?;
        match source.kind() {
            SourceKind::Scene { scene_id } => {
                if path.contains(scene_id) {
                    return None;
                }
                Some(self.scened(source, scene_id.clone(), out, path))
            }
            _ => self.shown(source, out),
        }
    }

    /// What `source_id` shows. Its frame goes in `out`, asked for once per shot.
    fn look(&mut self, source_id: &SourceId, out: &mut Shot) -> Option<SourceRef> {
        if out.frames.contains_key(source_id) || self.quiet {
            return Some(SourceRef::Frame(source_id.clone()));
        }
        match (self.look)(source_id)? {
            Look::Frame(frame, next) => {
                if let Some(next) = next {
                    self.wake = Some(self.wake.map_or(next, |wake| wake.min(next)));
                }
                out.frames.insert(source_id.clone(), *frame);
                Some(SourceRef::Frame(source_id.clone()))
            }
            Look::Capture(spec) => Some(SourceRef::Capture(spec)),
        }
    }

    /// What `source`, a `scene` source, shows of scene `nested`, the ID its scene is
    /// planned under there (the scene, or a group's view through a keyframe): the
    /// nested scene, collected into `out`, then the source's own video chain when a
    /// filter of it runs, whose output is placed like any source's frame.
    /// The chain ([`ChainOwner::Placed`]) reads the scene's layer, or the scene's own
    /// chain's output when it has one, and goes in `out` once per shot for each ID.
    fn scened(
        &mut self,
        source: &Source,
        nested: SceneId,
        out: &mut Shot,
        path: &mut BTreeSet<SceneId>,
    ) -> SourceRef {
        self.collect(&nested, out, path);
        let owner = ChainOwner::Placed(source.id().clone(), nested.clone());
        if out.chains.contains_key(&owner) {
            return SourceRef::Placed(source.id().clone(), nested);
        }
        let input = key(&SourceRef::Scene(nested.clone()), out);
        let filters = source.filters().chain(FilterChain::Video);
        match Chain::of_filters(&owner, filters, input, self.assets) {
            Some(chain) => {
                self.add_chain(owner, chain, out);
                SourceRef::Placed(source.id().clone(), nested)
            }
            None => SourceRef::Scene(nested),
        }
    }

    /// Whether a filter of `source`'s video chain runs, so a `scene` source shows its
    /// scene as one filtered picture.
    fn filters_scene(&self, source: &Source) -> bool {
        // A scene source has no program, so the shown version is never read.
        Chain::of(source, GpuKey::Program, 0, self.assets).is_some()
    }

    /// What `source`, which is not a scene, shows: [`Self::look`]'s frame or capture,
    /// after the source's video chain when a filter of it runs. The chain goes in `out`,
    /// once per shot.
    fn shown(&mut self, source: &Source, out: &mut Shot) -> Option<SourceRef> {
        let id = source.id();
        let image = self.look(id, out)?;
        // A model's filters run over each item's layer of it, not over its stand-in:
        // `boxed` plans them where an item shows it.
        if out
            .frames
            .get(id)
            .is_some_and(|frame| frame.model.is_some())
        {
            return Some(image);
        }
        let owner = ChainOwner::Source(id.clone());
        if out.chains.contains_key(&owner) {
            return Some(SourceRef::Filtered(id.clone()));
        }
        // A shader source's program restarts when its stand-in shows a new frame.
        let shown = out.frames.get(id).map_or(0, |frame| frame.version);
        match Chain::of(source, key(&image, out), shown, self.assets) {
            Some(chain) => {
                // What a `scene_mask` reads is planned like a nested scene.
                self.add_chain(owner, chain, out);
                Some(SourceRef::Filtered(id.clone()))
            }
            None => Some(image),
        }
    }
}

/// What a drawing compositor keeps between frames in its [`ResourceCache`].
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum GpuKey {
    /// The upload of a source's stored frame.
    Frame(SourceId),
    /// The upload or import of what the pipeline captures.
    Capture(CaptureKey),
    /// The layer a nested scene is composited into, at its depth.
    Layer(SceneId, usize),
    /// The program scene at the canvas size, when the output is another size.
    Program,
    /// The program mix at the canvas size, transitions included, under the internal
    /// show scene's items: the show scene's bottom layer.
    UnderShow,
    /// The output of a source's or a scene's video chain: what its items show.
    Filtered(ChainOwner),
    /// The output of the filter at that index of a video chain, which the next one
    /// reads. The last filter draws into [`GpuKey::Filtered`] instead.
    Chain(ChainOwner, usize),
    /// The composite of a scene with a video chain, which the chain runs over:
    /// drawn once per frame, before any mix.
    Composite(SceneId),
    /// The layer an item with effects is drawn into before they run, as
    /// that scene draws it.
    ItemBox(SceneId, ItemId),
    /// A mix an output draws (`None` for the program of an output that names none), at
    /// the canvas size, which the output stage's chains run over.
    Mixed(Option<VideoMixId>),
    /// The view depth of a 3D scene whose video chain reads it,
    /// drawn after its composite, at the canvas size.
    ViewDepth(SceneId),
    /// One of a 3D scene's shadow maps: the view depth of its
    /// casters from its first or second light that casts shadows, at
    /// [`jstream_render::SHADOW_MAP_PX`] square.
    ShadowMap(SceneId, u8),
    /// A 3D scene drawn mirrored in its floor, for its chain's `floor_reflection`,
    /// and that picture's view depth.
    Reflection(SceneId),
    ReflectionDepth(SceneId),
    /// One of the three layers of a 3D scene's surface buffer, for its chain's
    /// screen-space reflections: its models' normals, their BRDF
    /// and their environment's reflection, drawn with its view depth at the canvas size.
    Surface(SceneId, u8),
    /// One of the three layers a model item's surface is drawn into with its layer, at
    /// its layer's size, when its scene's chain reads a surface buffer,
    /// merged into that buffer from there.
    ModelSurface(SceneId, ItemId, u8),
    /// A model item drawn through its scene's mirrored camera, for that reflection.
    ReflectedModel(SceneId, ItemId),
    /// A lit card's picture flat in its box, before it is lit into its
    /// [`GpuKey::ItemBox`].
    UnlitBox(SceneId, ItemId),
    /// A 3D scene's sky backdrop, seen through its camera, at the canvas size,
    /// and placed under its items. The compositor draws into it only when the sky asked
    /// for differs from the one it holds.
    Sky(SceneId),
    /// The sky a 3D scene's backdrop cross-fades from as a warp aimed ahead starts,
    /// drawn under its [`GpuKey::Sky`] while it fades.
    SkyLeaving(SceneId),
    /// A reflection probe's capture: its scene seen from its
    /// box's centre, as a panorama four faces wide and two high, kept between captures.
    ProbeMap(SceneId, ItemId),
    /// One of the six square faces a scene's probe captures, before they are resampled
    /// into its [`GpuKey::ProbeMap`].
    ProbeFace(SceneId, u8),
    /// A 3D model item's own view depth, through its scene's camera:
    /// what the scene's pass tests the items after it against.
    ModelDepth(SceneId, ItemId),
    /// A 3D scene's ground, seen through its camera, at the canvas size, and
    /// placed over its sky and under its items.
    Ground(SceneId),
}

/// A shadow map drawn for a scene in this run of the chains.
impl GpuKey {
    /// The names of the kinds [`Self::kind`] numbers, for the GPU memory log, and last
    /// the slot retired images count under.
    pub(crate) const KINDS: [&'static str; 25] = [
        "frame",
        "capture",
        "layer",
        "program",
        "under_show",
        "filtered",
        "chain",
        "composite",
        "item_box",
        "mixed",
        "view_depth",
        "shadow_map",
        "reflection",
        "reflection_depth",
        "surface",
        "model_surface",
        "reflected_model",
        "unlit_box",
        "sky",
        "sky_leaving",
        "probe_map",
        "probe_face",
        "model_depth",
        "ground",
        "retired",
    ];

    /// The slot of [`Self::KINDS`] that retired images count under.
    pub(crate) const RETIRED: usize = 24;

    /// Which of [`Self::KINDS`] this key is.
    pub(crate) fn kind(&self) -> usize {
        match self {
            Self::Frame(_) => 0,
            Self::Capture(_) => 1,
            Self::Layer(..) => 2,
            Self::Program => 3,
            Self::UnderShow => 4,
            Self::Filtered(_) => 5,
            Self::Chain(..) => 6,
            Self::Composite(_) => 7,
            Self::ItemBox(..) => 8,
            Self::Mixed(_) => 9,
            Self::ViewDepth(_) => 10,
            Self::ShadowMap(..) => 11,
            Self::Reflection(_) => 12,
            Self::ReflectionDepth(_) => 13,
            Self::Surface(..) => 14,
            Self::ModelSurface(..) => 15,
            Self::ReflectedModel(..) => 16,
            Self::UnlitBox(..) => 17,
            Self::Sky(_) => 18,
            Self::SkyLeaving(_) => 19,
            Self::ProbeMap(..) => 20,
            Self::ProbeFace(..) => 21,
            Self::ModelDepth(..) => 22,
            Self::Ground(_) => 23,
        }
    }
}

/// What the stage's cache and chains hold, by kind, in MiB, for the GPU memory log:
/// written as `kind=textures+attached` for each kind that holds any.
pub(crate) struct HeldBreakdown {
    pub(crate) textures: [u64; GpuKey::KINDS.len()],
    pub(crate) attached: [u64; GpuKey::KINDS.len()],
}

impl HeldBreakdown {
    pub(crate) fn of(cache: &ResourceCache<GpuKey>) -> Self {
        let mut held = Self {
            textures: [0; GpuKey::KINDS.len()],
            attached: [0; GpuKey::KINDS.len()],
        };
        cache.bytes_by(
            GpuKey::kind,
            GpuKey::RETIRED,
            &mut held.textures,
            &mut held.attached,
        );
        held
    }
}

#[cfg(test)]
#[test]
fn the_held_breakdown_names_only_the_kinds_that_hold_memory() {
    let mut held = HeldBreakdown {
        textures: [0; GpuKey::KINDS.len()],
        attached: [0; GpuKey::KINDS.len()],
    };
    held.textures[GpuKey::Program.kind()] = 16 << 20;
    held.textures[GpuKey::RETIRED] = 3 << 20;
    held.attached[GpuKey::Sky(SceneId::new("s")).kind()] = 5 << 20;
    assert_eq!(held.to_string(), "program=16+0 sky=0+5 retired=3+0");
    assert_eq!(
        GpuKey::KINDS[GpuKey::ModelDepth(SceneId::new("s"), ItemId::new("i")).kind()],
        "model_depth"
    );
}

impl std::fmt::Display for HeldBreakdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut first = true;
        for (name, (textures, attached)) in GpuKey::KINDS
            .iter()
            .zip(self.textures.iter().zip(&self.attached))
        {
            if *textures == 0 && *attached == 0 {
                continue;
            }
            if !first {
                f.write_str(" ")?;
            }
            first = false;
            write!(f, "{name}={}+{}", textures >> 20, attached >> 20)?;
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct DrawnShadow {
    /// Which of the scene's lights, as [`scene_lights`] lists them, casts it.
    pub(crate) light: usize,
    /// Where it is drawn.
    pub(crate) key: GpuKey,
    /// The light's view it is drawn through.
    pub(crate) camera: SceneCamera,
    /// How soft its edge is.
    pub(crate) softness: f32,
}

/// What a scene's shadow maps were last drawn of, and the maps: a
/// map is drawn again only when what casts into it, its light's view or the map itself
/// has changed since.
#[derive(Debug)]
pub(crate) struct KeptShadows {
    /// Everything that casts, in drawing order.
    casters: Vec<Caster>,
    /// Each map drawn: its layer, the light's view it was drawn through, and what the
    /// layer held after the draw.
    maps: Vec<(GpuKey, SceneCamera, jstream_render::Seen)>,
}

/// One thing a shadow map is drawn of.
#[derive(Debug, PartialEq)]
enum Caster {
    /// A card: what its picture covered, and where it is placed. Only where its alpha is
    /// at least one half casts (`composite.wgsl`'s `fs_depth`), so an opaque picture's
    /// new frames leave its shadow as it was (#1988).
    Card {
        image: jstream_render::Outline,
        placement: Placement,
        crop: Crop,
        opacity: f32,
    },
    /// A model: which upload, where its item places it, its pose, and its item's
    /// opacity, which sets how much of a shadow it casts.
    Model {
        model: jstream_render::SeenModel,
        geometry: ItemGeometry,
        lighting: jstream_media::model::Lighting,
        pose: Option<Arc<[jstream_media::model::rig::Mat4]>>,
        opacity: f32,
    },
}

/// What scene `pass`'s shadow maps are drawn of at `at`: of `items` the cards a view
/// depth draws ([`Compositor::render_view_depth`]), then the models that cast
/// ([`depth_models`]).
fn casters_of(
    items: &[Item<'_>],
    (cache, chains): (&ResourceCache<GpuKey>, &Chains),
    (shot, pass): (&Shot, &Pass),
    (at, canvas, camera): (MediaTime, FrameSize, SceneCamera),
    live: &LiveParams,
) -> Vec<Caster> {
    let cards = items
        .iter()
        .filter(|item| {
            item.visible && item.camera.is_some() && !matches!(item.placement, Placement::Layer(_))
        })
        .map(|item| Caster::Card {
            image: item.image.outline(),
            placement: item.placement,
            crop: item.crop,
            opacity: item.opacity,
        });
    let models = depth_models(
        (cache, chains),
        (shot, pass),
        (at, canvas, camera),
        live,
        DepthKind::Shadow,
    )
    .into_iter()
    .map(|drawn| Caster::Model {
        model: drawn.model.seen(),
        geometry: drawn.geometry,
        lighting: drawn.shown.lighting,
        pose: drawn.shown.pose.clone(),
        opacity: drawn.opacity,
    });
    cards.chain(models).collect()
}

/// The depth a scene that a video filter reads (`scene_mask`) is drawn at: as a scene
/// nested one level down, so what it nests counts toward [`MAX_NESTING`] the same way.
const REFERENCE_DEPTH: usize = 1;

/// The depth a scene with a video chain is composited at for its chain: the
/// program scene's. Its composite is drawn once per frame, however deep it is placed,
/// so its own nested scenes count toward [`MAX_NESTING`] from it, as a program scene's
/// do, and a filtered program scene draws as deep as an unfiltered one.
const COMPOSITE_DEPTH: usize = 0;

impl GpuKey {
    /// The item whose layer this is, or whose layer a chain drew this over: its box
    /// ([`Self::ItemBox`]), its effects' output, or for a model the output of its
    /// source's filters.
    pub(crate) fn boxed_item(&self) -> Option<(&SceneId, &ItemId)> {
        match self {
            Self::ItemBox(scene, item)
            | Self::Filtered(ChainOwner::Item(scene, item) | ChainOwner::Shown(_, scene, item)) => {
                Some((scene, item))
            }
            _ => None,
        }
    }

    /// The layer `scene` is drawn into for the video filters that read it.
    pub(crate) fn reference(scene: &SceneId) -> Self {
        Self::Layer(scene.clone(), REFERENCE_DEPTH)
    }
}

/// One step of the work a frame does once, before any mix draws: a source's video
/// chain, or a scene pass a chain reads, in an order where each comes after what it
/// reads ([`schedule_chains`]).
#[derive(Debug, PartialEq)]
enum ChainStep {
    /// A scene a `scene_mask` reads, or a scene that one nests. Boxed: a pass holds two
    /// cameras, which would make every step that size.
    Pass(Box<Pass>),
    /// An item with effects, drawn into its [`GpuKey::ItemBox`] before they run.
    Box(ChainOwner),
    /// The video chain of a source or a scene.
    Run(ChainOwner),
}

/// What a shot's frame slots held at one moment, by source ([`Shot::pin`]).
#[derive(Debug, Default)]
pub(crate) struct Pinned(BTreeMap<SourceId, Arc<crate::slot::Latest>>);

/// What [`compose`] draws: which mix, and whether as an output gets it.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct View<'a> {
    /// The mix to draw; `None` for the program.
    pub(crate) mix: Option<&'a VideoMixId>,
    /// Whether it is drawn for an output, through the master stage's video chain and
    /// `owner`'s. The editing canvas, previews and `video.snapshot` show the
    /// mix before the master stage.
    pub(crate) stage: bool,
    /// The output whose own video chain the frame runs through, for a frame drawn for
    /// that output alone.
    pub(crate) owner: Option<&'a OutputId>,
    /// What the shot's frame slots held when a frame sheet's picture was taken, drawn in
    /// place of what they hold now ([`Shot::pin`]). `None` draws what they hold now.
    pub(crate) pinned: Option<&'a Pinned>,
    /// Whether the program stage's render thread draws it: a still image's pixels are
    /// read only if they are held then, never decoded again there ([`crate::still`]).
    pub(crate) program: bool,
}

impl<'a> View<'a> {
    /// `mix` as the outputs drawing it get it, through `owner`'s own chain if any.
    pub(crate) fn output(mix: Option<&'a VideoMixId>, owner: Option<&'a OutputId>) -> Self {
        Self {
            mix,
            stage: true,
            owner,
            pinned: None,
            program: true,
        }
    }

    /// A monitored scene's own snapshot, as a preview stream of it shows it: before any
    /// output stage, drawn by the program stage's render thread.
    pub(crate) fn monitored() -> Self {
        Self {
            program: true,
            ..Self::default()
        }
    }

    /// `mix` before the master stage.
    #[cfg(test)]
    pub(crate) fn mix(mix: Option<&'a VideoMixId>) -> Self {
        Self {
            mix,
            ..Self::default()
        }
    }
}

/// The output stage a frame goes through ([`Shot::stage_of`]).
struct Stage<'s> {
    /// The mix's layer at the canvas size, which the first chain reads.
    mixed: GpuKey,
    master: Option<(&'s ChainOwner, &'s Chain)>,
    output: Option<(&'s ChainOwner, &'s Chain)>,
}

/// One composite in a frame: a scene at a nesting depth (the program scene is 0).
#[derive(Debug, PartialEq)]
struct Pass {
    scene: SceneId,
    depth: usize,
    /// Where the pass draws: its [`GpuKey::Layer`]. The last pass, the program scene,
    /// draws to the output instead.
    key: GpuKey,
    /// What the pass clears to, under its layers: the scene's background, or
    /// transparent.
    background: Color,
    /// The camera its scene draws through, `None` for a 2D scene.
    camera: Option<PassCamera>,
    layers: Vec<Layer>,
    /// Where its view depth is drawn ([`GpuKey::ViewDepth`]), for a 3D scene's
    /// composite whose chain has a filter that reads it; `None`
    /// for every other pass, which draws no depth.
    view_depth: Option<GpuKey>,
    /// Whether its chain also reads the scene's shadow maps, so
    /// the pass draws them when no model that receives them has.
    reads_shadows: bool,
    /// The floor mirror its chain reads, so the pass
    /// draws the scene mirrored there; `None` without such a filter, or a view depth.
    reflection: Option<FloorMirror>,
    /// Whether its chain reads the scene's surface buffer, so the
    /// pass draws it of the scene's models with the view depth.
    surface: bool,
    /// The pixels its scene asks to be drawn with where it is nested, which
    /// [`pinned`] says whether it gets; `None` for a scene without a resolution of its
    /// own.
    resolution: Option<FrameSize>,
    /// Its scene's own size, which [`pinned`] says whether it gets; `None`
    /// for a scene without one.
    size: Option<FrameSize>,
}

/// How a nested 3D scene with a resolution or a size of its own is seen:
/// through its camera onto a canvas of `pixels`, which stands for the box of its size
/// centred on the canvas (or the whole canvas), framed by `lens`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct OwnPixels {
    /// The pixels its pass, view depth, sky, ground, mirror, surface buffer and models'
    /// own layers have: its resolution, or its size, in its box's shape.
    pixels: FrameSize,
    /// What turns its camera into the one that sees its box on `pixels`.
    lens: Lens,
}

impl OwnPixels {
    /// How a 3D scene laid out on `canvas` is seen when its box is `layout` (its size,
    /// or the canvas) and it asks for `asked` pixels (its resolution, or its size).
    /// A camera's focal length and centre follow the canvas it is seen on, so `pixels`
    /// keeps the box's shape: `asked` itself when it has that shape (to a pixel), else
    /// as many pixels in that shape, each side 16 to 4096. `None` for an empty size.
    fn new(canvas: Canvas, layout: FrameSize, asked: FrameSize) -> Option<Self> {
        let (lw, lh) = (f64::from(layout.width()), f64::from(layout.height()));
        let (aw, ah) = (f64::from(asked.width()), f64::from(asked.height()));
        let shaped = (aw * lh - ah * lw).abs() <= lw.max(lh);
        let pixels = if shaped {
            asked
        } else {
            let height = (aw * ah * lh / lw).sqrt();
            let side = |v: f64| (v.round() as u32).clamp(16, 4096);
            FrameSize::new(side(height * lw / lh), side(height)).ok()?
        };
        (canvas.height > 0).then(|| Self {
            pixels,
            lens: Lens {
                zoom: lh / f64::from(canvas.height),
                scale: (f64::from(pixels.height()) / lh) as f32,
            },
        })
    }

    /// The canvas its camera is seen on.
    fn canvas(self) -> Canvas {
        Canvas {
            width: self.pixels.width(),
            height: self.pixels.height(),
        }
    }
}

/// What frames a nested 3D scene's camera on its box: seen on a
/// canvas of the box's shape, a camera's height spans its field of view, so the field
/// is narrowed (or widened) to the box's share of the canvas's height. Its depth of
/// field's blur, in canvas pixels, is counted in the box's pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Lens {
    /// The box's height over the canvas's: `tan(fov / 2)` is multiplied by it.
    zoom: f64,
    /// The box's pixels per canvas pixel.
    scale: f32,
}

impl Lens {
    /// `camera` as its scene is seen through it in its box.
    fn apply(self, camera: SceneCamera) -> SceneCamera {
        self.turned(camera, self.zoom, self.blur(camera))
    }

    /// The camera [`Self::apply`] made `camera` from, for what reports the scene's own.
    fn undo(self, camera: SceneCamera) -> SceneCamera {
        self.turned(camera, 1.0 / self.zoom, 1.0 / self.blur(camera))
    }

    /// What a camera's `blur_px` is multiplied by: a fixed aperture's blur grows with the
    /// square of the focal length the box's canvas gives it, so it takes the zoom; any
    /// other blur is in canvas pixels, so it takes the scale.
    fn blur(self, camera: SceneCamera) -> f32 {
        if camera.fixed_aperture {
            self.zoom as f32
        } else {
            self.scale
        }
    }

    fn turned(self, camera: SceneCamera, zoom: f64, blur: f32) -> SceneCamera {
        use jstream_protocol::{Finite32, MAX_BLUR_PX, MAX_FOV_DEG, MIN_FOV_DEG};
        let half = (f64::from(camera.fov_deg.get()) * 0.5).to_radians();
        let fov = ((half.tan() * zoom).atan() * 2.0).to_degrees() as f32;
        let fov = fov.clamp(MIN_FOV_DEG, MAX_FOV_DEG);
        let blurred = (camera.blur_px.get() * blur).clamp(0.0, MAX_BLUR_PX);
        SceneCamera {
            fov_deg: Finite32::new(fov).unwrap_or(camera.fov_deg),
            blur_px: Finite32::new(blurred).unwrap_or(camera.blur_px),
            ..camera
        }
    }
}

/// The committed cameras a pass resolves its camera from, so that live
/// values resolve the same way `State::effective_camera` does.
#[derive(Clone, Debug, PartialEq)]
struct PassCamera {
    /// The scene's own camera, or a keyframe scene's override.
    own: Option<SceneCamera>,
    /// For a keyframe scene, its parent and the parent's committed camera.
    parent: Option<(SceneId, Option<SceneCamera>)>,
    /// The framing camera a follow camera supplies, drawn through when the
    /// scene would otherwise be 2D.
    supplied: Option<SceneCamera>,
    /// Its family's camera motion and follow camera, when it has either.
    moves: Option<Arc<CameraMoves>>,
    /// Its scene family: whose live aim turns it.
    family: SceneId,
    /// The scene whose pass it is, which an editor's view names.
    scene: SceneId,
    /// The 3D group its family's camera rides with: its numbers are in
    /// that group's space, placed through the group item as each frame is drawn.
    /// `None` for a camera in the scene's own space.
    anchor: Groups,
    /// The Move its family's camera glides along while a Move between two of the
    /// family's members moves only the camera: drawn through instead of the
    /// committed camera until the Move ends.
    glide: Option<Arc<CameraGlide>>,
}

/// A Move between two members of a 3D scene's family that moves nothing but the camera:
/// the scene is drawn as it is, through its passes and its video chain, and
/// only its camera follows the Move's camera path.
#[derive(Debug, PartialEq)]
struct CameraGlide {
    /// When the Move started, on the media clock.
    start: MediaTime,
    /// The cameras it moves between and how, as the Move's tracks would be seen.
    cameras: TrackCameras,
}

impl CameraGlide {
    /// The camera at `at`, before the family's camera motion and live aim: the Move's
    /// one moving camera, its end once the Move is over.
    fn camera(&self, at: MediaTime) -> Option<SceneCamera> {
        self.cameras
            .sky_camera(false, transition::elapsed_ms(self.start, at))
    }
}

impl PassCamera {
    /// The camera it draws through with live cameras applied: `live` gives the live
    /// value set on a scene, `Some(None)` for a live removal. A keyframe scene draws its
    /// override, else its parent's camera; a keyframe of a 2D parent may have its own.
    /// A live removal of a parent's committed camera makes every keyframe 2D,
    /// overrides too, as committing it would drop them.
    fn resolve(
        &self,
        scene: &SceneId,
        live: impl Fn(&SceneId) -> Option<Option<SceneCamera>>,
    ) -> Option<SceneCamera> {
        let own = live(scene).unwrap_or(self.own);
        let drawn = match &self.parent {
            None => own,
            Some((parent, committed)) => {
                let parent = live(parent).unwrap_or(*committed);
                if parent.is_none() && committed.is_some() {
                    None
                } else {
                    own.or(parent)
                }
            }
        };
        drawn.or(self.supplied)
    }

    /// The camera it draws through with no live values.
    fn committed(&self) -> Option<SceneCamera> {
        match &self.parent {
            None => self.own,
            Some((_, parent)) => self.own.or(*parent),
        }
        .or(self.supplied)
    }

    /// [`Self::committed`], placed through the group it rides with as planned:
    /// a transition's end.
    fn placed(&self, canvas: Canvas) -> Option<SceneCamera> {
        let camera = self.committed()?;
        Some(match self.anchor.as_deref() {
            Some(anchor) => groups::place_camera_committed(anchor, camera, canvas),
            None => camera,
        })
    }
}

/// One item of a [`Pass`].
#[derive(Debug, PartialEq)]
struct Layer {
    /// The item it draws, whose live values override `placement` and `crop`.
    item: ItemId,
    /// The keyframe scene that draws it, if its pass is one: which live values apply.
    through: Option<Through>,
    /// The cached image the item shows: a frame's upload, the capture's, or the layer an
    /// earlier pass drew.
    image: GpuKey,
    placement: Placement,
    crop: Crop,
    opacity: f32,
    blend: BlendMode,
    /// The box of an item whose effects run: `image` is their output, placed over the
    /// box grown by their outset, uncropped.
    boxed: Option<Boxed>,
    /// Its track, for a group's child a transition moves inside the group's layer.
    moving: Option<Moving>,
    /// Its fade, for an item of the show scene fading in or out on its own.
    fading: Option<ShowFade>,
    /// Its motion modifiers: the moving child's both sides, else its own.
    motion: TrackMotion,
    /// The 3D groups it is placed through, as [`Placed::groups`].
    groups: Groups,
}

impl Shot {
    /// Keeps only the scenes, video chains and item boxes that `roots` read, at any
    /// depth: what a nested scene places, the boxes of its items with effects, a
    /// scene's or source's chain, the scenes its filters read and what a box reads. A
    /// scene goes with its chain, so planning it again plans both.
    fn keep_read<'r>(&mut self, roots: impl Iterator<Item = &'r SourceRef>) {
        let mut scenes = BTreeSet::new();
        let mut owners = BTreeSet::new();
        let mut stack: Vec<SourceRef> = roots.cloned().collect();
        while let Some(image) = stack.pop() {
            let owner = match image {
                SourceRef::Frame(_) | SourceRef::Capture(_) => continue,
                SourceRef::Filtered(id) => ChainOwner::Source(id),
                SourceRef::Placed(id, scene) => ChainOwner::Placed(id, scene),
                SourceRef::Boxed(scene, item) => ChainOwner::Item(scene, item),
                SourceRef::Scene(id) => {
                    if !scenes.insert(id.clone()) {
                        continue;
                    }
                    for placed in self.scenes.get(&id).into_iter().flatten() {
                        stack.push(placed.source.clone());
                        if placed.effects.is_some() {
                            stack.push(SourceRef::Boxed(id.clone(), placed.item.clone()));
                        }
                    }
                    ChainOwner::Scene(id)
                }
            };
            if !owners.insert(owner.clone()) {
                continue;
            }
            if let Some(planned) = self.boxes.get(&owner) {
                stack.push(planned.source.clone());
            }
            if let Some(shown) = self.shown_chain(&owner) {
                if let Some(chain) = self.chains.get(&shown) {
                    stack.extend(chain.scenes().cloned().map(SourceRef::Scene));
                }
                owners.insert(shown);
            }
            if let Some(chain) = self.chains.get(&owner) {
                stack.extend(chain.scenes().cloned().map(SourceRef::Scene));
                stack.extend(chain.input_scene().cloned().map(SourceRef::Scene));
            }
        }
        self.scenes.retain(|id, _| scenes.contains(id));
        self.chains.retain(|owner, _| owners.contains(owner));
        self.boxes.retain(|owner, _| owners.contains(owner));
    }

    /// Whether only items draw `frame`, uploaded under `key`: no video chain reads it
    /// (a chain's filters work in the frame's own texels) and it stands in for no model.
    /// Such an upload can be held at the size its items are drawn
    /// ([`ResourceCache::upload_drawn`], #1139).
    fn drawn_only(&self, key: &GpuKey, frame: &Frame) -> bool {
        frame.model.is_none() && !self.chains.values().any(|chain| chain.input == *key)
    }

    /// Whether a video chain or a model's reflection reads `key`'s image as texels: a
    /// chain's input or a filter's scene ([`Chain::reads`]), or the layer a model's
    /// reflection shows a scene from as a panorama. Such a layer is
    /// drawn at the canvas size. A model's texture is not among them: its draw
    /// records how finely it samples the picture, as an item's does.
    fn reads_texels(&self, key: &GpuKey) -> bool {
        self.chains
            .values()
            .any(|chain| chain.reads().any(|read| read == key))
            || self
                .maps
                .values()
                .filter_map(|maps| maps.reflection.as_ref())
                .any(|map| matches!(map, SourceRef::Scene(id) if GpuKey::reference(id) == *key))
    }

    /// How much of the resolution of `spec`'s capture, whose frames are `size`, its
    /// placements need: how much it is enlarged where it is shown most, over every pass,
    /// the program's and the video mixes', and every item whose effects draw it, as
    /// [`Self::scales`] measures a source's frame (0 when none places it). Its upload is
    /// held at the size its items draw it with that as the planned need
    /// ([`ResourceCache::upload_frame_drawn`], #1139). `None` when something reads its
    /// texels as they are, so it is uploaded whole: a video chain, whose filters work in
    /// the frame's own texels, or a model that shows it on a surface or reflects it.
    fn capture_need(&self, spec: &CaptureKey, size: FrameSize) -> Option<f32> {
        let key = GpuKey::Capture(spec.clone());
        let mapped = self
            .maps
            .values()
            .flat_map(ModelMaps::all)
            .any(|map| matches!(map, SourceRef::Capture(shown) if shown == spec));
        if mapped || self.chains.values().any(|chain| chain.input == key) {
            return None;
        }
        let extent = [size.width(), size.height()];
        let layers = self
            .drawn_passes()
            .flat_map(|pass| &pass.layers)
            .filter(|layer| layer.image == key)
            .map(|layer| magnification(layer.placement, layer.crop, extent));
        let boxes = self
            .boxes
            .values()
            .filter(|boxed| matches!(&boxed.source, SourceRef::Capture(shown) if shown == spec))
            .map(|boxed| magnification(boxed.placement, boxed.crop, extent));
        Some(layers.chain(boxes).fold(0.0, f32::max))
    }

    /// How much each source whose frame a layer draws is enlarged where it is shown
    /// most, in canvas pixels per pixel of the frame's extent: what its source should
    /// draw at to stay sharp. It is measured on every pass, the program's and
    /// the video mixes', from the placements the shot holds, not a gesture's live
    /// values, so a drag is measured once it commits. A source a video chain runs over
    /// counts as 1, since its filters' settings are in the frame's pixels. A source the
    /// shot draws only in a transition's tracks, or not at all, isn't listed. A legacy
    /// item draws nothing, and is left out, when
    /// [`legacy_quad`](jstream_protocol::legacy_quad) gives it no quad (#1168).
    pub(crate) fn scales(&self) -> BTreeMap<SourceId, f32> {
        let mut scales: BTreeMap<SourceId, f32> = BTreeMap::new();
        for layer in self.drawn_passes().flat_map(|pass| &pass.layers) {
            let GpuKey::Frame(id) = &layer.image else {
                continue;
            };
            let Some(frame) = self.frames.get(id) else {
                continue;
            };
            let scale = magnification(layer.placement, layer.crop, frame.extent);
            let most = scales.entry(id.clone()).or_insert(0.0);
            *most = most.max(scale);
        }
        // An item's effects draw its frame into their layer, as the item would.
        for boxed in self.boxes.values() {
            let SourceRef::Frame(id) = &boxed.source else {
                continue;
            };
            let Some(frame) = self.frames.get(id) else {
                continue;
            };
            let scale = magnification(boxed.placement, boxed.crop, frame.extent);
            let most = scales.entry(id.clone()).or_insert(0.0);
            *most = most.max(scale);
        }
        for (owner, chain) in &self.chains {
            if let ChainOwner::Source(id) = owner
                && chain.input == GpuKey::Frame(id.clone())
            {
                scales.insert(id.clone(), 1.0);
            }
        }
        scales
    }
}

/// How many canvas pixels each way one pixel of an image of `extent`, cropped by
/// `crop`, covers where `placement` puts it, along the axis it is enlarged most. 0 when
/// it draws nothing.
///
/// A legacy item draws nothing when [`legacy_quad`](jstream_protocol::legacy_quad) gives
/// no quad, the same rule `place::legacy` uses: the crop or a zero scale leaves nothing,
/// a field isn't finite, or a finite scale's size or a corner overflows `f32` (#1168).
/// The scale of an item that does draw is still `max(|scale.x|, |scale.y|)`.
fn magnification(placement: Placement, crop: Crop, extent: [u32; 2]) -> f32 {
    let scale = match placement {
        Placement::Legacy(transform) => legacy_magnification(transform, crop, extent),
        // Drawn at its own size.
        Placement::Layer(_) => 1.0,
        Placement::Geometry(geometry) => {
            let cut = ProtocolCrop {
                left: crop.left,
                top: crop.top,
                right: crop.right,
                bottom: crop.bottom,
            };
            let width = extent[0].saturating_sub(crop.left.saturating_add(crop.right));
            let height = extent[1].saturating_sub(crop.top.saturating_add(crop.bottom));
            match geometry.content(extent[0], extent[1], cut) {
                Ok(Some(content)) if width > 0 && height > 0 => {
                    (content.width / width as f32).max(content.height / height as f32)
                }
                _ => 0.0,
            }
        }
    };
    if scale.is_finite() { scale } else { 0.0 }
}

/// The legacy scale a drawn quad is enlarged by, or 0 when [`legacy_quad`] gives nothing.
///
/// [`legacy_quad`]: jstream_protocol::legacy_quad
fn legacy_magnification(transform: LegacyTransform, crop: Crop, extent: [u32; 2]) -> f32 {
    let Some(position) = jstream_protocol::Vec2::new(transform.position[0], transform.position[1])
    else {
        return 0.0;
    };
    let Some(scale) = jstream_protocol::Vec2::new(transform.scale[0], transform.scale[1]) else {
        return 0.0;
    };
    let Some(rotation_deg) = jstream_protocol::Finite32::new(transform.rotation_deg) else {
        return 0.0;
    };
    let transform = jstream_protocol::ItemTransform {
        position,
        scale,
        rotation_deg,
    };
    let cut = ProtocolCrop {
        left: crop.left,
        top: crop.top,
        right: crop.right,
        bottom: crop.bottom,
    };
    match jstream_protocol::legacy_quad(transform, cut, extent[0], extent[1]) {
        Ok(Some(_)) => scale.x.get().abs().max(scale.y.get().abs()),
        _ => 0.0,
    }
}

/// The composites a frame makes for the scene `program`, in order: every nested scene
/// before the scenes that place it, the program scene last.
///
/// A scene is rendered once per depth it is reached at, however often it is placed
/// there. A scene source more than [`MAX_NESTING`] levels below the program scene, or
/// one that shows a scene already being drawn further up (a cycle, which the graph
/// rejects), draws nothing. A scene with a video chain isn't composited
/// here: the chain phase draws it once per frame ([`schedule_chains`]), and the passes
/// here place its chain's output, the program scene's over the whole canvas.
fn schedule(shot: &Shot, program: &SceneId) -> Vec<Pass> {
    let owner = ChainOwner::Scene(program.clone());
    if shot.chains.contains_key(&owner) {
        let canvas = shot.canvas;
        let layers = ItemGeometry::covering_canvas(canvas.width, canvas.height)
            .map(|geometry| Layer {
                // No item: a live value never moves the whole picture.
                item: ItemId::new(""),
                through: None,
                image: GpuKey::Filtered(owner),
                placement: Placement::Geometry(geometry),
                crop: Crop::NONE,
                opacity: OPAQUE,
                blend: BlendMode::Normal,
                boxed: None,
                moving: None,
                fading: None,
                motion: TrackMotion::same(ItemId::new(""), Arc::from([])),
                groups: None,
            })
            .into_iter()
            .collect();
        return vec![Pass {
            scene: program.clone(),
            depth: 0,
            key: GpuKey::Layer(program.clone(), 0),
            // The chain's output has the background in it already, and is flat.
            background: Color::TRANSPARENT,
            camera: None,
            layers,
            view_depth: None,
            reads_shadows: false,
            reflection: None,
            surface: false,
            resolution: None,
            size: None,
        }];
    }
    let mut passes = Vec::new();
    let mut done = BTreeSet::new();
    let mut path = BTreeSet::new();
    visit(shot, program, 0, &mut path, &mut done, &mut passes);
    passes
}

/// Where [`visit`] puts the passes it schedules.
trait Passes {
    /// Takes `pass`, after every pass it reads.
    fn pass(&mut self, pass: Pass);

    /// Called when a pass places the output of `owner`'s video chain, before the pass
    /// is taken. A mix's passes ignore it: every chain runs before any mix draws.
    fn filtered(&mut self, _shot: &Shot, _owner: &ChainOwner, _done: &mut BTreeSet<GpuKey>) {}
}

impl Passes for Vec<Pass> {
    fn pass(&mut self, pass: Pass) {
        self.push(pass);
    }
}

/// The work a frame does once, before any mix draws, in order: each video chain after
/// what it reads, and each pass after the chains of what it places and the scenes it
/// nests. A source's chain reads its frame, and a scene's its composite, drawn at
/// [`COMPOSITE_DEPTH`] into [`GpuKey::Composite`]. A scene a chain's filter reads
/// (`scene_mask`) is drawn at [`REFERENCE_DEPTH`] into [`GpuKey::reference`], or read
/// from its own chain's output when it has one. The graph refuses a cycle through a
/// filter's scene reference; were one there, the chain that closes it would
/// read its owner's output from the frame before.
fn schedule_chains(shot: &Shot) -> Vec<ChainStep> {
    let mut order = ChainOrder::default();
    let mut done = BTreeSet::new();
    // A model's layer without effects reads nothing a chain draws, so it is drawn
    // first, before any pass that shows it. One with a live texture or
    // reflection (decision 5) is drawn after the chains and scenes those read, and
    // after the plain models, which a scene it reads may show.
    for mapped in [false, true] {
        for owner in shot.boxes.keys() {
            if shot.chains.contains_key(owner)
                || shot.shown_chain(owner).is_some()
                || order.maps_of(shot, owner).is_some() != mapped
            {
                continue;
            }
            order.maps(shot, owner, &mut done);
            order.steps.push(ChainStep::Box(owner.clone()));
        }
    }
    for owner in shot.chains.keys() {
        order.chain(shot, owner, &mut done);
    }
    order.steps
}

#[derive(Default)]
struct ChainOrder {
    steps: Vec<ChainStep>,
    /// The chains already in `steps`.
    ran: BTreeSet<ChainOwner>,
    /// The chains being ordered, whose scenes are being scheduled.
    open: BTreeSet<ChainOwner>,
}

impl ChainOrder {
    /// The maps of the model item `owner` draws, when it has any.
    fn maps_of<'s>(&self, shot: &'s Shot, owner: &ChainOwner) -> Option<&'s ModelMaps> {
        match &shot.boxes.get(owner)?.source {
            SourceRef::Frame(source) => shot.maps.get(source),
            _ => None,
        }
    }

    /// Schedules what the model item `owner`'s texture and reflection read,
    /// before its layer is drawn.
    fn maps(&mut self, shot: &Shot, owner: &ChainOwner, done: &mut BTreeSet<GpuKey>) {
        let Some(maps) = self.maps_of(shot, owner) else {
            return;
        };
        for map in maps.all() {
            match map {
                SourceRef::Filtered(source) => {
                    self.chain(shot, &ChainOwner::Source(source.clone()), done);
                }
                SourceRef::Placed(source, scene) => {
                    self.chain(
                        shot,
                        &ChainOwner::Placed(source.clone(), scene.clone()),
                        done,
                    );
                }
                SourceRef::Scene(inner) => {
                    let read = ChainOwner::Scene(inner.clone());
                    if shot.chains.contains_key(&read) {
                        self.chain(shot, &read, done);
                    } else {
                        visit(
                            shot,
                            inner,
                            REFERENCE_DEPTH,
                            &mut BTreeSet::new(),
                            done,
                            self,
                        );
                    }
                }
                SourceRef::Frame(_) | SourceRef::Capture(_) | SourceRef::Boxed(..) => {}
            }
        }
    }

    fn chain(&mut self, shot: &Shot, owner: &ChainOwner, done: &mut BTreeSet<GpuKey>) {
        if self.ran.contains(owner) || !self.open.insert(owner.clone()) {
            return;
        }
        if let Some(chain) = shot.chains.get(owner) {
            // An item's effects read what the item shows.
            if let Some(boxed) = shot.boxes.get(owner) {
                match &boxed.source {
                    SourceRef::Filtered(source) => {
                        self.chain(shot, &ChainOwner::Source(source.clone()), done);
                    }
                    SourceRef::Placed(source, scene) => {
                        let read = ChainOwner::Placed(source.clone(), scene.clone());
                        self.chain(shot, &read, done);
                    }
                    SourceRef::Scene(inner) => {
                        let read = ChainOwner::Scene(inner.clone());
                        if shot.chains.contains_key(&read) {
                            self.chain(shot, &read, done);
                        } else {
                            visit(
                                shot,
                                inner,
                                REFERENCE_DEPTH,
                                &mut BTreeSet::new(),
                                done,
                                self,
                            );
                        }
                    }
                    SourceRef::Frame(_) | SourceRef::Capture(_) | SourceRef::Boxed(..) => {}
                }
            }
            // A `scene` source's chain reads its scene's layer, or the scene's own
            // chain's output.
            match &chain.input {
                GpuKey::Layer(scene, depth) => {
                    visit(shot, scene, *depth, &mut BTreeSet::new(), done, self);
                }
                GpuKey::Filtered(read) => self.chain(shot, read, done),
                _ => {}
            }
            for scene in chain.scenes() {
                let read = ChainOwner::Scene(scene.clone());
                if shot.chains.contains_key(&read) {
                    self.chain(shot, &read, done);
                } else {
                    visit(
                        shot,
                        scene,
                        REFERENCE_DEPTH,
                        &mut BTreeSet::new(),
                        done,
                        self,
                    );
                }
            }
            if let ChainOwner::Scene(scene) = owner {
                visit_into(
                    shot,
                    (scene, COMPOSITE_DEPTH, GpuKey::Composite(scene.clone())),
                    &mut BTreeSet::new(),
                    done,
                    self,
                );
            }
            // The layer the chain reads is drawn first: an item's effects', unless its
            // model's source's filters, which read it, drew it before them.
            let drawn = match owner {
                ChainOwner::Shown(_, scene, item) => {
                    Some(ChainOwner::Item(scene.clone(), item.clone()))
                }
                _ if matches!(chain.input, GpuKey::ItemBox(..)) => Some(owner.clone()),
                _ => None,
            }
            .filter(|drawn| shot.boxes.contains_key(drawn));
            if let Some(drawn) = drawn {
                self.maps(shot, &drawn, done);
                self.steps.push(ChainStep::Box(drawn));
            }
        }
        self.open.remove(owner);
        self.ran.insert(owner.clone());
        self.steps.push(ChainStep::Run(owner.clone()));
    }
}

impl Passes for ChainOrder {
    fn pass(&mut self, pass: Pass) {
        self.steps.push(ChainStep::Pass(Box::new(pass)));
    }

    fn filtered(&mut self, shot: &Shot, owner: &ChainOwner, done: &mut BTreeSet<GpuKey>) {
        self.chain(shot, owner, done);
    }
}

/// What an item with a layer of its own shows: its effects' output, once
/// they are scheduled, or for a model without effects the layer as drawn.
fn boxed_key(
    shot: &Shot,
    owner: ChainOwner,
    done: &mut BTreeSet<GpuKey>,
    passes: &mut impl Passes,
) -> GpuKey {
    if shot.chains.contains_key(&owner) {
        passes.filtered(shot, &owner, done);
        GpuKey::Filtered(owner)
    } else if let Some(shown) = shot.shown_chain(&owner) {
        // A model without effects shows what its source's filters drew over it.
        passes.filtered(shot, &shown, done);
        GpuKey::Filtered(shown)
    } else {
        match owner {
            ChainOwner::Item(scene, item) => GpuKey::ItemBox(scene, item),
            other => GpuKey::Filtered(other),
        }
    }
}

/// Schedules scene `id` at `depth` into its [`GpuKey::Layer`], after what it reads.
fn visit(
    shot: &Shot,
    id: &SceneId,
    depth: usize,
    path: &mut BTreeSet<SceneId>,
    done: &mut BTreeSet<GpuKey>,
    passes: &mut impl Passes,
) -> GpuKey {
    let key = GpuKey::Layer(id.clone(), depth);
    visit_into(shot, (id, depth, key.clone()), path, done, passes);
    key
}

/// Schedules scene `id` at `depth` into `key`, once, after the passes and chains of
/// what it places. A nested scene with a chain is placed as its chain's output.
fn visit_into(
    shot: &Shot,
    (id, depth, key): (&SceneId, usize, GpuKey),
    path: &mut BTreeSet<SceneId>,
    done: &mut BTreeSet<GpuKey>,
    passes: &mut impl Passes,
) {
    if !done.insert(key.clone()) {
        return;
    }
    path.insert(id.clone());
    let mut layers = Vec::new();
    for placed in shot.scenes.get(id).map(Vec::as_slice).unwrap_or(&[]) {
        let image = match &placed.source {
            // The item's effects' output, after what it shows.
            // A model's layer without effects is shown as drawn.
            _ if placed.effects.is_some() => boxed_key(
                shot,
                ChainOwner::Item(id.clone(), placed.item.clone()),
                done,
                passes,
            ),
            // A moving child with effects shows their output, placed by its track.
            SourceRef::Boxed(scene, item) if placed.moving.is_some() => boxed_key(
                shot,
                ChainOwner::Item(scene.clone(), item.clone()),
                done,
                passes,
            ),
            SourceRef::Boxed(..) => continue,
            SourceRef::Frame(source) => GpuKey::Frame(source.clone()),
            SourceRef::Capture(spec) => GpuKey::Capture(spec.clone()),
            SourceRef::Filtered(source) => {
                let owner = ChainOwner::Source(source.clone());
                passes.filtered(shot, &owner, done);
                GpuKey::Filtered(owner)
            }
            // Its chain reads the scene at depth 1, so its nesting restarts there.
            SourceRef::Placed(source, inner) => {
                if path.contains(inner) {
                    continue;
                }
                let owner = ChainOwner::Placed(source.clone(), inner.clone());
                passes.filtered(shot, &owner, done);
                GpuKey::Filtered(owner)
            }
            SourceRef::Scene(inner) => {
                if depth >= MAX_NESTING {
                    tracing::debug!(
                        scene = %inner,
                        max = MAX_NESTING,
                        "nested scene is past the depth bound; not drawn"
                    );
                    continue;
                }
                if path.contains(inner) {
                    continue;
                }
                let owner = ChainOwner::Scene(inner.clone());
                if shot.chains.contains_key(&owner) {
                    passes.filtered(shot, &owner, done);
                    GpuKey::Filtered(owner)
                } else {
                    visit(shot, inner, depth + 1, path, done, passes)
                }
            }
        };
        layers.push(Layer {
            item: placed.item.clone(),
            through: placed.through.clone(),
            image,
            placement: placed.placement,
            crop: placed.crop,
            opacity: placed.opacity,
            blend: placed.blend,
            boxed: placed.effects,
            moving: placed.moving.clone(),
            fading: placed.fading,
            motion: placed.motion.clone(),
            groups: placed.groups.clone(),
        });
    }
    path.remove(id);
    let chain = shot.chains.get(&ChainOwner::Scene(id.clone()));
    let view_depth = (matches!(key, GpuKey::Composite(_))
        && shot.cameras.contains_key(id)
        && chain.is_some_and(Chain::reads_depth))
    .then(|| GpuKey::ViewDepth(id.clone()));
    let reads_shadows = view_depth.is_some() && chain.is_some_and(Chain::reads_shadows);
    let reflection = view_depth.as_ref().and(chain).and_then(Chain::reflection);
    let surface = view_depth.is_some() && chain.is_some_and(Chain::reads_surface);
    passes.pass(Pass {
        scene: id.clone(),
        depth,
        key,
        background: shot.background(id),
        camera: shot.cameras.get(id).cloned(),
        layers,
        view_depth,
        reads_shadows,
        reflection,
        surface,
        resolution: shot.resolutions.get(id).copied(),
        size: shot.sizes.get(id).copied(),
    });
}

/// The video filters `scene` shows: its own, or its parent's for a keyframe scene,
/// which has none of its own.
fn scene_filters<'s>(state: &'s State, scene: &'s GraphScene) -> &'s [Filter] {
    scene
        .variant_of()
        .and_then(|parent| state.scene(parent))
        .unwrap_or(scene)
        .filters()
        .chain(FilterChain::Video)
}

/// Whether `item`, which places a scene, shows it exactly as the scene draws on the
/// canvas: over the whole canvas, unrotated and uncropped.
fn covers(item: &GraphItem, canvas: Canvas) -> bool {
    if *item.crop() != ProtocolCrop::NONE {
        return false;
    }
    match item.placement() {
        GraphPlacement::Geometry(geometry) => {
            ItemGeometry::covering_canvas(canvas.width, canvas.height).is_ok_and(|whole| {
                geometry.center == whole.center
                    && geometry.size == whole.size
                    && geometry.rotation_deg.get() == 0.0
                    && geometry.is_neutral_3d()
            })
        }
        GraphPlacement::Legacy(transform) => {
            *transform == jstream_protocol::ItemTransform::IDENTITY
        }
        _ => false,
    }
}

/// An item's box for a transition: its geometry, or the box its legacy transform draws
/// for an image of `size` (the canvas when unknown, as for the captured display). `None`
/// when the crop or the scale leaves nothing. A legacy negative scale's reflection is
/// not kept while the item moves.
fn endpoint_geometry(
    item: &GraphItem,
    size: Option<[u32; 2]>,
    canvas: Canvas,
) -> Option<ItemGeometry> {
    match item.placement() {
        GraphPlacement::Geometry(geometry) => Some(*geometry),
        GraphPlacement::Legacy(transform) => {
            let [width, height] = size.unwrap_or([canvas.width, canvas.height]);
            ItemGeometry::from_legacy(*transform, *item.crop(), width, height)
                .ok()
                .flatten()
                .map(|boxed| boxed.geometry)
        }
        _ => None,
    }
}

/// The compositor's placement for an item's stored one, in the same form: a
/// legacy transform is evaluated against the frame's size when it is drawn.
fn placement(placement: &GraphPlacement) -> Placement {
    match placement {
        GraphPlacement::Geometry(geometry) => Placement::Geometry(*geometry),
        GraphPlacement::Legacy(transform) => Placement::Legacy(LegacyTransform {
            position: [transform.position.x.get(), transform.position.y.get()],
            scale: [transform.scale.x.get(), transform.scale.y.get()],
            rotation_deg: transform.rotation_deg.get(),
        }),
        // A placement form newer than this engine draws nothing rather than guessing.
        _ => Placement::Legacy(LegacyTransform {
            scale: [0.0, 0.0],
            ..LegacyTransform::IDENTITY
        }),
    }
}

/// The live values the engine publishes on the render parameter channel:
/// each item's placement or crop as a gesture holds it now, overriding the one in the
/// [`Shot`] until the gesture ends. The render thread and the snapshot thread apply it as
/// they draw, so a live value needs no new snapshot. Built on the control side; the
/// render thread only looks items up in it, which allocates nothing.
///
/// A value addressed to a keyframe scene (#846) is kept apart from the item's own: it
/// shows only where that keyframe draws the item. Where a keyframe draws the item and
/// holds no live value of a field, the item's own live value shows if the keyframe
/// doesn't override that field, since the field follows the parent there.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct LiveParams {
    items: BTreeMap<ItemId, LiveItem>,
    /// Live cameras, by the scene whose `scene.set_camera` set them: `None`
    /// is a live removal.
    cameras: BTreeMap<SceneId, Option<SceneCamera>>,
    /// The zoom steps `scene.zoom_camera` asked for each scene family's follow camera
    /// since the engine started, in (negative: out). A follow camera takes
    /// the steps asked for since it started.
    zooms: BTreeMap<SceneId, i64>,
    /// Each scene family's live aim: the pan, tilt and zoom
    /// `scene.drive_camera` and `scene.aim_camera` gave its camera, drawn on top of the
    /// camera and its moves. A family without one draws its camera as it is.
    aims: BTreeMap<SceneId, crate::aim::Aim>,
    /// Each piloted scene family's pilot (`pilot.set_enabled`): it replaces the family's
    /// camera as everything else places it, the live aim's zoom kept.
    pilots: BTreeMap<SceneId, crate::pilot::Drawn>,
    /// Each vehicle a pilot drives, by its item: it replaces the item's position and
    /// turn as its live values place it, before its motion.
    vehicles: BTreeMap<ItemId, crate::pilot::VehicleDrawn>,
    /// An editor's view of one scene (`preview.set_view`): that scene's pass
    /// is drawn through this camera as it is, nothing moving it. Only the preview
    /// thread sets it, on its own copy, for the one stream that shows the view.
    view: Option<(SceneId, SceneCamera)>,
}

/// One item's live values: its own, and those addressed to each keyframe scene.
#[derive(Clone, Debug, Default, PartialEq)]
struct LiveItem {
    own: LiveFields,
    keyframes: BTreeMap<SceneId, LiveFields>,
}

/// The live values of one item as one scene draws it: either may be absent, leaving
/// the shot's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LiveFields {
    placement: Option<Placement>,
    crop: Option<Crop>,
}

/// The ID a shot plans group `group` under where the keyframe scene `keyframe` draws it
/// with overrides of its children: a view of the group with its own
/// layer, chains and boxes, since the group's own layer is shared by every scene that
/// places it. It starts with a control character and gives the group's length, so
/// [`view_of`] reads both IDs back; a scene of the collection with the same ID wins.
fn view_id(group: &SceneId, keyframe: &SceneId) -> SceneId {
    SceneId::new(format!("\u{1}{}:{group}{keyframe}", group.as_str().len()))
}

/// The ID a transition shot draws the group at track `index` under when its children
/// move inside its layer ([`transition::Inside`]), or are held there as a retargeted
/// transition found them. A control character starts it, as for [`view_id`].
fn inner_id(index: usize) -> SceneId {
    SceneId::new(format!("\u{2}{index}"))
}

/// The ID of a group at track `index` inside the group drawn as `parent`.
fn nested_inner_id(parent: &SceneId, index: usize) -> SceneId {
    SceneId::new(format!("{parent}/{index}"))
}

/// The ID a shot plans group `group` under as the keyframe scene `keyframe` draws it,
/// for tests.
#[cfg(test)]
pub(crate) fn group_view(group: &SceneId, keyframe: &SceneId) -> SceneId {
    view_id(group, keyframe)
}

/// The group and keyframe scene a [`view_id`] names.
fn view_of(id: &SceneId) -> Option<(SceneId, SceneId)> {
    let rest = id.as_str().strip_prefix('\u{1}')?;
    let (len, rest) = rest.split_once(':')?;
    let len: usize = len.parse().ok()?;
    let group = rest.get(..len)?;
    let keyframe = rest.get(len..)?;
    Some((SceneId::new(group), SceneId::new(keyframe)))
}

/// The keyframe scene a layer draws its item through, for its live values: which
/// keyframe, and which of the fields a live value can set it overrides.
#[derive(Clone, Debug, PartialEq)]
struct Through {
    keyframe: SceneId,
    geometry: bool,
    crop: bool,
}

impl Through {
    /// How `scene` draws `item`: `None` unless `scene` is a keyframe scene.
    fn of(scene: &GraphScene, item: &ItemId) -> Option<Self> {
        scene.variant_of()?;
        let overrides = scene.overrides().get(item);
        Some(Self {
            keyframe: scene.id().clone(),
            geometry: overrides.is_some_and(|o| o.geometry.is_some()),
            crop: overrides.is_some_and(|o| o.crop.is_some()),
        })
    }
}

impl LiveParams {
    /// The overrides `values` set, later ones winning. Each is an `item.set_transform`,
    /// `item.set_geometry` or `item.set_crop`, with the keyframe scene it addresses, if
    /// any; any other edit sets nothing.
    pub(crate) fn from_values<'a>(
        values: impl IntoIterator<Item = (Option<&'a SceneId>, &'a Edit)>,
    ) -> Self {
        let mut items: BTreeMap<ItemId, LiveItem> = BTreeMap::new();
        let mut cameras = BTreeMap::new();
        for (keyframe, value) in values {
            let (item_id, placement, cut) = match value {
                Edit::SceneSetCamera { scene_id, camera } => {
                    cameras.insert(scene_id.clone(), *camera);
                    continue;
                }
                Edit::ItemSetTransform {
                    item_id, transform, ..
                } => (
                    item_id,
                    Some(placement(&GraphPlacement::Legacy(*transform))),
                    None,
                ),
                Edit::ItemSetGeometry {
                    item_id, geometry, ..
                } => (
                    item_id,
                    Some(placement(&GraphPlacement::Geometry(*geometry))),
                    None,
                ),
                Edit::ItemSetCrop {
                    item_id, crop: c, ..
                } => (item_id, None, Some(crop(c))),
                _ => continue,
            };
            let item = items.entry(item_id.clone()).or_default();
            let fields = match keyframe {
                Some(keyframe) => item.keyframes.entry(keyframe.clone()).or_default(),
                None => &mut item.own,
            };
            if placement.is_some() {
                fields.placement = placement;
            }
            if cut.is_some() {
                fields.crop = cut;
            }
        }
        Self {
            items,
            cameras,
            zooms: BTreeMap::new(),
            aims: BTreeMap::new(),
            pilots: BTreeMap::new(),
            vehicles: BTreeMap::new(),
            view: None,
        }
    }

    /// These values with `scene` drawn through the editor's view `camera`,
    /// for one preview stream's pictures.
    pub(crate) fn with_view(&self, scene: SceneId, camera: SceneCamera) -> Self {
        Self {
            view: Some((scene, camera)),
            ..self.clone()
        }
    }

    /// The editor's view these values draw, with the scene it is of, for tests.
    #[cfg(test)]
    pub(crate) fn view(&self) -> Option<&(SceneId, SceneCamera)> {
        self.view.as_ref()
    }

    /// The editor's view `planned`'s scene is drawn through, if it has one.
    fn view_of(&self, planned: Option<&PassCamera>) -> Option<SceneCamera> {
        match (&self.view, planned) {
            (Some((scene, camera)), Some(planned)) if *scene == planned.scene => Some(*camera),
            _ => None,
        }
    }

    /// Whether `pass` is drawn through an editor's view: its camera isn't the scene's,
    /// so `scene.drawn_camera` doesn't note it.
    fn views(&self, pass: &Pass) -> bool {
        self.view_of(pass.camera.as_ref()).is_some()
    }

    /// With `zooms` as the zoom steps asked for each scene family's follow camera.
    pub(crate) fn with_zooms(mut self, zooms: BTreeMap<SceneId, i64>) -> Self {
        self.zooms = zooms;
        self
    }

    /// The zoom steps asked for `family`'s follow camera.
    pub(crate) fn zooms(&self, family: &SceneId) -> i64 {
        self.zooms.get(family).copied().unwrap_or(0)
    }

    /// With `aims` as each scene family's live aim.
    pub(crate) fn with_aims(mut self, aims: BTreeMap<SceneId, crate::aim::Aim>) -> Self {
        self.aims = aims;
        self
    }

    /// Whether a drive or a glide moves any scene family's live aim, or did
    /// last: a picture drawn through it changes with time.
    pub(crate) fn aims_move(&self) -> bool {
        self.aims.values().any(crate::aim::Aim::moves)
    }

    /// With `pilots` as each piloted scene family's pilot.
    pub(crate) fn with_pilots(mut self, pilots: BTreeMap<SceneId, crate::pilot::Drawn>) -> Self {
        self.pilots = pilots;
        self
    }

    /// With `vehicles` as each driven vehicle, by its item.
    pub(crate) fn with_vehicles(
        mut self,
        vehicles: BTreeMap<ItemId, crate::pilot::VehicleDrawn>,
    ) -> Self {
        self.vehicles = vehicles;
        self
    }

    /// Whether a pilot moves a vehicle, or glides one home: a picture of it changes with
    /// time.
    pub(crate) fn vehicles_move(&self) -> bool {
        self.vehicles
            .values()
            .any(crate::pilot::VehicleDrawn::moves)
    }

    /// Each driven vehicle, for tests.
    #[cfg(test)]
    pub(crate) fn vehicles(&self) -> &BTreeMap<ItemId, crate::pilot::VehicleDrawn> {
        &self.vehicles
    }

    /// [`Self::apply_to`], then the pose a pilot drives `item` to at `at`, if it drives it.
    fn apply_at(
        &self,
        item: &ItemId,
        through: Option<&Through>,
        (placement, crop): (Placement, Crop),
        at: MediaTime,
    ) -> (Placement, Crop) {
        let (placement, crop) = self.apply_to(item, through, placement, crop);
        let Some(driven) = self.vehicles.get(item) else {
            return (placement, crop);
        };
        let placement = match placement {
            Placement::Geometry(geometry) => Placement::Geometry(driven.apply(geometry, at)),
            Placement::Layer(geometry) => Placement::Layer(driven.apply(geometry, at)),
            other => other,
        };
        (placement, crop)
    }

    /// Each piloted scene family's pilot, for tests.
    #[cfg(test)]
    pub(crate) fn pilots(&self) -> &BTreeMap<SceneId, crate::pilot::Drawn> {
        &self.pilots
    }

    /// Whether a pilot moves any scene family's camera, or glides it back: a picture
    /// drawn through it changes with time.
    pub(crate) fn pilots_move(&self) -> bool {
        self.pilots.values().any(crate::pilot::Drawn::moves)
    }

    /// `camera`, `family`'s camera as everything else places it at `at`, as the family's
    /// pilot draws it, if it has one.
    fn piloted(&self, family: &SceneId, camera: SceneCamera, at: MediaTime) -> SceneCamera {
        match self.pilots.get(family) {
            Some(pilot) => pilot.apply(camera, at),
            None => camera,
        }
    }

    /// `camera`, `family`'s camera as it moves at `at`, turned by the family's live aim.
    fn aimed(&self, family: &SceneId, camera: SceneCamera, at: MediaTime) -> SceneCamera {
        match self.aims.get(family) {
            Some(aim) => aim.apply(camera, at),
            None => camera,
        }
    }

    /// The camera `pass` draws through, with live cameras applied as
    /// `State::effective_camera` applies committed ones: the parent's live
    /// value, a removal included, decides whether a keyframe scene is 3D, and the
    /// keyframe's own live value replaces its override.
    fn camera(&self, pass: &Pass) -> Option<SceneCamera> {
        self.camera_of(&pass.scene, pass.camera.as_ref())
    }

    /// The camera scene `scene`, planned with `camera`, draws through with its live
    /// camera applied, before its camera motion.
    fn camera_of(&self, scene: &SceneId, camera: Option<&PassCamera>) -> Option<SceneCamera> {
        let live = |scene: &SceneId| self.cameras.get(scene).copied();
        match camera {
            Some(camera) => camera.resolve(scene, live),
            None => live(scene).flatten(),
        }
    }

    /// The own live placement and crop of `item_id`, those not addressed to a keyframe
    /// scene, for tests.
    #[cfg(test)]
    pub(crate) fn item(&self, item_id: &ItemId) -> Option<(Option<Placement>, Option<Crop>)> {
        self.items
            .get(item_id)
            .map(|live| (live.own.placement, live.own.crop))
    }

    /// `placement` and `crop`, item `item`'s as a scene draws it, through the keyframe
    /// scene `through` if it is one, with its live values applied.
    fn apply_to(
        &self,
        item: &ItemId,
        through: Option<&Through>,
        placement: Placement,
        crop: Crop,
    ) -> (Placement, Crop) {
        let Some(live) = self.items.get(item) else {
            return (placement, crop);
        };
        let Some(through) = through else {
            return (
                live.own.placement.unwrap_or(placement),
                live.own.crop.unwrap_or(crop),
            );
        };
        let keyed = live.keyframes.get(&through.keyframe);
        // A field the keyframe doesn't override follows the parent, live value and all.
        (
            keyed
                .and_then(|fields| fields.placement)
                .or(live.own.placement.filter(|_| !through.geometry))
                .unwrap_or(placement),
            keyed
                .and_then(|fields| fields.crop)
                .or(live.own.crop.filter(|_| !through.crop))
                .unwrap_or(crop),
        )
    }
}

fn crop(crop: &ProtocolCrop) -> Crop {
    Crop {
        left: crop.left,
        top: crop.top,
        right: crop.right,
        bottom: crop.bottom,
    }
}

/// How long the snapshot thread waits before it tries an adapter again after an open
/// failed. Each failure in a row doubles it, up to [`MAX_RETRY`]. Until then a snapshot
/// answers with the cached error at once, so a machine without an adapter does not
/// pay for a full adapter probe on every call.
const FIRST_RETRY: Duration = Duration::from_secs(5);
const MAX_RETRY: Duration = Duration::from_secs(300);

/// The last failed compositor open, and when the next attempt is allowed.
#[derive(Default)]
pub(crate) struct OpenBackoff {
    failed: Option<(ProtocolError, Instant, Duration)>,
}

impl OpenBackoff {
    /// The cached error while `now` is still inside the wait after a failure.
    pub(crate) fn cached(&self, now: Instant) -> Option<ProtocolError> {
        match &self.failed {
            Some((error, at, wait)) if now.saturating_duration_since(*at) < *wait => {
                Some(error.clone())
            }
            _ => None,
        }
    }

    /// Records a failed open at `now`. The wait doubles from [`FIRST_RETRY`].
    pub(crate) fn failed(&mut self, error: ProtocolError, now: Instant) {
        let wait = match &self.failed {
            Some((_, _, wait)) => (*wait * 2).min(MAX_RETRY),
            None => FIRST_RETRY,
        };
        self.failed = Some((error, now, wait));
    }

    pub(crate) fn opened(&mut self) {
        self.failed = None;
    }
}

/// One request for the snapshot thread, and where to send the answer.
struct Job {
    work: Work,
    reply: ReplyTx,
}

/// What a [`Job`] draws.
enum Work {
    /// `video.snapshot`: the published render snapshot and the `rev` it answers with.
    Picture {
        snapshot: Arc<RenderSnapshot>,
        live: Arc<LiveParams>,
        rev: Rev,
        /// The moment to draw, on the media clock: where a running transition is.
        at: MediaTime,
    },
    /// A frame sheet's pictures (#1061).
    Sheet(Box<Sheet>),
    /// A scene planned alone, drawn once and thrown away ([`SnapshotWorker::prime`]).
    /// One that names its scene replaces a prime of that scene still queued.
    /// One with no shot draws nothing: its `then` runs in its turn among the primes
    /// ([`SnapshotWorker::then_in_turn`]).
    Prime {
        shot: Option<Box<Shot>>,
        at: MediaTime,
        scene: Option<SceneId>,
        /// Runs once the prime is drawn, skipped or dropped ([`SnapshotWorker::prime_then`]).
        then: Option<Then>,
    },
}

/// What runs after a prime ([`SnapshotWorker::prime_then`]): when the job is dropped,
/// so a prime drawn, skipped, failed or never reached all run it.
pub(crate) struct Then(Option<Box<dyn FnOnce() + Send>>);

impl Drop for Then {
    fn drop(&mut self) {
        if let Some(then) = self.0.take() {
            then();
        }
    }
}

/// The `jstream-snapshot` thread, started on the first `video.snapshot`. It owns the
/// compositor, opened on the engine's GPU context when there is one, so it
/// draws the browser pages and GPU captures painted on it. Dropping this closes the queue
/// and joins the thread.
pub(crate) struct SnapshotWorker {
    queue: Mutex<Option<(Sender<Job>, JoinHandle<()>)>>,
    gpu: Arc<SharedGpu>,
    /// The engine's capture backends, once it has them, which the thread captures the
    /// displays, windows and video devices a snapshot shows with (#1184).
    capture: Arc<Mutex<Option<PreviewCapture>>>,
}

impl SnapshotWorker {
    /// A worker whose compositor opens on `gpu`'s context.
    pub(crate) fn new(gpu: Arc<SharedGpu>) -> Self {
        Self {
            queue: Mutex::default(),
            gpu,
            capture: Arc::default(),
        }
    }

    /// Gives the thread the engine's capture backends, from its next job on.
    pub(crate) fn set_capture(&self, capture: PreviewCapture) {
        *lock(&self.capture) = Some(capture);
    }

    /// Queues `snapshot` with the live values `live` applied, as it is at `at`, answering
    /// with `rev`. The returned future resolves when the thread has drawn it.
    pub(crate) fn request(
        &self,
        snapshot: Arc<RenderSnapshot>,
        live: Arc<LiveParams>,
        rev: Rev,
        at: MediaTime,
    ) -> SnapshotReply {
        let (reply, answer) = reply_pair();
        self.enqueue(
            Work::Picture {
                snapshot,
                live,
                rev,
                at,
            },
            reply,
        );
        answer
    }

    /// Queues `shot`, a scene planned alone, to be drawn once as it is at `at` and thrown
    /// away, so the pipelines it draws with are made before it goes on air. Making a
    /// pipeline compiles its shaders, for seconds on Direct3D 12 for a 3D scene, and
    /// every compositor on the engine's context shares the ones made
    /// (`jstream-render`'s `pipelines.rs`): made here, on this thread, the program
    /// stage finds them and its first frame of the scene doesn't wait for them. It is
    /// drawn small, with no captures, so it opens no device and shows no source.
    pub(crate) fn prime(&self, shot: Shot, at: MediaTime) {
        self.prime_scene(shot, at, None);
    }

    /// [`Self::prime`] for a scene an edit changed: it replaces a prime of `scene`
    /// still queued, so a scene built up over many batches is drawn once it rests, not
    /// once a batch.
    pub(crate) fn prime_scene(&self, shot: Shot, at: MediaTime, scene: Option<SceneId>) {
        self.enqueue_prime(shot, at, scene, None);
    }

    /// [`Self::prime`], then `then`, on the snapshot thread once the scene is drawn, or
    /// once the thread skips or drops the job: a caller waits for its scene's pipelines
    /// without blocking. Never replaced by another prime.
    pub(crate) fn prime_then(&self, shot: Shot, at: MediaTime, then: Box<dyn FnOnce() + Send>) {
        self.enqueue_prime(shot, at, None, Some(Then(Some(then))));
    }

    /// [`Self::prime_scene`] for `scene`, then `then` as [`Self::prime_then`] runs it: a
    /// warm scene's prime. A newer prime of the same scene still queued takes
    /// its place, and `then` runs as the replaced job is dropped, so it must tell its
    /// own prime from a newer one.
    pub(crate) fn prime_scene_then(
        &self,
        shot: Shot,
        at: MediaTime,
        scene: SceneId,
        then: Box<dyn FnOnce() + Send>,
    ) {
        self.enqueue_prime(shot, at, Some(scene), Some(Then(Some(then))));
    }

    /// Runs `then` on the snapshot thread once the primes queued before it are drawn,
    /// drawing nothing itself: work that must keep its order with a
    /// [`Self::prime_then`] queued earlier.
    pub(crate) fn then_in_turn(&self, then: Box<dyn FnOnce() + Send>) {
        // Nobody waits for it.
        let (reply, _) = reply_pair();
        self.enqueue(
            Work::Prime {
                shot: None,
                at: MediaTime::zero(jstream_media::Timebase::MILLIS),
                scene: None,
                then: Some(Then(Some(then))),
            },
            reply,
        );
    }

    fn enqueue_prime(&self, shot: Shot, at: MediaTime, scene: Option<SceneId>, then: Option<Then>) {
        // Nobody waits for it.
        let (reply, _) = reply_pair();
        self.enqueue(
            Work::Prime {
                shot: Some(Box::new(shot)),
                at,
                scene,
                then,
            },
            reply,
        );
    }

    /// Queues a frame sheet's samples, answering through `reply` once they are drawn.
    pub(crate) fn request_sheet(&self, sheet: Sheet, reply: ReplyTx) {
        self.enqueue(Work::Sheet(Box::new(sheet)), reply);
    }

    /// Queues `work`, starting the thread if it isn't running. A failure answers
    /// `internal` through `reply`.
    fn enqueue(&self, work: Work, reply: ReplyTx) {
        let mut queue = lock(&self.queue);
        if queue.is_none() {
            let (tx, rx) = mpsc::channel();
            let gpu = Arc::clone(&self.gpu);
            let capture = Arc::clone(&self.capture);
            match thread::Builder::new()
                .name("jstream-snapshot".into())
                .spawn(move || worker(&rx, &gpu, &capture))
            {
                Ok(handle) => *queue = Some((tx, handle)),
                Err(err) => {
                    reply.send(Err(ProtocolError::Internal {
                        reason: format!("starting the snapshot thread: {err}"),
                    }));
                    return;
                }
            }
        }
        if let Some((tx, _)) = queue.as_ref()
            && let Err(mpsc::SendError(job)) = tx.send(Job { work, reply })
        {
            // The thread is gone; dropping the job answers `internal`, and runs what
            // waits on a prime, which may queue more: only once the lock is released.
            *queue = None;
            drop(queue);
            drop(job);
        }
    }
}

impl Drop for SnapshotWorker {
    fn drop(&mut self) {
        let queue = self
            .queue
            .get_mut()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some((tx, handle)) = queue {
            drop(tx);
            if handle.thread().id() != thread::current().id() && handle.join().is_err() {
                tracing::error!("snapshot thread panicked");
            }
        }
    }
}

/// The snapshot compositor and the images it keeps between snapshots.
type Gpu = (Compositor, ResourceCache<GpuKey>, Chains);

/// Serves snapshot jobs in order until the queue closes. A panic while drawing is
/// caught per job: that job answers `internal` and the compositor is reopened next time.
/// The job to do now, when one is queued: a snapshot or a frame sheet before any
/// scene waiting to be primed, so nobody's picture waits for more than the prime
/// under way. The primes taken off the queue on the way wait in `primes`, which a
/// closed queue still empties. A prime that names its scene takes the place of one of
/// the same scene waiting there.
fn next_job(jobs: &Receiver<Job>, primes: &mut VecDeque<Job>) -> Option<Job> {
    let scene_of = |job: &Job| match &job.work {
        Work::Prime { scene, .. } => scene.clone(),
        _ => None,
    };
    loop {
        match jobs.try_recv() {
            Ok(job) if matches!(job.work, Work::Prime { .. }) => {
                let scene = scene_of(&job);
                match primes
                    .iter_mut()
                    .find(|queued| scene.is_some() && scene_of(queued) == scene)
                {
                    Some(queued) => *queued = job,
                    None => primes.push_back(job),
                }
            }
            Ok(job) => return Some(job),
            Err(_) => return primes.pop_front(),
        }
    }
}

fn worker(jobs: &Receiver<Job>, shared: &SharedGpu, capture: &Mutex<Option<PreviewCapture>>) {
    let mut gpu: Option<Gpu> = None;
    let mut backoff = OpenBackoff::default();
    let mut captures = SnapshotCaptures::default();
    let mut primes: VecDeque<Job> = VecDeque::new();
    // Whether what the last snapshot drew with was let go since.
    let mut idle = true;
    loop {
        let Job { mut work, reply } = match next_job(jobs, &mut primes) {
            Some(job) => job,
            None => match jobs.recv_timeout(CAPTURE_IDLE) {
                Ok(job) => job,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // No snapshot for a while: the captures stop until the next one,
                    // and what the last one drew with (its layers, chains, probe
                    // captures and the compositor's own targets) goes, so a snapshot of
                    // a costly 3D scene holds no GPU memory once it is answered.
                    captures.stop();
                    if !idle {
                        idle = true;
                        if let Some((compositor, cache, chains)) = &mut gpu {
                            drop(cache.drain());
                            *chains = Chains::default();
                            compositor.let_go_of_kept();
                        }
                    }
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            },
        };
        idle = false;
        // A compositor whose device is gone draws nothing again: it reopens, on the
        // engine's context as it is now.
        if let Some((compositor, ..)) = &gpu
            && compositor.lost().is_some()
        {
            gpu = None;
        }
        if let Work::Prime { shot, at, then, .. } = &mut work {
            // Whatever waits on the prime runs once it is drawn or skipped, whether or not
            // this thread can draw it.
            let _then = then.take();
            let Some(shot) = shot else { continue };
            // Only on the engine's context: a device of this thread's own shares no
            // pipeline with the stage, and a software one would draw for nothing.
            let shares = match &gpu {
                Some((compositor, ..)) => compositor.context().is_some(),
                None => shared.context().is_some(),
            };
            if !shares {
                continue;
            }
            let primed = panic::catch_unwind(AssertUnwindSafe(|| {
                let (compositor, ..) = open(&mut gpu, &mut backoff, shared)?;
                let (started, before) = (Instant::now(), compositor.pipelines_made());
                prime(shot, *at, compositor);
                let made = compositor.pipelines_made().saturating_sub(before);
                if made > 0 {
                    tracing::info!(
                        made,
                        took_ms = started.elapsed().as_millis(),
                        "a scene's pipelines were made ahead of its first frame"
                    );
                }
                Ok::<(), ProtocolError>(())
            }));
            match primed {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::debug!(%error, "a scene was not primed"),
                Err(_) => {
                    tracing::error!("the snapshot compositor panicked priming a scene");
                    gpu = None;
                }
            }
            drop(reply);
            continue;
        }
        let shown = captures.prepare(&work, capture);
        let result = panic::catch_unwind(AssertUnwindSafe(|| {
            let (compositor, cache, chains) = open(&mut gpu, &mut backoff, shared)?;
            match &work {
                Work::Picture {
                    snapshot,
                    live,
                    rev,
                    at,
                } => draw(
                    snapshot.shot(),
                    live,
                    *rev,
                    *at,
                    compositor,
                    (cache, chains),
                    shown,
                )
                .map(|result| CallResult::Query { result }),
                Work::Sheet(sheet) => draw_sheet(sheet, compositor, (cache, chains), shown),
                Work::Prime { .. } => Err(ProtocolError::Internal {
                    reason: "a primed scene answers nothing".into(),
                }),
            }
        }));
        let result = result.unwrap_or_else(|_| {
            gpu = None;
            Err(ProtocolError::Internal {
                reason: "the snapshot compositor panicked".into(),
            })
        });
        reply.send(result);
    }
}

/// How long the snapshot thread keeps its captures after its last job: an agent taking
/// snapshots one after another doesn't wait for each capture to start again.
const CAPTURE_IDLE: Duration = Duration::from_secs(10);

/// How long a snapshot waits for the captures it shows to deliver a first frame, or fail
/// to start. One still starting after that draws as nothing.
const CAPTURE_WAIT: Duration = Duration::from_millis(1500);

/// How often the wait for captures looks at them again.
const CAPTURE_POLL: Duration = Duration::from_millis(10);

/// The displays, windows and video devices the snapshot thread captures for the
/// snapshots it draws (#1184), on a `jstream-capture` thread of its own on the CPU path,
/// as the preview hub does: it can't read the program stage's captures, and a snapshot
/// draws with no stage running too. Started by the first snapshot that shows one, and
/// stopped after [`CAPTURE_IDLE`] without a job.
#[derive(Default)]
struct SnapshotCaptures {
    running: Option<RenderCaptures>,
}

impl SnapshotCaptures {
    /// Starts what `work` shows and stops the rest, then waits until each has a frame or
    /// has failed, for at most [`CAPTURE_WAIT`]. Returns the captures to draw with:
    /// none when it shows none or the engine has no capture backends.
    fn prepare(&mut self, work: &Work, capture: &Mutex<Option<PreviewCapture>>) -> &dyn Captures {
        let (wanted, now) = match work {
            Work::Picture { snapshot, at, .. } => (snapshot.shot().captures().clone(), *at),
            Work::Sheet(sheet) => (
                sheet
                    .samples
                    .iter()
                    .flat_map(|sample| sample.snapshot.shot().captures())
                    .cloned()
                    .collect(),
                sheet.start,
            ),
            // Drawn with no captures.
            Work::Prime { .. } => return &NoCaptures,
        };
        if wanted.is_empty() {
            return &NoCaptures;
        }
        if self.running.is_none() {
            let Some(capture) = lock(capture).clone() else {
                return &NoCaptures;
            };
            match capture.spawn() {
                Ok(running) => self.running = Some(running),
                Err(err) => {
                    tracing::warn!(error = %err, "snapshots capture nothing");
                    return &NoCaptures;
                }
            }
        }
        let Some(running) = self.running.as_mut() else {
            return &NoCaptures;
        };
        let by = Instant::now() + CAPTURE_WAIT;
        running.tick(&wanted, now);
        while !running.settled(&wanted) && Instant::now() < by {
            thread::sleep(CAPTURE_POLL);
            running.tick(&wanted, now);
        }
        if !running.settled(&wanted) {
            tracing::info!(
                waited_ms = CAPTURE_WAIT.as_millis(),
                "a capture the snapshot shows had no frame yet; it draws as nothing"
            );
        }
        running
    }

    /// Stops every capture.
    fn stop(&mut self) {
        self.running = None;
    }
}

/// The snapshot compositor, opened now if there is none: on the engine's GPU context
/// when it has one, else on a device of its own, hardware first.
fn open<'a>(
    gpu: &'a mut Option<Gpu>,
    backoff: &mut OpenBackoff,
    shared: &SharedGpu,
) -> Result<&'a mut Gpu, ProtocolError> {
    if gpu.is_none() {
        let now = Instant::now();
        if let Some(error) = backoff.cached(now) {
            return Err(error);
        }
        let context = shared.context();
        let opened = match &context {
            // Its errors stay its own, apart from the stage's on the context (#1268).
            Some(context) => Ok(Compositor::on_context(context).keeping_own_errors()),
            None => Compositor::open(OpenOptions::hardware()),
        };
        match opened {
            Ok(compositor) => {
                tracing::info!(
                    adapter = %compositor.adapter_description(),
                    shared = context.is_some(),
                    "snapshot compositor opened"
                );
                backoff.opened();
                *gpu = Some((compositor, ResourceCache::new(), Chains::default()));
            }
            Err(err) => {
                let error = from_render(err);
                backoff.failed(error.clone(), now);
                return Err(error);
            }
        }
    }
    gpu.as_mut().ok_or_else(|| ProtocolError::Internal {
        reason: "the snapshot compositor is not open".into(),
    })
}

type Answer = Result<CallResult, ProtocolError>;

#[derive(Default)]
struct Slot {
    answer: Option<Answer>,
    waker: Option<Waker>,
}

/// The sending half of a snapshot answer. Dropped without sending, it answers
/// `internal`, so a caller never waits on a job the thread lost.
pub(crate) struct ReplyTx {
    slot: Option<Arc<Mutex<Slot>>>,
}

impl ReplyTx {
    pub(crate) fn send(mut self, answer: Answer) {
        if let Some(slot) = self.slot.take() {
            fill(&slot, answer);
        }
    }
}

impl Drop for ReplyTx {
    fn drop(&mut self) {
        if let Some(slot) = self.slot.take() {
            fill(
                &slot,
                Err(ProtocolError::Internal {
                    reason: "the snapshot thread stopped before answering".into(),
                }),
            );
        }
    }
}

fn fill(slot: &Mutex<Slot>, answer: Answer) {
    let waker = {
        let mut slot = lock(slot);
        slot.answer = Some(answer);
        slot.waker.take()
    };
    if let Some(waker) = waker {
        waker.wake();
    }
}

/// The answer to one `video.snapshot`, ready once the snapshot thread has drawn it.
pub(crate) struct SnapshotReply {
    slot: Arc<Mutex<Slot>>,
}

impl Future for SnapshotReply {
    type Output = Answer;

    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Answer> {
        let mut slot = lock(&self.slot);
        match slot.answer.take() {
            Some(answer) => Poll::Ready(answer),
            None => {
                slot.waker = Some(cx.waker().clone());
                Poll::Pending
            }
        }
    }
}

/// A new answer slot: the sending half for whoever draws, and the future the call waits
/// on.
pub(crate) fn reply_pair() -> (ReplyTx, SnapshotReply) {
    let slot = Arc::new(Mutex::new(Slot::default()));
    (
        ReplyTx {
            slot: Some(Arc::clone(&slot)),
        },
        SnapshotReply { slot },
    )
}

/// Renders `shot` with `live` applied at the canvas size and encodes the capped PNG.
fn draw(
    shot: &Shot,
    live: &LiveParams,
    rev: Rev,
    at: MediaTime,
    compositor: &mut Compositor,
    caches: (&mut ResourceCache<GpuKey>, &mut Chains),
    captures: &dyn Captures,
) -> Result<QueryResult, ProtocolError> {
    let (full_w, full_h, rgba) = render((shot, None), live, at, compositor, caches, captures)?;
    let (width, height) = fit(full_w, full_h);
    let rgba = scale_down(full_w, full_h, &rgba, width, height);
    let png =
        encode_png(width, height, &rgba).map_err(|reason| ProtocolError::Internal { reason })?;
    Ok(QueryResult::VideoSnapshot {
        rev,
        width,
        height,
        png: base64(&png),
    })
}

/// The longer side a primed scene is drawn at: its pipelines are the same at any size.
const PRIME_SIDE: u32 = 256;

/// Draws `shot` once as it is at `at`, small and without reading it back, with images
/// and filters of its own that are dropped after it, so the snapshots' own stay as they
/// were and a scene nobody looks at holds no GPU memory here. A 3D scene's own pipelines
/// are made first, whether or not anything in it draws yet (a model still loading draws
/// nothing). A scene that fails to draw is only logged: it fails the same way on air.
fn prime(shot: &Shot, at: MediaTime, compositor: &mut Compositor) {
    if !shot.cameras.is_empty() {
        // At the samples its models will draw with, so the multisampled pipelines are
        // made too though no model has loaded yet.
        compositor.set_model_antialiasing(model_samples(shot.features, false));
        compositor.set_model_post_antialiasing(post_antialiasing(shot.features));
        compositor.set_compact_textures(shot.features.compact_textures);
        compositor.warm_3d();
    }
    let Ok(canvas) = shot.canvas() else { return };
    let (width, height) = (canvas.width(), canvas.height());
    let longer = width.max(height).max(1);
    let scaled = |side: u32| {
        let side = u64::from(side) * u64::from(PRIME_SIDE.min(longer)) / u64::from(longer);
        u32::try_from(side).unwrap_or(PRIME_SIDE).max(1)
    };
    let Ok(size) = FrameSize::new(scaled(width), scaled(height)) else {
        return;
    };
    let mut cache = ResourceCache::new();
    let mut chains = Chains::default();
    cache.begin_frame();
    let drawn = compose(
        compositor,
        (&mut cache, &mut chains),
        (shot, at),
        View::default(),
        &LiveParams::default(),
        &NoCaptures,
        DrawAt {
            size,
            readback: false,
        },
    );
    drop(cache.end_frame(compositor));
    if let Err(error) = drawn {
        tracing::debug!(%error, "a primed scene did not draw");
    }
}

/// Draws each of a frame sheet's samples at its own time, scales it to a tile and
/// encodes the tiled PNG (#1061). The layout follows the first picture's size.
fn draw_sheet(
    sheet: &Sheet,
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    captures: &dyn Captures,
) -> Answer {
    let mut layout = None;
    let mut tiles = Vec::with_capacity(sheet.samples.len());
    for sample in &sheet.samples {
        let (width, height, rgba) = render(
            (sample.snapshot.shot(), Some(&sample.pinned)),
            &sample.live,
            sample.at,
            compositor,
            (&mut *cache, &mut *chains),
            captures,
        )?;
        let count = u32::try_from(sheet.samples.len()).unwrap_or(u32::MAX);
        let layout = *layout.get_or_insert_with(|| frames::Layout::new(count, (width, height)));
        tiles.push(frames::downscale((width, height), &rgba, layout.tile));
    }
    let layout = layout.ok_or_else(|| ProtocolError::Internal {
        reason: "a frame sheet with no pictures".into(),
    })?;
    let rgba = frames::assemble(&layout, &tiles);
    let png = encode_png(layout.size.0, layout.size.1, &rgba)
        .map_err(|reason| ProtocolError::Internal { reason })?;
    Ok((sheet.answer)(frames::sheet(
        &layout,
        &sheet.samples,
        sheet.start,
        base64(&png),
    )))
}

/// Renders `shot` with `live` applied at the canvas size and reads it back: its width,
/// height and tightly packed RGBA8. The images and filters `cache` no longer needs are
/// dropped here, on the snapshot thread.
fn render(
    (shot, pinned): (&Shot, Option<&Pinned>),
    live: &LiveParams,
    at: MediaTime,
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    captures: &dyn Captures,
) -> Result<(u32, u32, Vec<u8>), ProtocolError> {
    cache.begin_frame();
    let output = compose(
        compositor,
        (&mut *cache, &mut *chains),
        (shot, at),
        View {
            pinned,
            ..View::default()
        },
        live,
        captures,
        DrawAt::read(shot.canvas().map_err(from_render)?),
    );
    drop(cache.end_frame(compositor));
    let full = output
        .map_err(from_render)?
        .pixels()
        .cloned()
        .ok_or_else(|| ProtocolError::Internal {
            reason: "reading the frame back produced no pixels".into(),
        })?;
    Ok((full.width(), full.height(), full.rgba().to_vec()))
}

/// Adds one of the output stage's chains to `cost`, run over an input of `width` by
/// `height`: one layer and pass per filter, at the sizes [`Chains`] makes them.
fn add_stage(cost: &mut ChainCost, chain: &Chain, (width, height): (u32, u32)) {
    let sizes = chain.layer_sizes(width, height);
    let count = u32::try_from(sizes.len()).unwrap_or(u32::MAX);
    cost.stage_chains = cost.stage_chains.saturating_add(1);
    cost.stage_layers = cost.stage_layers.saturating_add(count);
    cost.stage_passes = cost.stage_passes.saturating_add(count);
    let bytes = sizes
        .into_iter()
        .map(layer_bytes)
        .fold(0, u64::saturating_add);
    cost.layer_bytes = cost.layer_bytes.saturating_add(bytes);
}

/// The bytes of one pixel of an offscreen layer (`Rgba16Float`).
const LAYER_PIXEL_BYTES: u64 = 8;

/// The texture bytes of a layer of `width` by `height`.
fn layer_bytes((width, height): (u32, u32)) -> u64 {
    u64::from(width)
        .saturating_mul(u64::from(height))
        .saturating_mul(LAYER_PIXEL_BYTES)
}

impl Shot {
    /// What the scene chains, item effects and output stage add to each frame,
    /// for `stats.tick`. The scene chains and item effects are
    /// read from the chain phase's steps ([`schedule_chains`]), so it counts what each
    /// frame runs once, before any mix draws. A scene's chain is its canvas-sized
    /// composite and one layer and pass per filter; an item's effects are its box's
    /// layer and pass and one per effect, at the sizes [`Chains`] makes them, plus one
    /// layer and pass for the copy into the grown layer where the chain is padded
    /// ([`Chain::pad_layer`]). A filter's own scratch layers (a blur's) are
    /// not counted. A source's
    /// chain (a `scene` source's included), a scene a `scene_mask` or a `scene` source's
    /// chain reads, and the reference layer a nested scene
    /// without a chain is drawn into for an item's effects (in place of the layer it
    /// would be drawn into anyway) are not counted.
    ///
    /// The output stage runs only for an output's frame, so it is counted for
    /// `running`, the mix and owner each running output's frames are drawn with (its
    /// session's, as the render thread draws `View::output`): what [`Shot::stage_of`]
    /// gives that frame, each mix's canvas-sized layer and master chain once however
    /// many outputs get it ([`Chains::stage`]), and the owner's own chain over what the
    /// master chain makes. The pass fitting the result into the output's frame, which
    /// every output frame draws, is not counted.
    pub(crate) fn chain_cost<'a>(
        &self,
        running: impl IntoIterator<Item = (Option<&'a VideoMixId>, Option<&'a OutputId>)>,
    ) -> ChainCost {
        let mut cost = ChainCost::default();
        let canvas = (self.canvas.width, self.canvas.height);
        for step in &self.chain_steps {
            let ChainStep::Run(owner) = step else {
                continue;
            };
            let Some(chain) = self.chains.get(owner) else {
                continue;
            };
            let (input, layers, passes) = match owner {
                ChainOwner::Scene(_) => {
                    cost.scene_chains = cost.scene_chains.saturating_add(1);
                    (canvas, &mut cost.scene_layers, &mut cost.scene_passes)
                }
                // A model's source's filters run over its item's layer, as effects do.
                ChainOwner::Item(scene, item) | ChainOwner::Shown(_, scene, item) => {
                    let Some(boxed) = self
                        .boxes
                        .get(&ChainOwner::Item(scene.clone(), item.clone()))
                    else {
                        continue;
                    };
                    cost.item_effects = cost.item_effects.saturating_add(1);
                    let [width, height] = boxed.boxed.layer;
                    (
                        (width, height),
                        &mut cost.item_layers,
                        &mut cost.item_passes,
                    )
                }
                ChainOwner::Source(_)
                | ChainOwner::Placed(..)
                | ChainOwner::Master(_)
                | ChainOwner::Output(_) => continue,
            };
            let sizes = chain.layer_sizes(input.0, input.1);
            // An item's chain padded where an effect first draws past the box copies
            // that effect's input into a grown layer first.
            let pad = chain.pad_layer(input.0, input.1);
            // The composite or the box, then one per filter, and the pad copy.
            let count = u32::try_from(sizes.len())
                .unwrap_or(u32::MAX)
                .saturating_add(1)
                .saturating_add(u32::from(pad.is_some()));
            *layers = layers.saturating_add(count);
            *passes = passes.saturating_add(count);
            let bytes = sizes
                .into_iter()
                .chain(pad)
                .map(layer_bytes)
                .fold(layer_bytes(input), u64::saturating_add);
            cost.layer_bytes = cost.layer_bytes.saturating_add(bytes);
        }
        let mut staged = BTreeSet::new();
        for (mix, owner) in running {
            let Some(stage) = self.stage_of(mix, owner) else {
                continue;
            };
            // What the output's own chain reads: the master chain's output, or the mix.
            let mut size = canvas;
            if staged.insert(mix) {
                cost.stage_passes = cost.stage_passes.saturating_add(1);
                cost.stage_layers = cost.stage_layers.saturating_add(1);
                cost.layer_bytes = cost.layer_bytes.saturating_add(layer_bytes(canvas));
                if let Some((_, master)) = stage.master {
                    add_stage(&mut cost, master, canvas);
                }
            }
            if let Some((_, master)) = stage.master {
                size = master.output_size(canvas.0, canvas.1);
            }
            if let Some((_, own)) = stage.output {
                add_stage(&mut cost, own, size);
            }
        }
        cost
    }

    /// The collection's canvas, which every scene is composited at.
    pub(crate) fn canvas(&self) -> Result<FrameSize, RenderError> {
        FrameSize::new(self.canvas.width, self.canvas.height).map_err(|_| RenderError::Invalid {
            what: "canvas",
            detail: "the canvas size is zero".into(),
        })
    }

    /// The canvas scene `scene`'s camera sees it on: its own pixels where it is a nested
    /// 3D scene with a resolution or a size, else the collection's canvas.
    fn seen_canvas(&self, scene: &SceneId) -> Canvas {
        self.seen
            .get(scene)
            .map_or(self.canvas, |seen| seen.canvas())
    }

    /// [`Self::seen_canvas`] as a frame size.
    ///
    /// # Errors
    /// [`RenderError::Invalid`] for an empty canvas.
    fn seen_size(&self, scene: &SceneId) -> Result<FrameSize, RenderError> {
        match self.seen.get(scene) {
            Some(seen) => Ok(seen.pixels),
            None => self.canvas(),
        }
    }

    /// What frames scene `scene`'s camera on its box, if it is seen so.
    fn lens(&self, scene: &SceneId) -> Option<Lens> {
        self.seen.get(scene).map(|seen| seen.lens)
    }
}

/// The latest frame of one of the pipeline's captures, which `display` and `window`
/// sources show on the render thread. `version` changes with every new frame, so an
/// unchanged CPU capture is not uploaded again.
#[derive(Clone, Copy, Debug)]
pub(crate) struct CaptureFrame<'a> {
    pub(crate) version: u64,
    pub(crate) image: CaptureImage<'a>,
}

impl CaptureFrame<'_> {
    /// Its width and height, in pixels.
    pub(crate) fn size(&self) -> (f32, f32) {
        let size = match self.image {
            CaptureImage::Rgba { size, .. } => size,
            CaptureImage::Cpu(frame) => frame.info().size,
            CaptureImage::Gpu(frame) => frame.info().size,
        };
        (size.width() as f32, size.height() as f32)
    }
}

/// Where a [`CaptureFrame`]'s pixels are.
#[derive(Clone, Copy, Debug)]
pub(crate) enum CaptureImage<'a> {
    /// Tightly packed straight sRGB RGBA8 at `size`, uploaded on a new version.
    Rgba { size: FrameSize, rgba: &'a [u8] },
    /// A capture's CPU frame as it arrived (packed RGBA8 or BGRA8, or NV12), read as
    /// opaque and converted on the GPU as it is uploaded on a new version
    /// ([`ResourceCache::upload_frame`]), so the drawing thread never
    /// converts it pixel by pixel.
    Cpu(&'a jstream_media::VideoFrame),
    /// A texture shared with the platform, on the compositor's device: sampled where
    /// it is, with no CPU copy ([`ResourceCache::import`]).
    Gpu(&'a GpuFrame),
}

/// One capture the output pipeline runs: what it captures, for which source, and
/// whether the pointer shows in it.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CaptureKey {
    /// What is captured.
    pub(crate) spec: CaptureSpec,
    /// The source it is captured for: `None` for the primary display that fills an
    /// output without a program scene, which no source owns.
    pub(crate) source: Option<SourceId>,
    /// The source's `show_cursor` setting. Off, the capture asks for the pointer to be
    /// left out.
    pub(crate) show_cursor: bool,
}

impl CaptureKey {
    /// The capture of `spec` for the source `source`, showing the pointer. A video
    /// device opens once, so every source showing it shares one capture: its key names
    /// no source.
    pub(crate) fn for_source(spec: CaptureSpec, source: SourceId) -> Self {
        let source = (!matches!(spec, CaptureSpec::Device(..))).then_some(source);
        Self {
            spec,
            source,
            show_cursor: true,
        }
    }

    /// This capture, with the pointer shown or not.
    #[must_use]
    pub(crate) fn with_cursor(mut self, show_cursor: bool) -> Self {
        self.show_cursor = show_cursor;
        self
    }

    /// The primary display, for no source, showing the pointer.
    pub(crate) fn primary() -> Self {
        Self {
            spec: CaptureSpec::Display(None),
            source: None,
            show_cursor: true,
        }
    }
}

/// The latest frame of each capture a shot places ([`Shot::captures`]).
pub(crate) trait Captures {
    /// The latest frame of `spec`'s capture; `None` before its first frame, or when it
    /// isn't running.
    fn frame(&self, spec: &CaptureKey) -> Option<CaptureFrame<'_>>;

    /// Where the pointer is over `spec`'s capture, on its newest frame
    /// (`CaptureStream::pointer`), for a follow camera; `None` when it doesn't
    /// say. Never blocks.
    fn pointer(&self, _spec: &CaptureKey) -> Option<jstream_platform::PointerPosition> {
        None
    }
}

/// No captures, for `video.snapshot` and tests.
pub(crate) struct NoCaptures;

impl Captures for NoCaptures {
    fn frame(&self, _: &CaptureKey) -> Option<CaptureFrame<'_>> {
        None
    }
}

/// What [`compose`] draws into: the output's size, and whether the output carries a CPU
/// readback ([`Output::pixels`]). Without, only its texture is drawn, for a GPU consumer
/// such as an encode target's conversion.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct DrawAt {
    pub(crate) size: FrameSize,
    pub(crate) readback: bool,
}

impl DrawAt {
    /// `size`, read back.
    pub(crate) fn read(size: FrameSize) -> Self {
        Self {
            size,
            readback: true,
        }
    }
}

/// Draws `view.mix` of `shot` (the program mix for `None`) as it is at `at` (a running
/// transition samples it) at `to`'s size, over opaque black, and reads it back when `to`
/// asks for that,
/// between the caller's [`ResourceCache::begin_frame`] and
/// [`ResourceCache::end_frame`]. Several mixes may be drawn between the two, so their
/// shared uploads and layers are kept for all of them.
/// An item with a live value in `live` is drawn with it instead of its placement or
/// crop in `shot`.
///
/// Every image comes from `cache`, and every source's video chain runs in `chains`
/// once per frame of the cache, however many mixes draw it (`run_chains`, through
/// [`Chains::begin`] and [`Chains::run_one`]), after the passes of the scenes they read: a source
/// frame is uploaded only when its version changed, and each nested scene is composited into the layer it had last frame
/// ([`Compositor::render_into`]), so a steady frame allocates no texture. Each nested
/// scene is premultiplied linear `Rgba16Float` that stays on the GPU, transparent where
/// it draws nothing. The mix's scene is drawn at the canvas size: straight to the output
/// when that is the canvas size, else into a layer that the output fits inside itself,
/// centred, with black bars where the aspect ratios differ. Without a scene
/// to draw (no program scene) the primary display's capture is scaled to fill the
/// canvas, which is fitted the same way, or the output is black.
///
/// # Errors
/// What the compositor reports for an upload or a pass.
pub(crate) fn compose(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    shot: (&Shot, MediaTime),
    view: View<'_>,
    live: &LiveParams,
    captures: &dyn Captures,
    to: DrawAt,
) -> Result<Output, RenderError> {
    compose_metered(
        compositor,
        (cache, chains, &mut DrawMeter::default()),
        shot,
        view,
        live,
        captures,
        to,
    )
}

/// What `source`'s placements need of `frame`'s resolution over every mix, due this tick
/// or not, so a mix that only claims its layers doesn't let its upload shrink
/// ([`ResourceCache::upload_drawn`], #1139). `scales` holds [`Shot::scales`], measured
/// once per compose and only when a frame needs it.
fn planned_need(
    scales: &mut Option<BTreeMap<SourceId, f32>>,
    shot: &Shot,
    source: &SourceId,
    frame: &Frame,
) -> f32 {
    let scales = scales.get_or_insert_with(|| shot.scales());
    scales.get(source).map_or(0.0, |scale| {
        scale * frame.extent[0] as f32 / frame.width.max(1) as f32
    })
}

/// Uploads a still image's frame for `key`, held at the size its items draw it when
/// `drawn` gives their planned need (as [`ResourceCache::upload_drawn`] holds one).
/// Its pixels are read only if the cache needs them: on the program stage's render
/// thread (`program`) only if they are held, asking for them when they aren't (the
/// texture held already is drawn meanwhile), and saying once the cache has what it
/// needs so they can be let go of; elsewhere they are decoded again if need be
/// ([`crate::still`]).
fn upload_still(
    compositor: &Compositor,
    cache: &mut ResourceCache<GpuKey>,
    (key, frame, still): (&GpuKey, &Frame, &crate::still::ShownStill),
    program: bool,
    drawn: Option<f32>,
) -> Result<(), RenderError> {
    let mut asked = false;
    let rgba = || {
        asked = true;
        if program { still.held() } else { still.read() }.map(Packed)
    };
    let size = (frame.width, frame.height);
    let uploaded = match drawn {
        Some(planned) => cache
            .upload_drawn_if_needed(compositor, key, frame.version, size, planned, rgba)?
            .is_some(),
        None => cache
            .upload_if_needed(compositor, key, frame.version, size, rgba)?
            .is_some(),
    };
    if program {
        // Kept while no mix draws it, so showing it again needs no pixels.
        cache.keep_while(key, still.alive());
        if uploaded {
            still.uploaded();
        } else if asked {
            still.want();
            if cache.get(key).is_none() {
                still.drew_nothing();
            }
        }
    }
    Ok(())
}

/// How many of the warm scenes' stills one tick of the program stage uploads at most
/// ([`keep_warm_stills`]): a stage that opens with many to upload spreads them over
/// its first ticks.
const WARM_STILLS_PER_TICK: usize = 2;

/// Gets the program stage's cache ready to draw each of the warm scenes' stills `warm`:
/// one it holds no texture of is uploaded whole from its pixels if they
/// are held, and its pixels are asked for if they are not, so a later tick uploads
/// it. So a switch to a warm scene finds its stills on the GPU and draws them on its
/// first frame. Called on the program stage's render thread after the tick's draws, so
/// a still a mix drew this tick is left as that draw left it; it reads only held
/// pixels and never decodes ([`crate::still`]).
///
/// # Errors
/// What the compositor reports for an upload.
pub(crate) fn keep_warm_stills(
    compositor: &Compositor,
    cache: &mut ResourceCache<GpuKey>,
    warm: &crate::runtime::WarmStills,
) -> Result<(), RenderError> {
    let mut uploads = 0;
    for (key, frame) in warm {
        let Pixels::Still(still) = &frame.pixels else {
            continue;
        };
        if cache.get(key).is_some() {
            continue;
        }
        let Some(pixels) = still.held() else {
            still.want();
            continue;
        };
        if uploads == WARM_STILLS_PER_TICK {
            continue;
        }
        uploads += 1;
        let size = (frame.width, frame.height);
        let uploaded = cache
            .upload_if_needed(compositor, key, frame.version, size, || {
                Some(Packed(pixels))
            })?
            .is_some();
        if let Ok(extent) = FrameSize::new(frame.extent[0], frame.extent[1]) {
            cache.set_extent(key, extent);
        }
        // Kept while its scene isn't drawn, as a drawn still's upload is.
        cache.keep_while(key, still.alive());
        if uploaded {
            still.uploaded();
        }
    }
    Ok(())
}

/// A still's packed pixels, as an upload reads them.
struct Packed(Arc<VideoFrame>);

impl AsRef<[u8]> for Packed {
    fn as_ref(&self) -> &[u8] {
        crate::slot::rgba(&self.0)
    }
}

/// [`compose`], timing each unit of the work into `meter`: each source's
/// upload, each capture, each video chain (an item's with its box), each nested pass and
/// the composite, and the phases they make up. The readback's wait counts toward the
/// finish phase, not the composite. The caller ends the meter's frame.
///
/// # Errors
/// As for [`compose`].
pub(crate) fn compose_metered(
    compositor: &mut Compositor,
    (cache, chains, meter): (&mut ResourceCache<GpuKey>, &mut Chains, &mut DrawMeter),
    (shot, at): (&Shot, MediaTime),
    view: View<'_>,
    live: &LiveParams,
    captures: &dyn Captures,
    to: DrawAt,
) -> Result<Output, RenderError> {
    let DrawAt {
        size: output,
        readback,
    } = to;
    let canvas = shot.canvas()?;
    // Read once, so every chain of the frame is on the same beat.
    let song = shot.song_at(at);
    compositor.set_blending(shot.blending);
    // Every model of the frame is drawn with the samples the rendering switches ask
    // for, at least 4 where the temporal pass doesn't reach (a
    // floor's mirror draws with one), and
    // one while the GPU is short of time (`Chains::economy`).
    compositor.set_model_post_antialiasing(post_antialiasing(shot.features));
    compositor.set_model_antialiasing(model_samples(shot.features, chains.economy));
    // Its uploads, chains and sky bakes are held compact as the switch asks.
    compositor.set_compact_textures(shot.features.compact_textures);
    // A follow camera no frame has drawn for a while starts again at rest.
    chains.cameras().sweep(at);
    // What the shot looks like now is worked out again for this composition (#1982).
    chains.frame.get_mut().clear();
    let uploads = Instant::now();
    let mut planned = None;
    // The arrival pictures shown now: only theirs light a scene, so only
    // theirs are averaged.
    let arriving = shown_arrivals(shot, chains);
    // A mean is kept while another mix, or a monitored scene, draws without its
    // picture: dropped there, the program's next draw would ask the still's let-go
    // pixels for it again, and it would be decoded on every frame, its light white
    // meanwhile. Only a stage that has gathered many lets go of those not shown here.
    if chains.picture_means.len() > PICTURE_MEANS_KEPT {
        chains
            .picture_means
            .retain(|source, _| arriving.contains(source));
    }
    for (key, source) in &shot.uploads {
        let Some(frame) = shot.frames.get(source) else {
            continue;
        };
        if arriving.contains(source) {
            note_picture_mean(chains, (source, frame), view.program);
        }
        let started = Instant::now();
        meter.gpu_unit_upload(compositor, source);
        match &frame.pixels {
            // Sampled where it is, on the context it was painted on. Another compositor
            // (`video.snapshot`'s, or a program stage opened since) can't read it.
            Pixels::Gpu { frame, context } => {
                if compositor.context() == Some(context) {
                    cache.import_premultiplied(compositor, key, frame)?;
                }
            }
            // Held at the size its items draw it, unless something reads its texels
            // as they are: a video chain, or a model it stands in for (#1139).
            Pixels::Copied(_) | Pixels::Video(_) if shot.drawn_only(key, frame) => {
                let planned = planned_need(&mut planned, shot, source, frame);
                cache.upload_drawn(
                    compositor,
                    key,
                    frame.version,
                    (frame.width, frame.height),
                    frame.rgba(),
                    planned,
                )?;
                if let Ok(extent) = FrameSize::new(frame.extent[0], frame.extent[1]) {
                    cache.set_extent(key, extent);
                }
            }
            Pixels::Slot(slot) => {
                // Read without a lock, and let go of here without freeing the frame:
                // the slot's writers free what they replace (R-RT-003).
                let latest = view
                    .pinned
                    .and_then(|pinned| pinned.0.get(source))
                    .map_or_else(|| slot.latest(), Arc::clone);
                let size = latest.frame().info().size;
                // Only a frame of the planned size is placed as planned; one of another
                // size waits for the plan its producer asked for.
                if [size.width(), size.height()] == [frame.width, frame.height] {
                    if shot.drawn_only(key, frame) {
                        let planned = planned_need(&mut planned, shot, source, frame);
                        cache.upload_drawn(
                            compositor,
                            key,
                            latest.version(),
                            (size.width(), size.height()),
                            latest.rgba(),
                            planned,
                        )?;
                    } else {
                        cache.upload(
                            compositor,
                            key,
                            latest.version(),
                            size.width(),
                            size.height(),
                            latest.rgba(),
                        )?;
                    }
                    if let Ok(extent) = FrameSize::new(frame.extent[0], frame.extent[1]) {
                        cache.set_extent(key, extent);
                    }
                }
            }
            Pixels::Still(still) => {
                upload_still(
                    compositor,
                    cache,
                    (key, frame, still),
                    view.program,
                    shot.drawn_only(key, frame)
                        .then(|| planned_need(&mut planned, shot, source, frame)),
                )?;
                if let Ok(extent) = FrameSize::new(frame.extent[0], frame.extent[1]) {
                    cache.set_extent(key, extent);
                }
            }
            Pixels::Copied(_) | Pixels::Video(_) => {
                cache.upload(
                    compositor,
                    key,
                    frame.version,
                    frame.width,
                    frame.height,
                    frame.rgba(),
                )?;
                // Every time: a kept upload may have been placed at another extent.
                if let Ok(extent) = FrameSize::new(frame.extent[0], frame.extent[1]) {
                    cache.set_extent(key, extent);
                }
            }
        }
        meter.upload(source, started);
    }
    meter.gpu_unit_none(compositor);
    meter.phase_since(Phase::Uploads, uploads);
    let passes = shot.passes_of(view.mix);
    let tracks = shot
        .transition
        .as_ref()
        .filter(|_| shot.shows_program(view.mix));
    let mut fallback = None;
    let capturing = Instant::now();
    for spec in &shot.captures {
        let Some(capture) = captures.frame(spec) else {
            continue;
        };
        let started = Instant::now();
        meter.gpu_unit_capture(compositor, spec);
        let key = GpuKey::Capture(spec.clone());
        match capture.image {
            CaptureImage::Rgba { size, rgba } => cache.upload(
                compositor,
                &key,
                capture.version,
                size.width(),
                size.height(),
                rgba,
            )?,
            // Held at the size its items draw it, unless something reads its texels as
            // they are (#1139): a webcam shown small is converted straight into the
            // texels it is drawn with.
            CaptureImage::Cpu(frame) => match shot.capture_need(spec, frame.info().size) {
                Some(planned) => {
                    cache.upload_frame_drawn(compositor, &key, capture.version, frame, planned)?
                }
                None => cache.upload_frame(compositor, &key, capture.version, frame)?,
            },
            // A Spout sender's alpha as its source reads it; any other
            // capture opaque, as the CPU path ignores a capture's alpha (#451).
            CaptureImage::Gpu(frame) => match &spec.spec {
                CaptureSpec::Spout(_, SpoutAlpha::Straight) => {
                    cache.import(compositor, &key, frame)?
                }
                CaptureSpec::Spout(_, SpoutAlpha::Premultiplied) => {
                    cache.import_premultiplied(compositor, &key, frame)?
                }
                _ => cache.import_opaque(compositor, &key, frame)?,
            },
        };
        meter.capture(spec, started);
        fallback = Some(key);
    }
    meter.gpu_unit_none(compositor);
    meter.phase_since(Phase::Captures, capturing);
    let chaining = Instant::now();
    let ran = run_chains(
        compositor,
        (&mut *cache, &mut *chains, &mut *meter),
        shot,
        (live, captures),
        (at, song),
    );
    meter.gpu_unit_none(compositor);
    meter.phase_since(Phase::Chains, chaining);
    ran?;
    let stage = view
        .stage
        .then(|| shot.stage_of(view.mix, view.owner))
        .flatten();
    // The mix goes to the output stage's layer at the canvas size, or straight to the
    // output.
    let target = if stage.is_some() { canvas } else { output };
    if let Some(stage) = &stage
        && !chains.stage(&stage.mixed)
    {
        // Another output's frame drew this mix and ran its master stage this tick.
        return finish_stage(
            compositor,
            (cache, chains, meter),
            stage,
            (at, song),
            (output, readback),
        );
    }
    let (root, nested) = match (tracks, passes.split_last()) {
        (Some(_), _) => (None, passes),
        (None, Some((root, nested))) => (Some(root), nested),
        (None, None) => {
            if let Some(stage) = &stage {
                cache.layer(compositor, &stage.mixed, canvas.width(), canvas.height())?;
            }
            {
                let image = fallback.as_ref().and_then(|key| cache.get(key));
                // Scaled to fill the canvas, which the output follows (not the display),
                // and fitted inside the output like the canvas layer.
                let (scale, offset) = fit_inside(canvas, target);
                let items: Vec<Item<'_>> = image
                    .into_iter()
                    .map(|image| {
                        // By its extent, the size it is placed at: its texture is
                        // smaller when its upload is held at the size it is drawn.
                        let (width, height) = image.extent();
                        let sx = canvas.width() as f32 * scale / width as f32;
                        let sy = canvas.height() as f32 * scale / height as f32;
                        Item {
                            image,
                            placement: Placement::Legacy(LegacyTransform {
                                position: offset,
                                scale: [sx, sy],
                                ..LegacyTransform::IDENTITY
                            }),
                            crop: Crop::NONE,
                            opacity: OPAQUE,
                            blend: BlendMode::Normal,
                            visible: true,
                            camera: None,
                            depth_run: 0,
                            depth: None,
                            occludes: false,
                        }
                    })
                    .collect();
                let shown = scene(target, Color::BLACK, &items);
                let Some(stage) = &stage else {
                    return composite(compositor, meter, &shown, readback);
                };
                let layer = cache
                    .get(&stage.mixed)
                    .ok_or_else(|| RenderError::Invalid {
                        what: "cache",
                        detail: format!("no image for {:?}", stage.mixed),
                    })?;
                let started = Instant::now();
                meter.gpu_unit_composite(compositor);
                compositor.render_into(&shown, layer)?;
                meter.gpu_unit_none(compositor);
                let took = meter.phase_since(Phase::Passes, started);
                meter.composite(took);
            }
            return match &stage {
                Some(stage) => finish_stage(
                    compositor,
                    (cache, chains, meter),
                    stage,
                    (at, song),
                    (output, readback),
                ),
                None => Err(RenderError::Invalid {
                    what: "output stage",
                    detail: "a frame without an output stage reached it".into(),
                }),
            };
        }
    };
    let direct = target == canvas;
    // The internal show scene over program, transitions included: its root, and the
    // scenes its items nest, drawn with program's.
    let show = shot.show_of(view.mix);
    let (show_root, show_nested) = match show {
        Some((root, nested)) => (Some(root), nested),
        None => (None, &[][..]),
    };
    // A scene program nests at the same depth is drawn once, with program's.
    let show_nested: Vec<&Pass> = show_nested
        .iter()
        .filter(|pass| !nested.iter().any(|drawn| drawn.key == pass.key))
        .collect();
    claim_layers(compositor, (&mut *cache, &mut *chains), shot, view, output)?;
    // The sky backdrops of the 3D scenes this frame draws, before their
    // items borrow the cache.
    let root_pass = match (root, tracks) {
        (Some(root), None) => Some(root),
        _ => None,
    };
    for pass in nested
        .iter()
        .chain(root_pass)
        .chain(show_nested.iter().copied())
        .chain(show_root)
    {
        if !chains.holds_layer(&pass.key) {
            meter.gpu_unit_pass(compositor, &pass.scene);
            // A nested 3D scene's are drawn with its own pixels.
            let seen = shot.seen_size(&pass.scene)?;
            draw_sky(
                compositor,
                (&mut *cache, &*chains),
                (shot, pass),
                (at, seen),
                (live, captures),
            )?;
            draw_ground(
                compositor,
                (&mut *cache, &mut *chains),
                (shot, pass),
                (at, seen),
                (live, captures),
            )?;
        }
    }
    meter.gpu_unit_none(compositor);
    if let Some(transition) = tracks {
        draw_transition_skies(
            compositor,
            (&mut *cache, &mut *chains),
            (shot, transition),
            (at, canvas),
            (live, captures),
        )?;
    }
    // A nested scene that only shows one picture over all of its canvas is placed as
    // that picture; one that can't be this frame gets its layer.
    let mut shared = Vec::new();
    for pass in nested.iter().chain(show_nested.iter().copied()) {
        if chains.holds_layer(&pass.key) || !passes_through(shot, pass) {
            continue;
        }
        if share_pass(cache, chains, (shot, pass), (at, canvas), (live, captures)) {
            shared.push(pass.key.clone());
        } else {
            claim_drawn_layer(compositor, cache, shot, pass, canvas)?;
        }
    }
    {
        let image = cached;
        for pass in nested.iter().chain(show_nested.iter().copied()) {
            // The chains drew this scene at this depth already this frame, for a
            // chain that reads it: the same pass, so its layer holds what this one
            // would draw (#1070).
            if chains.reuse(&pass.key) || shared.contains(&pass.key) {
                continue;
            }
            let started = Instant::now();
            meter.gpu_unit_pass(compositor, &pass.scene);
            let camera = moved_camera(
                live.camera(pass),
                pass.camera.as_ref(),
                (shot, at, shot.pass_shown(pass)),
                (live, captures),
                chains,
            );
            warm_shared_lights(
                compositor,
                (cache, chains),
                (shot, pass),
                (at, camera),
                (live, captures),
            );
            let mut items = Vec::new();
            let camera = fill_items(
                &mut items,
                (cache, chains),
                (shot, pass),
                (at, canvas),
                (live, captures),
            );
            if !live.views(pass) {
                meter.drew_camera(&pass.scene, unlensed(shot, pass, camera));
            }
            under_sky(
                &mut items,
                (cache, chains),
                pass,
                shot.seen_size(&pass.scene)?,
                camera,
            );
            // A layer with fewer pixels than the canvas, for a nested scene shown small,
            // is drawn at its own size.
            // So is one with a size or resolution of its own. A 3D
            // scene's camera sees it on its layer's pixels, so its items stay
            // where they are in its space.
            let layer = image(cache, &pass.key)?;
            let drawn = FrameSize::new(layer.width(), layer.height()).unwrap_or(canvas);
            let (layout, origin) = layout_of(shot, pass, canvas);
            if pass.camera.is_none() && (drawn != canvas || layout != canvas) {
                scale_items(&mut items, (layout, origin), drawn);
            }
            render_models(
                compositor,
                (cache, chains),
                (shot, Some(pass)),
                &mut items,
                (pass.background, layer, drawn),
                (at, canvas, camera),
                live,
            )?;
            let took = meter.phase_since(Phase::Passes, started);
            meter.pass(&pass.scene, took);
        }
        let started = Instant::now();
        meter.gpu_unit_composite(compositor);
        // Where the mix shows a transparent pixel, the output is black.
        let mut items: Vec<Item<'_>> = Vec::new();
        // The show's models share a depth too. Their lights are drawn before program's
        // items borrow the cache.
        if let Some(show_root) = show_root {
            let camera = moved_camera(
                live.camera(show_root),
                show_root.camera.as_ref(),
                (shot, at, shot.pass_shown(show_root)),
                (live, captures),
                chains,
            );
            warm_shared_lights(
                compositor,
                (cache, chains),
                (shot, show_root),
                (at, camera),
                (live, captures),
            );
        }
        let (background, mut drawn_pass, mut drawn_camera) = match (root, tracks) {
            (_, Some(transition)) => {
                fill_tracks(
                    &mut items,
                    (cache, chains),
                    (shot, transition),
                    canvas,
                    at,
                    (live, captures),
                );
                (transition.background(at, shot.blending), None, None)
            }
            (Some(root), None) => {
                let camera = moved_camera(
                    live.camera(root),
                    root.camera.as_ref(),
                    (shot, at, shot.pass_shown(root)),
                    (live, captures),
                    chains,
                );
                warm_shared_lights(
                    compositor,
                    (cache, chains),
                    (shot, root),
                    (at, camera),
                    (live, captures),
                );
                let camera = fill_items(
                    &mut items,
                    (cache, chains),
                    (shot, root),
                    (at, canvas),
                    (live, captures),
                );
                if !live.views(root) {
                    meter.drew_camera(&root.scene, camera);
                }
                under_sky(&mut items, (cache, chains), root, canvas, camera);
                (root.background, Some(root), camera)
            }
            (None, None) => {
                items.clear();
                (Color::TRANSPARENT, None, None)
            }
        };
        let clear = background.over_black(shot.blending);
        // With the show scene up, program goes into its bottom layer, and its items
        // are placed over that. Its own background is never drawn: program fills it.
        if let Some(show_root) = show_root {
            let under = image(cache, &GpuKey::UnderShow)?;
            render_models(
                compositor,
                (cache, chains),
                (shot, drawn_pass),
                &mut items,
                (clear, under, canvas),
                (at, canvas, drawn_camera),
                live,
            )?;
            let mut over = Vec::new();
            let camera = fill_items(
                &mut over,
                (cache, chains),
                (shot, show_root),
                (at, canvas),
                (live, captures),
            );
            if !live.views(show_root) {
                meter.drew_camera(&show_root.scene, camera);
            }
            under_sky(&mut over, (cache, chains), show_root, canvas, camera);
            items.clear();
            items.push(fitted(under, canvas, canvas));
            items.extend(over);
            drawn_pass = Some(show_root);
            drawn_camera = camera;
        }
        match &stage {
            Some(stage) => {
                let mixed = image(cache, &stage.mixed)?;
                render_models(
                    compositor,
                    (cache, chains),
                    (shot, drawn_pass),
                    &mut items,
                    (clear, mixed, canvas),
                    (at, canvas, drawn_camera),
                    live,
                )?;
                meter.gpu_unit_none(compositor);
                let took = meter.phase_since(Phase::Passes, started);
                meter.composite(took);
            }
            // Only a pass whose models share one depth needs a layer of its own to draw
            // them into first. Every other frame the size of the canvas is
            // composited straight to the output.
            None if direct
                && drawn_pass.is_none_or(|pass| !scene_shares(shot, &pass.scene, drawn_camera)) =>
            {
                let shown = scene(output, clear, &items);
                return composite_from(compositor, meter, &shown, readback, started);
            }
            None => {
                // Claimed for a pass that can share (`claim_frame`); a camera that moved
                // into sharing this frame takes a layer for this frame only.
                let owned;
                let layer = match cache.get(&GpuKey::Program) {
                    Some(layer) => layer,
                    None => {
                        owned = compositor.layer(canvas.width(), canvas.height())?;
                        &owned
                    }
                };
                render_models(
                    compositor,
                    (cache, chains),
                    (shot, drawn_pass),
                    &mut items,
                    (clear, layer, canvas),
                    (at, canvas, drawn_camera),
                    live,
                )?;
                let placed = [fitted(layer, canvas, output)];
                let shown = scene(output, Color::BLACK, &placed);
                return composite_from(compositor, meter, &shown, readback, started);
            }
        }
    }
    match &stage {
        Some(stage) => finish_stage(
            compositor,
            (cache, chains, meter),
            stage,
            (at, song),
            (output, readback),
        ),
        // Every path without a stage returned above.
        None => Err(RenderError::Invalid {
            what: "output stage",
            detail: "a frame without an output stage reached it".into(),
        }),
    }
}

/// Runs the output stage's chains of `stage` over its mix's layer, already drawn this
/// frame, and draws what they make into an `output`-sized frame, fitted inside it like
/// the canvas layer: the master chain once per frame of the cache, however
/// many outputs draw the mix, then the output's own. A chain that failed this frame
/// draws a black frame, as a failed chain draws nothing elsewhere: the unfiltered mix
/// never leaves in its place.
///
/// # Errors
/// What the compositor reports for the frame's pass.
fn finish_stage(
    compositor: &mut Compositor,
    (cache, chains, meter): (&mut ResourceCache<GpuKey>, &mut Chains, &mut DrawMeter),
    stage: &Stage<'_>,
    (at, song): (MediaTime, crate::tempo::Song),
    (output, readback): (FrameSize, bool),
) -> Result<Output, RenderError> {
    let started = Instant::now();
    let mut shown = None;
    let mut failed = false;
    for (owner, chain) in [stage.master, stage.output].into_iter().flatten() {
        let key = GpuKey::Filtered(owner.clone());
        if chains.stage(&key) {
            let running = Instant::now();
            meter.gpu_unit_chain(compositor, owner);
            chains.run_one(compositor, cache, (owner, chain), (at, song));
            meter.gpu_unit_none(compositor);
            meter.chain(owner, running);
        }
        failed |= chains.failed(&key);
        shown = Some(key);
    }
    let shown = shown.as_ref().unwrap_or(&stage.mixed);
    // Fitted at its own size: an aspect ratio filter changes it.
    let placed: Vec<Item<'_>> = cache
        .get(shown)
        .filter(|_| !failed)
        .and_then(|image| {
            let size = FrameSize::new(image.width(), image.height()).ok()?;
            Some(fitted(image, size, output))
        })
        .into_iter()
        .collect();
    let drawn = compositor.render(&scene(output, Color::BLACK, &placed), readback);
    meter.phase_since(Phase::Finish, started);
    drawn
}

/// `compositor.render` of `shown`, the program scene's composite into the frame, timed
/// into `meter` from `started`: the readback's wait counts toward the finish phase, the
/// rest toward the composite.
fn composite_from(
    compositor: &mut Compositor,
    meter: &mut DrawMeter,
    shown: &Scene<'_>,
    readback: bool,
    started: Instant,
) -> Result<Output, RenderError> {
    meter.gpu_unit_composite(compositor);
    let drawn = compositor.render(shown, readback);
    meter.gpu_unit_none(compositor);
    let took = started.elapsed();
    let waited = compositor.readback_wait().min(took);
    meter.phase(Phase::Finish, waited);
    meter.phase(Phase::Passes, took.saturating_sub(waited));
    meter.composite(took.saturating_sub(waited));
    drawn
}

/// [`composite_from`] starting now.
fn composite(
    compositor: &mut Compositor,
    meter: &mut DrawMeter,
    shown: &Scene<'_>,
    readback: bool,
) -> Result<Output, RenderError> {
    composite_from(compositor, meter, shown, readback, Instant::now())
}

/// Tells `chains` that `shot` is drawn in `cache`'s current frame, before any shot of
/// it is ([`Chains::want`]): a frame that draws several shots keeps every one's
/// filters, rather than the first retiring those only a later one has.
pub(crate) fn want_chains(chains: &mut Chains, cache: &ResourceCache<GpuKey>, shot: &Shot) {
    chains.want(cache.frame(), shot.chains.keys().chain(shot.stages.keys()));
}

/// Runs `shot`'s video chains, once per frame of the cache however many mixes draw it
/// ([`Chains::begin`]), each after the passes of the scenes it reads, which are drawn
/// into their [`GpuKey::reference`] layers first ([`schedule_chains`]). A later shot of
/// the frame (a monitored scene, after the mixes) runs only the chains, item boxes and
/// passes no earlier shot ran ([`Chains::first_step`]), and reads the rest's output.
///
/// # Errors
/// What the compositor reports for a scene layer or pass. That fails the frame, as a
/// failed nested pass does: the chains after it don't run.
fn run_chains(
    compositor: &mut Compositor,
    (cache, chains, meter): (&mut ResourceCache<GpuKey>, &mut Chains, &mut DrawMeter),
    shot: &Shot,
    (live, captures): (&LiveParams, &dyn Captures),
    (at, song): (MediaTime, crate::tempo::Song),
) -> Result<(), RenderError> {
    // A Move blending an item's effects gives its chain this frame's settings,
    // and motion moves the settings it drives from there.
    let blended = shot.drive(
        shot.transition
            .as_ref()
            .filter(|transition| !transition.blends.is_empty())
            .map(|transition| transition.blended(at))
            .unwrap_or_default(),
        at,
    );
    // A later shot of the frame runs only what no earlier one did: a monitored scene
    // the program stage draws after the mixes has chains and boxes of its own, and
    // reads the output of those it shares with them.
    let mut ran = chains.begin(compositor, cache, &shot.chains, &shot.stages, &blended);
    let canvas = shot.canvas()?;
    for step in &shot.chain_steps {
        let started = Instant::now();
        let first = match step {
            ChainStep::Run(owner) => chains.first_step(owner, false),
            ChainStep::Box(owner) => chains.first_step(owner, true),
            ChainStep::Pass(pass) => !chains.holds_layer(&pass.key),
        };
        if !first {
            continue;
        }
        ran = true;
        match step {
            ChainStep::Run(source) => {
                if let Some(chain) = shot.chains.get(source) {
                    // A model source's filters over an item's layer count toward the
                    // item, as its box does.
                    let timed = match source {
                        ChainOwner::Shown(_, scene, item) => {
                            &ChainOwner::Item(scene.clone(), item.clone())
                        }
                        other => other,
                    };
                    meter.gpu_unit_chain(compositor, timed);
                    chains.run_one(compositor, cache, (source, chain), (at, song));
                    meter.chain(timed, started);
                }
            }
            ChainStep::Box(owner) => {
                if let Some(boxed) = shot.boxes.get(owner) {
                    meter.gpu_unit_chain(compositor, owner);
                    // A layer too large for the adapter blanks its item, not the frame.
                    match draw_box(
                        compositor,
                        (&mut *cache, &mut *chains),
                        (shot, at),
                        owner,
                        boxed,
                        (live, captures),
                    ) {
                        Ok(()) => chains.drew_box(owner),
                        Err(error) => chains.fail_box(owner, &error),
                    }
                    // The box counts toward the item's effects, which run next.
                    meter.chain(owner, started);
                }
            }
            ChainStep::Pass(pass) => {
                meter.gpu_unit_pass(compositor, &pass.scene);
                // Placed as the one picture it shows, with no layer drawn.
                if passes_through(shot, pass)
                    && share_pass(cache, chains, (shot, pass), (at, canvas), (live, captures))
                {
                    chains.drew_layer(&pass.key);
                    continue;
                }
                claim_drawn_layer(compositor, cache, shot, pass, canvas)?;
                // A nested 3D scene's depth, surface buffer, sky and ground have its own
                // pixels, as its layer does.
                let seen = shot.seen_size(&pass.scene)?;
                if let Some(depth) = &pass.view_depth {
                    cache.depth_layer(compositor, depth, seen.width(), seen.height())?;
                }
                if pass.surface {
                    for (n, key) in surface_keys(&pass.scene).iter().enumerate() {
                        cache.surface_layer(compositor, key, (seen.width(), seen.height()), n)?;
                    }
                }
                draw_sky(
                    compositor,
                    (&mut *cache, &*chains),
                    (shot, pass),
                    (at, seen),
                    (live, captures),
                )?;
                draw_ground(
                    compositor,
                    (&mut *cache, &mut *chains),
                    (shot, pass),
                    (at, seen),
                    (live, captures),
                )?;
                let mut items = Vec::new();
                let camera = moved_camera(
                    live.camera(pass),
                    pass.camera.as_ref(),
                    (shot, at, shot.pass_shown(pass)),
                    (live, captures),
                    chains,
                );
                warm_shared_lights(
                    compositor,
                    (cache, chains),
                    (shot, pass),
                    (at, camera),
                    (live, captures),
                );
                let camera = fill_items(
                    &mut items,
                    (&*cache, &*chains),
                    (shot, pass),
                    (at, canvas),
                    (live, captures),
                );
                if !live.views(pass) {
                    meter.drew_camera(&pass.scene, unlensed(shot, pass, camera));
                }
                under_sky(&mut items, (&*cache, &*chains), pass, seen, camera);
                let Some(layer) = cache.get(&pass.key) else {
                    continue;
                };
                // A nested 2D scene shown small has a layer of fewer pixels.
                // A 3D scene's, whose depth the filters read, has the canvas's, or the
                // pixels of its own its camera sees it on, its items staying
                // where they are in its space.
                let size = FrameSize::new(layer.width(), layer.height()).unwrap_or(canvas);
                let (layout, origin) = layout_of(shot, pass, canvas);
                if pass.camera.is_none() && (size != canvas || layout != canvas) {
                    scale_items(&mut items, (layout, origin), size);
                }
                let shared = render_models(
                    compositor,
                    (&*cache, &mut *chains),
                    (shot, Some(pass)),
                    &mut items,
                    (pass.background, layer, size),
                    (at, canvas, camera),
                    live,
                )?;
                let drawn = scene(size, pass.background, &items);
                // The scene depth the pass wrote is folded into the view depth only at
                // the size its camera sees it on, which a 3D scene's layer always has. What
                // is folded in is not drawn there again, so both go by this one answer.
                let folded = shared && size == seen;
                profile::gpu_part(compositor, Some(profile::GpuPart::ViewDepth));
                let view = match (&pass.view_depth, camera) {
                    (Some(depth), Some(camera)) => draw_view_depth(
                        compositor,
                        (&*cache, &*chains),
                        (shot, pass, &drawn),
                        depth,
                        (at, canvas, camera),
                        (live, None, folded),
                    )?,
                    _ => None,
                };
                if folded
                    && let Some(depth) = &pass.view_depth
                    && let Some(image) = cache.get(depth)
                {
                    // The shared pass wrote geometric depth. Fold it into the view
                    // depth under the cards `draw_view_depth` just placed.
                    compositor.blend_scene_depth(image)?;
                }
                profile::gpu_part(compositor, None);
                drop(items);
                if let (Some(depth), Some(view)) = (&pass.view_depth, view) {
                    // The scene's lights, for the filters that light what they add.
                    let mut lights = std::mem::take(&mut chains.lights);
                    let mut shadowed = std::mem::take(&mut chains.shadowed);
                    lights.clear();
                    shadowed.clear();
                    scene_lights(
                        (shot, &*chains),
                        &pass.scene,
                        (at, &view),
                        live,
                        (&mut lights, &mut shadowed),
                    );
                    // Its shadow maps, for a filter that reads them, unless a model
                    // that receives them drew them this run.
                    let reads_shadows = pass.reads_shadows;
                    if reads_shadows
                        && !shadowed.is_empty()
                        && chains.shadows_of(&pass.scene).is_none()
                    {
                        profile::gpu_part(compositor, Some(profile::GpuPart::ShadowMaps));
                        let maps = draw_shadows(
                            compositor,
                            (&mut *cache, &mut *chains),
                            (shot, at),
                            &pass.scene,
                            (&lights, &shadowed),
                            (live, captures),
                        )
                        .unwrap_or_else(|error| {
                            tracing::debug!(scene = %pass.scene, %error, "shadow maps not drawn this frame");
                            Vec::new()
                        });
                        profile::gpu_part(compositor, None);
                        chains.drew_shadows(&pass.scene, maps);
                    }
                    // The scene mirrored in its floor, for a filter that reflects it.
                    let reflection = match (pass.reflection, camera) {
                        // The ground mirrored the scene in this plane this frame:
                        // the same picture, at whatever size it drew it.
                        (Some(mirror), Some(_))
                            if chains.ground_mirrors.get(&pass.scene)
                                == Some(&(cache.frame(), mirror.floor)) =>
                        {
                            Some((
                                GpuKey::Reflection(pass.scene.clone()),
                                GpuKey::ReflectionDepth(pass.scene.clone()),
                                mirror.floor,
                            ))
                        }
                        (Some(mirror), Some(camera)) => draw_reflection(
                            compositor,
                            (&mut *cache, &*chains),
                            (shot, at),
                            pass,
                            (mirror, camera),
                            &lights,
                            (live, captures),
                        )
                        .unwrap_or_else(|error| {
                            tracing::debug!(scene = %pass.scene, %error, "reflection not drawn this frame");
                            None
                        }),
                        _ => None,
                    };
                    // What its models show a screen-space reflection, for a filter that
                    // reads it.
                    profile::gpu_part(compositor, Some(profile::GpuPart::Surface));
                    let surface = match (pass.surface, camera) {
                        (true, Some(camera)) => draw_surface(
                            compositor,
                            (&*cache, &*chains),
                            (shot, pass),
                            (at, canvas, camera),
                            (&lights, live),
                        )
                        .unwrap_or_else(|error| {
                            tracing::debug!(scene = %pass.scene, %error, "surface buffer not drawn this frame");
                            None
                        }),
                        _ => None,
                    };
                    profile::gpu_part(compositor, None);
                    chains.drew_depth(
                        cache,
                        &pass.scene,
                        depth,
                        (view, &lights),
                        reads_shadows,
                        (
                            reflection
                                .as_ref()
                                .map(|(image, depth, floor)| (image, depth, *floor)),
                            surface.as_ref(),
                        ),
                    );
                    chains.lights = lights;
                    chains.shadowed = shadowed;
                }
                chains.drew_layer(&pass.key);
                meter.pass(&pass.scene, started.elapsed());
            }
        }
    }
    if !ran {
        return Ok(());
    }
    // The reflection probes due, now that every item's layer is drawn.
    // A capture that can't be drawn leaves the last one.
    if let Err(error) = probes::draw_probes(
        compositor,
        (&mut *cache, &mut *chains),
        (shot, at),
        (live, captures),
    ) {
        tracing::debug!(%error, "reflection probe not captured this frame");
    }
    Ok(())
}

/// The image an item's effects read: what the item shows, as the chain phase draws it.
/// A nested scene is drawn there at [`REFERENCE_DEPTH`], or read from its own chain.
fn box_input(shot: &Shot, source: &SourceRef) -> Option<GpuKey> {
    Some(match source {
        SourceRef::Scene(inner) if !shot.chains.contains_key(&ChainOwner::Scene(inner.clone())) => {
            GpuKey::reference(inner)
        }
        SourceRef::Boxed(..) => return None,
        other => key(other, shot),
    })
}

/// Draws the item of `boxed`, the effects of `owner`, into its [`GpuKey::ItemBox`]
/// layer before they run: cropped and fitted into its box, centred, flat and
/// unrotated, with its live values applied. An item whose image isn't
/// there this frame (a failed upload or chain) fails its chain, so it draws nothing.
///
/// # Errors
/// What the compositor reports for the layer or its pass.
fn draw_box(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, at): (&Shot, MediaTime),
    owner: &ChainOwner,
    boxed: &ItemBox,
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    let ChainOwner::Item(scene_id, item_id) = owner else {
        return Ok(());
    };
    let key = GpuKey::ItemBox(scene_id.clone(), item_id.clone());
    if boxed.boxed.model {
        // Its layer is made where the model's box on the canvas is known.
        return draw_model(
            compositor,
            (cache, chains),
            (shot, at),
            (owner, &key),
            boxed,
            (live, captures),
        );
    }
    let [width, height] = boxed.boxed.pixels(chains.model_percent.get());
    cache.layer(compositor, &key, width, height)?;
    let input = box_input(shot, &boxed.source).filter(|input| !chains.failed(input));
    let (placement, crop) = live.apply_at(
        &boxed.item,
        boxed.through.as_ref(),
        (boxed.placement, boxed.crop),
        at,
    );
    let by = shot.motion_at(&boxed.item, &boxed.motion, at);
    // Where a lit card's box is in the scene: placed, then moved by its motion.
    let lit_at = boxed
        .boxed
        .lit
        .then(|| motion::apply(&by, placement, crop, OPAQUE))
        .and_then(|(placement, crop, _)| boxed.boxed.geometry_of(placement, crop))
        .and_then(|geometry| match boxed.groups.as_deref() {
            Some(groups) => groups::place_at(groups, (geometry, OPAQUE), shot, at, live)
                .map(|(geometry, _)| geometry),
            None => Some(geometry),
        });
    let (placement, crop) = boxed.boxed.moved_inside(&by, placement, crop);
    let inside = boxed
        .boxed
        .geometry_of(placement, crop)
        .and_then(|geometry| boxed.boxed.inside(&geometry));
    // A lit card is drawn flat into a layer of its own, then lit into its box.
    let unlit = GpuKey::UnlitBox(scene_id.clone(), item_id.clone());
    if boxed.boxed.lit {
        cache.layer(compositor, &unlit, width, height)?;
    }
    // Placed at its box's size in canvas pixels, whatever its texels, so its effects'
    // pixel settings count as the pad does. Set each frame: a layer
    // reused at the same size keeps the extent it was last given.
    if let Some(extent) = boxed.boxed.extent() {
        cache.set_extent(&key, extent);
    }
    let flat = if boxed.boxed.lit { &unlit } else { &key };
    let (Some(image), Some(inside), Some(layer)) = (
        input.as_ref().and_then(|input| cache.get(input)),
        inside,
        cache.get(flat),
    ) else {
        chains.fail(owner);
        return Ok(());
    };
    // Flat in its box: the box itself is placed in 3D where its item is.
    let items = [Item {
        image,
        placement: Placement::Geometry(inside),
        crop,
        opacity: OPAQUE,
        blend: BlendMode::Normal,
        visible: true,
        camera: None,
        depth_run: 0,
        depth: None,
        occludes: false,
    }];
    let size = FrameSize::new(width, height).map_err(|_| RenderError::Invalid {
        what: "item box",
        detail: format!("an effects layer of {width}x{height}"),
    })?;
    compositor.render_into(&scene(size, Color::TRANSPARENT, &items), layer)?;
    if !boxed.boxed.lit {
        return Ok(());
    }
    light_card(
        compositor,
        (cache, chains),
        (shot, at),
        (owner, &unlit, &key),
        (boxed, lit_at),
        (live, captures),
    )
}

/// Lights `unlit`, the picture of the card `boxed` flat in its box, into its box layer
/// `key`: shaded where the box sits in its 3D scene this frame,
/// by the scene's lights, the shadow maps it receives and its environment, seen from the
/// scene's camera as it moves. With no light of any type it is copied as it is, unlit;
/// one that can't be lit fails its item.
///
/// # Errors
/// What the compositor reports for drawing into the layer.
/// Poses a rigged model's upload as its source shows it now, for
/// every draw that follows: its layer, its reflection, its view depth and the shadow
/// maps.
fn pose(
    (compositor, chains): (&Compositor, &Chains),
    model: &jstream_render::GpuModel,
    shown: &jstream_sources::ShownModel,
) {
    // Once a composition: the draws after the first would find the palette there.
    if let Some(palette) = &shown.pose
        && chains.frame.borrow_mut().first_pose(
            std::ptr::from_ref(model).addr(),
            Arc::as_ptr(palette).addr(),
        )
    {
        compositor.pose_model(model, palette);
    }
}

fn light_card(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, at): (&Shot, MediaTime),
    (owner, unlit, key): (&ChainOwner, &GpuKey, &GpuKey),
    (boxed, geometry): (&ItemBox, Option<ItemGeometry>),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    let ChainOwner::Item(scene_id, _) = owner else {
        return Ok(());
    };
    let camera = moved_camera(
        live.camera_of(scene_id, boxed.camera.as_ref()),
        boxed.camera.as_ref(),
        (shot, at, shot.shown_at(&boxed.item)),
        (live, captures),
        chains,
    );
    let surface = geometry
        .and_then(|geometry| geometry.surface)
        .unwrap_or_default();
    let view = camera.and_then(|camera| camera.view(shot.seen_canvas(scene_id)).ok());
    let (lights, shadowed) = light_scene(
        compositor,
        (&mut *cache, &mut *chains),
        (shot, at),
        scene_id,
        (view.as_ref().filter(|_| surface.lit), surface.shadows),
        (live, captures),
    );
    let maps = if surface.shadows {
        shadow_maps(&*cache, chains, scene_id)
    } else {
        Vec::new()
    };
    let environment = scene_sky((shot, &*cache), chains, scene_id, at, live);
    let result = match (geometry, camera, cache.get(unlit), cache.get(key)) {
        // Lit while the scene has a light of any type (decision 10).
        (Some(geometry), Some(camera), Some(image), Some(layer))
            if surface.lit && (!lights.is_empty() || environment.is_some()) =>
        {
            Some(compositor.light_card(
                &jstream_render::CardDraw {
                    image,
                    geometry,
                    camera,
                    roughness: surface.roughness.get(),
                    metalness: surface.metalness.get(),
                    emissive: surface.emissive.get(),
                    lights: &lights,
                    shadows: &maps,
                    environment,
                    // What the scene's probes saw, inside one.
                    probe: probes::lookup(
                        (&*cache, &*chains),
                        shot,
                        scene_id,
                        probes::centre_of(geometry),
                        (at, live),
                    ),
                },
                layer,
            ))
        }
        // Unlit: the picture as it is.
        (_, _, Some(image), Some(layer)) => {
            let (width, height) = (layer.width(), layer.height());
            let items = [Item {
                image,
                placement: Placement::Layer(ItemGeometry::covering_canvas(width, height).map_err(
                    |_| RenderError::Invalid {
                        what: "item box",
                        detail: format!("a lit card's layer of {width}x{height}"),
                    },
                )?),
                crop: Crop::NONE,
                opacity: OPAQUE,
                blend: BlendMode::Normal,
                visible: true,
                camera: None,
                depth_run: 0,
                depth: None,
                occludes: false,
            }];
            let size = FrameSize::new(width, height).map_err(|_| RenderError::Invalid {
                what: "item box",
                detail: format!("a lit card's layer of {width}x{height}"),
            })?;
            Some(compositor.render_into(&scene(size, Color::TRANSPARENT, &items), layer))
        }
        _ => None,
    };
    drop(maps);
    chains.lights = lights;
    chains.shadowed = shadowed;
    match result {
        Some(result) => result,
        None => {
            chains.fail(owner);
            Ok(())
        }
    }
}

/// Where the 3D model item `boxed` shows is posed at `at`: its geometry with its live
/// values and motion applied, and where its 3D groups place it. `None` for a box that
/// isn't placed by a geometry.
fn model_geometry(
    shot: &Shot,
    boxed: &ItemBox,
    at: MediaTime,
    live: &LiveParams,
) -> Option<ItemGeometry> {
    let (placement, crop) = live.apply_at(
        &boxed.item,
        boxed.through.as_ref(),
        (boxed.placement, boxed.crop),
        at,
    );
    let by = shot.motion_at(&boxed.item, &boxed.motion, at);
    let (placement, _) = boxed.boxed.moved_inside(&by, placement, crop);
    match (boxed.groups.as_deref(), placement) {
        (Some(groups), Placement::Geometry(geometry)) => {
            groups::place_at(groups, (geometry, OPAQUE), shot, at, live)
                .map(|(geometry, _)| geometry)
        }
        (_, Placement::Geometry(geometry)) => Some(geometry),
        _ => None,
    }
}

/// The running transition's track that draws `owner`'s box, if one does.
fn track_of<'a>(shot: &'a Shot, owner: &ChainOwner) -> Option<(&'a Transitioning, &'a TrackEntry)> {
    let transition = shot.transition.as_ref()?;
    let ChainOwner::Item(scene, item) = owner else {
        return None;
    };
    let entry = transition
        .tracks
        .iter()
        .find(|(key, ..)| key.boxed_item() == Some((scene, item)))?;
    Some((transition, entry))
}

/// Where a model a running transition's track draws is posed at `at`: the track's
/// geometry `elapsed_ms` into it, as the track places the model's layer, or
/// [`model_geometry`] when the track draws nothing then.
fn tracked_model_geometry(
    shot: &Shot,
    (entry, boxed): (&TrackEntry, &ItemBox),
    (elapsed_ms, at): (f32, MediaTime),
    live: &LiveParams,
) -> Option<ItemGeometry> {
    let (key, track, _, moved, groups) = entry;
    sample_track(
        shot,
        (key, track, moved, groups),
        (elapsed_ms, canvas_size(shot.canvas)),
        at,
        live,
    )
    .map(|sampled| sampled.geometry)
    .or_else(|| model_geometry(shot, boxed, at, live))
}

/// How the model item `owner`'s box is posed at `at`, with the camera a running
/// transition's track sees it through when one draws it. A track moves the model
/// from its pose at one end to its pose at the other along with the camera, so the
/// model is posed where the track is, not where its box ends up; any other model is
/// posed by [`model_geometry`] and has no track camera.
fn model_pose(
    shot: &Shot,
    (owner, boxed): (&ChainOwner, &ItemBox),
    at: MediaTime,
    chains: &Chains,
    (live, captures): (&LiveParams, &dyn Captures),
) -> Option<(ItemGeometry, Option<SceneCamera>)> {
    let Some((transition, entry)) = track_of(shot, owner) else {
        return Some((model_geometry(shot, boxed, at, live)?, None));
    };
    let (key, track, seen, ..) = entry;
    let cameras = moving_cameras((shot, transition), chains, at, (live, captures));
    let elapsed = transition::elapsed_ms(transition.start, at);
    let camera = transition.camera(&cameras, (key, track, *seen), elapsed);
    let geometry = tracked_model_geometry(shot, (entry, boxed), (elapsed, at), live)?;
    Some((geometry, camera))
}

/// Whether the model `image` places is drawn into the shared pass, so its private
/// depth must not be copied into the view depth.
fn model_layer_shares(shot: &Shot, image: &GpuKey, camera: Option<SceneCamera>) -> bool {
    image
        .boxed_item()
        .is_some_and(|(scene, item)| item_shares(shot, scene, item, camera))
}

/// Whether `owner`'s model is drawn into its scene's shared colour and depth
/// rather than a layer of its own: it is one of its scene's [`SceneModels`], no track
/// draws it, the camera lets it share and the scene's models share
/// ([`SceneModels::shares`]): another model of the scene can too, or it is alone and
/// its own layer would hold the whole canvas.
fn model_shares(shot: &Shot, owner: &ChainOwner, camera: Option<SceneCamera>) -> bool {
    match owner {
        ChainOwner::Item(scene, item) => item_shares(shot, scene, item, camera),
        _ => false,
    }
}

fn item_shares(shot: &Shot, scene: &SceneId, item: &ItemId, camera: Option<SceneCamera>) -> bool {
    camera_shares(camera)
        && shot.scene_models(scene).is_some_and(|models| {
            camera.is_some_and(|camera| models.shares(camera)) && models.sharing(item).is_some()
        })
}

/// The other models of `scene` that the model of item `own` is drawn behind:
/// each model of the scene's pass but that item's (which the pass may place through its
/// effects' output rather than its layer) that writes the scene depth
/// where it is drawn, seen through `camera` and placed as the pass places it at `at`. A
/// model the shared pass draws writes it at full opacity with the `normal` blend;
/// one with a layer of its own where it occludes, with the
/// `normal` blend at half opacity or more. Only their opaque and
/// masked surfaces are drawn behind. A model a transition's track draws, one that failed
/// and one not uploaded yet are left out. A rigged model is posed for it as it is shown.
fn nearer_models<'c>(
    compositor: &Compositor,
    (cache, chains): (&'c ResourceCache<GpuKey>, &'c Chains),
    (shot, at): (&Shot, MediaTime),
    (scene, own): (&SceneId, &ItemId),
    (live, camera): (&LiveParams, SceneCamera),
) -> Vec<jstream_render::ModelDraw<'c>> {
    let Some(pass) = scene_pass(shot, scene) else {
        return Vec::new();
    };
    let size = [shot.canvas.width as f32, shot.canvas.height as f32];
    let mut nearer = Vec::new();
    for layer in &pass.layers {
        if layer.moving.is_some() || !layer.boxed.as_ref().is_some_and(|boxed| boxed.model) {
            continue;
        }
        let Some((layer_scene, item)) = layer.image.boxed_item() else {
            continue;
        };
        if layer_scene != scene || item == own {
            continue;
        }
        let shown = shot
            .boxes
            .get(&ChainOwner::Item(layer_scene.clone(), item.clone()))
            .and_then(|boxed| match &boxed.source {
                SourceRef::Frame(id) => shot
                    .frames
                    .get(id)
                    .and_then(|frame| frame.model.as_ref())
                    .map(|shown| (id, shown)),
                _ => None,
            });
        let Some((source, shown)) = shown else {
            continue;
        };
        let Some(model) = chains.model(source) else {
            continue;
        };
        let Some(posed) = layer_pose(
            layer,
            (cache, chains),
            shot,
            (at, size),
            (live, None),
            Some(camera),
        ) else {
            continue;
        };
        let Placement::Layer(geometry) = posed.placement else {
            continue;
        };
        let writes = if item_shares(shot, scene, item, Some(camera)) {
            posed.opacity >= 1.0 && posed.blend == BlendMode::Normal
        } else {
            layer_occludes(shot, &layer.image, posed.opacity, posed.blend)
        };
        if !writes {
            continue;
        }
        pose((compositor, chains), model, shown);
        nearer.push(occluder_draw(model, geometry, camera, shown));
    }
    nearer
}

/// The other models a running transition's tracks draw that the model of `own`, drawn
/// by a track itself and seen through `camera`, is drawn behind: each one whose track
/// sees it through that same camera, posed where its track is at `at`
/// ([`tracked_model_geometry`]), that writes depth where it is drawn: where it
/// occludes, with the `normal` blend at half opacity or more, as [`nearer_models`]
/// says of a model with a layer of its own. Each track composites its own layer, so
/// without this a Move would lay one model's layer over another's whatever their
/// depths. A model of another scene counts too: the tracks of a glide share its
/// camera, so a 3D group's children are drawn behind the scene that holds them. A
/// model that failed and one not uploaded yet are left out.
fn nearer_tracked<'c>(
    compositor: &Compositor,
    chains: &'c Chains,
    (shot, at): (&Shot, MediaTime),
    own: &ChainOwner,
    (live, captures, camera): (&LiveParams, &dyn Captures, SceneCamera),
) -> Vec<jstream_render::ModelDraw<'c>> {
    let Some(transition) = shot.transition.as_ref() else {
        return Vec::new();
    };
    let cameras = moving_cameras((shot, transition), chains, at, (live, captures));
    let elapsed = transition::elapsed_ms(transition.start, at);
    let size = canvas_size(shot.canvas);
    let mut nearer = Vec::new();
    for entry in &transition.tracks {
        let (key, track, seen, moved, groups) = entry;
        let Some((scene, item)) = key.boxed_item() else {
            continue;
        };
        let owner = ChainOwner::Item(scene.clone(), item.clone());
        if &owner == own || chains.failed(key) || !shot.is_model_box(key) {
            continue;
        }
        if transition.camera(&cameras, (key, track, *seen), elapsed) != Some(camera) {
            continue;
        }
        let Some(boxed) = shot.boxes.get(&owner) else {
            continue;
        };
        let SourceRef::Frame(source) = &boxed.source else {
            continue;
        };
        let (Some(model), Some(shown)) = (
            chains.model(source),
            shot.frames
                .get(source)
                .and_then(|frame| frame.model.as_ref()),
        ) else {
            continue;
        };
        let Some(sampled) =
            sample_track(shot, (key, track, moved, groups), (elapsed, size), at, live)
        else {
            continue;
        };
        if !layer_occludes(shot, key, sampled.opacity, sampled.blend) {
            continue;
        }
        let Some(geometry) = tracked_model_geometry(shot, (entry, boxed), (elapsed, at), live)
        else {
            continue;
        };
        pose((compositor, chains), model, shown);
        nearer.push(occluder_draw(model, geometry, camera, shown));
    }
    nearer
}

/// Whether a model with a layer of its own, placed by `image` at `opacity` with
/// `blend`, writes depth that the models drawn behind it test against: it occludes
/// ([`model_occludes`]) and is drawn with the `normal` blend at half opacity or more.
/// [`nearer_models`] and [`nearer_tracked`] both judge their occluders by it.
fn layer_occludes(shot: &Shot, image: &GpuKey, opacity: f32, blend: BlendMode) -> bool {
    opacity >= 0.5 && blend == BlendMode::Normal && model_occludes(shot, image)
}

/// The depth-only draw of an occluding `model` at `geometry`, seen through `camera`,
/// that [`nearer_models`] and [`nearer_tracked`] hand to the model drawn behind it:
/// no lights, shadows, environment, floor, material drives or reflection, as only
/// its depth is kept.
fn occluder_draw<'c>(
    model: &'c jstream_render::GpuModel,
    geometry: ItemGeometry,
    camera: SceneCamera,
    shown: &jstream_sources::ShownModel,
) -> jstream_render::ModelDraw<'c> {
    jstream_render::ModelDraw {
        model,
        geometry,
        camera: Some(camera),
        lighting: shown.lighting,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    }
}

/// Whether the models of scene `scene` share the scene depth, through a
/// camera that lets them: as [`SceneModels::shares`] says of its models.
fn scene_shares(shot: &Shot, scene: &SceneId, camera: Option<SceneCamera>) -> bool {
    camera_shares(camera)
        && camera.is_some_and(|camera| {
            shot.scene_models(scene)
                .is_some_and(|models| models.shares(camera))
        })
}

/// One sharing model's pose, gathered before the draws borrow the cache.
struct SharedPose<'a> {
    source: &'a SourceId,
    shown: &'a jstream_sources::ShownModel,
    geometry: ItemGeometry,
    opacity: f32,
    blend: BlendMode,
    /// The item, for its material drives.
    owner: &'a ChainOwner,
}

/// Draws `pass`'s models that [`model_shares`] into `layer`, between the items with no
/// camera and the ones seen through `camera`. Returns whether it did: the scene depth
/// then holds those models, for [`Compositor::blend_scene_depth`]. Items of models it
/// drew are removed from `items`. With nothing to share, or no camera, this is
/// [`Compositor::render_into`].
///
/// # Errors
/// What the compositor reports for the pass or a model.
/// Draws the shadow maps a pass's sharing models receive, before the pass's items
/// borrow the cache. A model that keeps its own layer draws them itself.
fn warm_shared_lights(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, pass): (&Shot, &Pass),
    (at, camera): (MediaTime, Option<SceneCamera>),
    (live, captures): (&LiveParams, &dyn Captures),
) {
    let Some(camera) = camera else {
        return;
    };
    if !scene_shares(shot, &pass.scene, Some(camera)) {
        return;
    }
    let needs = shot.scene_models(&pass.scene).is_some_and(|models| {
        models
            .models
            .values()
            .any(|model| model.lit && !model.tracked)
    });
    if !needs {
        return;
    }
    let view = camera.view(shot.seen_canvas(&pass.scene)).ok();
    let (lights, shadowed) = light_scene(
        compositor,
        (cache, chains),
        (shot, at),
        &pass.scene,
        (view.as_ref(), true),
        (live, captures),
    );
    chains.lights = lights;
    chains.shadowed = shadowed;
}

fn render_models<'a>(
    compositor: &mut Compositor,
    (cache, chains): (&ResourceCache<GpuKey>, &mut Chains),
    (shot, pass): (&Shot, Option<&Pass>),
    items: &mut Vec<Item<'a>>,
    (background, layer, size): (Color, &jstream_render::Image, FrameSize),
    (at, canvas, camera): (MediaTime, FrameSize, Option<SceneCamera>),
    live: &LiveParams,
) -> Result<bool, RenderError> {
    let Some(pass) = pass else {
        compositor.render_into(&scene(size, background, items), layer)?;
        return Ok(false);
    };
    let Some(camera) = camera else {
        compositor.render_into(&scene(size, background, items), layer)?;
        return Ok(false);
    };
    // A model alone keeps its windowed layer unless that layer would hold the
    // whole canvas. Whether the scene shares is what `draw_model` went by
    // (`scene_shares`) when it left these models' layers undrawn: so they are drawn here
    // even when only one of them has a pose this frame, its neighbour's upload refused.
    // Counting the poses instead would composite the one model left from the layer
    // nothing drew.
    let models = shot
        .scene_models(&pass.scene)
        .filter(|models| camera_shares(Some(camera)) && models.shares(camera));
    let Some(models) = models else {
        compositor.render_into(&scene(size, background, items), layer)?;
        return Ok(false);
    };
    let live_size = [canvas.width() as f32, canvas.height() as f32];
    let mut poses = Vec::new();
    let mut own_layers = Vec::new();
    for shown in &pass.layers {
        if !shown.boxed.is_some_and(|boxed| boxed.model) {
            continue;
        }
        let Some(model) = shown
            .image
            .boxed_item()
            .and_then(|(_, item)| models.sharing(item))
        else {
            continue;
        };
        let Some(model_shown) = shot
            .frames
            .get(&model.source)
            .and_then(|frame| frame.model.as_ref())
        else {
            continue;
        };
        let Some(posed) = layer_pose(
            shown,
            (cache, chains),
            shot,
            (at, live_size),
            (live, None),
            Some(camera),
        ) else {
            continue;
        };
        let Placement::Layer(geometry) = posed.placement else {
            continue;
        };
        if let Some(image) = cache.get(&shown.image) {
            own_layers.push(image);
        }
        // A camera sees a nested 3D scene with pixels of its own on them:
        // its models are posed where they are in its space.
        let geometry = if size == canvas || shot.lens(&pass.scene).is_some() {
            geometry
        } else {
            let sx = size.width() as f32 / canvas.width() as f32;
            let sy = size.height() as f32 / canvas.height() as f32;
            scaled_geometry(geometry, [sx, sy], (sx + sy) / 2.0)
        };
        poses.push(SharedPose {
            source: &model.source,
            shown: model_shown,
            geometry,
            opacity: posed.opacity,
            blend: posed.blend,
            owner: &model.owner,
        });
    }
    if poses.is_empty() {
        compositor.render_into(&scene(size, background, items), layer)?;
        return Ok(false);
    }
    items.retain(|item| {
        !own_layers
            .iter()
            .any(|image| std::ptr::eq(item.image, *image))
    });
    let split = items
        .iter()
        .position(|item| item.camera.is_some())
        .unwrap_or(items.len());
    // The model shader writes linear light. An sRGB pass decodes its target at the end,
    // so a pass drawn before the models and one drawn after them would decode the models'
    // linear texels as if they were still encoded and darken the scene under a bloom.
    // This draw stays in linear light. The caller composites the layer in its own space.
    let encoded = compositor.blending() == Blending::Srgb;
    if encoded {
        compositor.set_blending(Blending::Linear);
    }
    let restore = |compositor: &mut Compositor| {
        if encoded {
            compositor.set_blending(Blending::Srgb);
        }
    };
    // A sky backdrop alone under the models, over nothing, is drawn by the shared pass
    // itself where no opaque model covers it (#1989), rather than composited into the
    // layer first and copied into the pass's samples.
    let seen = shot.seen_size(&pass.scene).unwrap_or(canvas);
    let sky: Vec<&jstream_render::Image> = sky_layers(&pass.scene, (cache, chains), seen)
        .into_iter()
        .filter(|image| (image.width(), image.height()) == (layer.width(), layer.height()))
        .collect();
    let in_pass_sky = !sky.is_empty()
        && !has_depth_of_field(camera)
        && background.a == 0.0
        && split == sky.len()
        && items[..split].iter().zip(&sky).all(|(item, image)| {
            std::ptr::eq(item.image, *image)
                && item.opacity == OPAQUE
                && item.blend == BlendMode::Normal
                && item.placement == Placement::Legacy(LegacyTransform::IDENTITY)
        });
    if !in_pass_sky
        && let Err(err) = compositor.render_into(&scene(size, background, &items[..split]), layer)
    {
        restore(compositor);
        return Err(err);
    }
    let lit = poses
        .iter()
        .any(|pose| pose.shown.lighting == Lighting::Scene);
    let receives = poses.iter().any(|pose| pose.shown.receives_shadows);
    let lights = chains.lights.clone();
    let environment = if lit {
        scene_sky((shot, cache), chains, &pass.scene, at, live)
    } else {
        None
    };
    let maps = if receives {
        shadow_maps(cache, chains, &pass.scene)
    } else {
        Vec::new()
    };
    let mut drives: Vec<frame::Drives<'_>> = frame::lend(chains.scratch.drives.take());
    let mut pictures: Vec<frame::Pictures<'_>> = frame::lend(chains.scratch.pictures.take());
    let mut probes: Vec<Option<jstream_render::ProbeLookup<'_>>> =
        frame::lend(chains.scratch.probes.take());
    for pose in &poses {
        drives.push(match shot.boxes.get(pose.owner) {
            Some(boxed) => model_drives((shot, chains), &boxed.item, at),
            None => Default::default(),
        });
        pictures.push(model_maps(shot, cache, pose.source, pose.shown));
        let probe = (pose.shown.lighting == Lighting::Scene && pose.shown.reflections)
            .then(|| {
                probes::lookup(
                    (cache, chains),
                    shot,
                    &pass.scene,
                    probes::centre_of(pose.geometry),
                    (at, live),
                )
            })
            .flatten();
        probes.push(probe);
    }
    let mut uploaded: Vec<Option<&jstream_render::GpuModel>> =
        frame::lend(chains.scratch.uploaded.take());
    uploaded.extend(poses.iter().map(|pose| chains.model(pose.source)));
    for (placed, model) in poses.iter().zip(&uploaded) {
        if let Some(model) = model {
            pose((compositor, &*chains), model, placed.shown);
        }
    }
    let mut drawn: (Vec<usize>, Vec<jstream_render::SharedModel<'_>>) = (
        frame::lend(chains.scratch.drawn.take()),
        frame::lend(chains.scratch.shared.take()),
    );
    drawn.extend(poses.iter().enumerate().filter_map(|(i, pose)| {
        let model = *uploaded.get(i)?;
        Some((
            i,
            jstream_render::SharedModel {
                reflects: pose.shown.lighting == Lighting::Scene && pose.shown.reflections,
                draw: jstream_render::ModelDraw {
                    model: model?,
                    geometry: pose.geometry,
                    camera: Some(camera),
                    lighting: pose.shown.lighting,
                    lights: (pose.shown.lighting == Lighting::Scene).then_some(lights.as_slice()),
                    shadows: if pose.shown.receives_shadows {
                        &maps
                    } else {
                        &[]
                    },
                    environment: environment
                        .as_ref()
                        .filter(|_| pose.shown.lighting == Lighting::Scene)
                        .copied(),
                    floor: None,
                    materials: &drives[i].0[..drives[i].1],
                    textures: &pictures[i].0,
                    reflection: pictures[i].1,
                    probe: probes[i],
                },
                opacity: pose.opacity,
                blend: pose.blend,
            },
        ))
    }));
    let (drawn_poses, shared) = drawn;
    #[cfg(test)]
    chains
        .scene_model_draws
        .set(chains.scene_model_draws.get() + shared.len() as u64);
    // A scene whose chain reads its surface buffer has the pass write it as it shades:
    // each opaque item that reflects the scene, whose
    // surface the buffer then holds without drawing it again. A pass drawn at more than
    // one sample doesn't: its models' surfaces are drawn after it, single
    // sampled, in one batch, which costs less than resolving three multisampled layers.
    let surface = (pass.surface && compositor.shared_pass_samples() <= 1)
        .then(|| {
            let [Some(a), Some(b), Some(c)] = surface_keys(&pass.scene).map(|key| cache.get(&key))
            else {
                return None;
            };
            (a.width(), a.height())
                .eq(&(layer.width(), layer.height()))
                .then_some([a, b, c])
        })
        .flatten();
    // The items whose surface that writes: drawn opaque, so their shading reaches it.
    let written: Vec<ItemId> = drawn_poses
        .iter()
        .zip(&shared)
        .filter(|(_, model)| model.reflects && !model.is_transparent())
        .filter_map(|(&i, _)| match poses.get(i).map(|pose| &pose.owner) {
            Some(ChainOwner::Item(_, item)) => Some(item.clone()),
            _ => None,
        })
        .collect();
    // Under depth of field the models are drawn apart from the sky, blurred once, and
    // placed flat over it before the cards.
    // The cards are drawn by the pass, between its transparent primitives, so a card
    // behind glass is under it; under depth of field they are placed
    // over the blurred models after it.
    let cards_in_pass = !has_depth_of_field(camera) && split < items.len();
    let drawn = if has_depth_of_field(camera) {
        compositor.draw_shared_models_focused(layer, &shared, surface, camera)
    } else if cards_in_pass {
        let sky: &[&jstream_render::Image] = if in_pass_sky { &sky } else { &[] };
        compositor
            .draw_shared_models_with_cards(
                layer,
                &shared,
                (surface, sky),
                &scene(size, background, &items[split..]),
            )
            .map(|()| None)
    } else {
        match surface {
            _ if in_pass_sky => {
                compositor.draw_shared_models_under_sky(layer, &shared, surface, &sky)
            }
            Some(targets) => {
                compositor.draw_shared_models_over_with_surface(layer, &shared, targets)
            }
            None => compositor.draw_shared_models_over(layer, &shared),
        }
        .map(|()| None)
    };
    let blurred = match drawn {
        Ok(blurred) => blurred,
        Err(err) => {
            restore(compositor);
            return Err(err);
        }
    };
    let over = match &blurred {
        Some(blurred) => {
            let mut over = Vec::with_capacity(items.len() - split + 1);
            over.push(Item {
                image: blurred,
                placement: Placement::IDENTITY,
                crop: Crop::default(),
                opacity: 1.0,
                blend: BlendMode::Normal,
                visible: true,
                camera: None,
                depth_run: 0,
                depth: None,
                occludes: false,
            });
            over.extend_from_slice(&items[split..]);
            over
        }
        None => Vec::new(),
    };
    let after = if blurred.is_some() {
        &over[..]
    } else {
        &items[split..]
    };
    if !cards_in_pass
        && !after.is_empty()
        && let Err(err) = compositor.render_over(&scene(size, background, after), layer)
    {
        restore(compositor);
        return Err(err);
    }
    restore(compositor);
    // Nothing borrows from them now: the next draw reuses their room.
    chains.scratch.shared.set(frame::lend(shared));
    chains.scratch.drawn.set(drawn_poses);
    chains.scratch.uploaded.set(frame::lend(uploaded));
    chains.scratch.probes.set(frame::lend(probes));
    chains.scratch.pictures.set(frame::lend(pictures));
    chains.scratch.drives.set(frame::lend(drives));
    if surface.is_some() {
        chains
            .shared_surface
            .entry(pass.scene.clone())
            .or_default()
            .extend(written);
    }
    // The cards' composite records only their own box. The models are in the layer
    // too, so a scene filter must read the whole picture, not a rectangle of one item.
    layer.mark_everywhere();
    Ok(true)
}

/// The size of the layer and depth image a model keeps while the shared pass draws it
/// instead: one texel. Its item still names the layer, so there is one, but
/// nothing draws it or reads more of it than that it is empty.
const STUB: [u32; 2] = [1, 1];

/// Whether `image` is such a stub, emptied and not written since.
fn is_stub(image: &jstream_render::Image) -> bool {
    [image.width(), image.height()] == STUB && image.content_is_empty()
}

/// Holds the layer `key` and the depth image of `owner`'s model, which the shared pass
/// draws instead, at [`STUB`]'s size, placed as `extent` with no window, and empties
/// them when they are not that already. A model that stops sharing has both made again
/// at its own size by its draw.
///
/// # Errors
/// What the compositor reports for making or emptying them.
fn stub_skipped_model(
    compositor: &mut Compositor,
    cache: &mut ResourceCache<GpuKey>,
    (key, owner): (&GpuKey, &ChainOwner),
    extent: Option<FrameSize>,
) -> Result<(), RenderError> {
    let ChainOwner::Item(scene_id, item_id) = owner else {
        return Ok(());
    };
    let depth_key = GpuKey::ModelDepth(scene_id.clone(), item_id.clone());
    let held = [key, &depth_key]
        .iter()
        .all(|key| cache.get(key).is_some_and(is_stub));
    cache.layer(compositor, key, STUB[0], STUB[1])?;
    cache.depth_layer(compositor, &depth_key, STUB[0], STUB[1])?;
    for key in [key, &depth_key] {
        if let Some(extent) = extent {
            cache.set_extent(key, extent);
        }
        cache.set_window(key, None);
    }
    if held {
        return Ok(());
    }
    clear_skipped_model(compositor, cache, key, scene_id, owner)
}

/// Empties the layer and depth image of a model the shared pass draws instead. Their
/// texels are transparent, and the layer names an empty content box, so a composite
/// trims it away.
fn clear_skipped_model(
    compositor: &mut Compositor,
    cache: &mut ResourceCache<GpuKey>,
    key: &GpuKey,
    scene_id: &SceneId,
    owner: &ChainOwner,
) -> Result<(), RenderError> {
    let blank = |image: &jstream_render::Image| {
        image.mark_everywhere();
        FrameSize::new(image.width(), image.height())
            .ok()
            .map(|canvas| jstream_render::Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &[],
            })
    };
    if let Some(layer) = cache.get(key)
        && let Some(scene) = blank(layer)
    {
        compositor.render_into(&scene, layer)?;
        // An empty scene that the layer already holds is left as it is, and the
        // `mark_everywhere` above would then leave the layer covering the whole frame.
        // An empty box is what a composite trims away.
        layer.mark_undrawn();
    }
    let ChainOwner::Item(_, item_id) = owner else {
        return Ok(());
    };
    let depth_key = GpuKey::ModelDepth(scene_id.clone(), item_id.clone());
    if let Some(depth) = cache.get(&depth_key)
        && let Some(scene) = blank(depth)
    {
        compositor.render_view_depth(&scene, depth)?;
    }
    Ok(())
}

/// The steps a model's layer that holds a part of the canvas is sized in, each side:
/// few sizes, so the layers of several models, and one model's as it moves,
/// share their multisampled targets and are rarely made again.
const WINDOW_STEPS: [u32; 12] = [64, 96, 128, 192, 256, 384, 512, 768, 1024, 1536, 2048, 3072];

/// The part of a canvas of `canvas` a model's layer holds, for a model that can draw
/// into `seen` (`[x, y, width, height]` in canvas pixels), and its size: each side the
/// least of [`WINDOW_STEPS`] that holds it, within the canvas, placed over it and kept
/// inside the canvas. `None` where that is half the canvas or more: the
/// layer then holds all of it.
fn model_window(seen: [u32; 4], canvas: (u32, u32)) -> Option<(jstream_render::Window, [u32; 2])> {
    let step = |side: u32, whole: u32| {
        WINDOW_STEPS
            .into_iter()
            .find(|step| *step >= side)
            .unwrap_or(whole)
            .min(whole)
            .max(1)
    };
    let size = [step(seen[2], canvas.0), step(seen[3], canvas.1)];
    if u64::from(size[0]) * u64::from(size[1]) * 2 >= u64::from(canvas.0) * u64::from(canvas.1) {
        return None;
    }
    let window = jstream_render::Window {
        x: seen[0].min(canvas.0 - size[0]),
        y: seen[1].min(canvas.1 - size[1]),
        canvas,
    };
    Some((window, size))
}

/// `percent` of `size` each way, rounded up, at least a pixel: the pixels a model's layer
/// of `size` canvas pixels is drawn with.
fn percent_of(size: [u32; 2], percent: u32) -> [u32; 2] {
    if percent >= 100 {
        return size;
    }
    let percent = u64::from(percent.max(1));
    size.map(|px| (u64::from(px) * percent).div_ceil(100).max(1) as u32)
}

/// Draws the 3D model item `boxed` shows into its layer `key`,
/// which may hold only the part of the canvas the model covers: posed by its geometry with its live values and motion applied, seen
/// through its scene's camera as it moves this frame, and lit as its source says. The
/// model is uploaded once per version and kept ([`Chains::model`]). One that isn't
/// there this frame, or can't be uploaded, fails its item, which then draws nothing.
///
/// # Errors
/// What the compositor reports for drawing into the layer.
fn draw_model(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, at): (&Shot, MediaTime),
    (owner, key): (&ChainOwner, &GpuKey),
    boxed: &ItemBox,
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    let ChainOwner::Item(scene_id, item_id) = owner else {
        return Ok(());
    };
    // Until the model is drawn below, its layer and depth hold all of the canvas: one
    // that fails or is skipped this frame keeps no window from a frame it drew in, so
    // the cache says what the layer holds (#1847).
    cache.set_window(key, None);
    cache.set_window(&GpuKey::ModelDepth(scene_id.clone(), item_id.clone()), None);
    let shown = match &boxed.source {
        SourceRef::Frame(id) => shot
            .frames
            .get(id)
            .and_then(|frame| frame.model.as_ref())
            .map(|shown| (id, shown)),
        _ => None,
    };
    let (Some((source, shown)), Some((geometry, tracked))) = (
        shown,
        model_pose(shot, (owner, boxed), at, chains, (live, captures)),
    ) else {
        chains.fail(owner);
        return Ok(());
    };
    // A model a transition's track draws is posed where the track is and seen through
    // that track's camera, which a Move moves, so both sides of a glide draw it the same.
    // A transition's track composites this layer, so it is drawn even when the scene
    // pass draws the model into the shared depth instead.
    let camera = tracked.or_else(|| {
        moved_camera(
            live.camera_of(scene_id, boxed.camera.as_ref()),
            boxed.camera.as_ref(),
            (shot, at, shot.shown_at(&boxed.item)),
            (live, captures),
            chains,
        )
    });
    if let Err(error) = chains.upload_model(compositor, source, &shown.model) {
        chains.fail_box(owner, &error);
        return Ok(());
    }
    if let Some(model) = chains.model(source) {
        pose((compositor, &*chains), model, shown);
    }
    // A model a track draws is not one the pass draws (`SceneModels::sharing`), so
    // it keeps its layer here as the pass leaves it out (#1885).
    if tracked.is_none() && model_shares(shot, owner, camera) {
        // The shadow maps are drawn now, before a later chain replaces the pictures
        // they read, as a model that keeps its layer does. The shared pass shades
        // with these maps and does not draw them again.
        if shown.lighting == Lighting::Scene {
            let view = camera.and_then(|camera| camera.view(shot.seen_canvas(scene_id)).ok());
            let (lights, shadowed) = light_scene(
                compositor,
                (&mut *cache, &mut *chains),
                (shot, at),
                scene_id,
                (view.as_ref(), shown.receives_shadows),
                (live, captures),
            );
            chains.lights = lights;
            chains.shadowed = shadowed;
        }
        // The pass draws this model. Nothing draws its private layer or depth, so
        // they are held at one texel each, not the canvas's size. They are cleared: a
        // composite that still samples the layer, or a copy of the depth, must read
        // transparent texels. An undefined rectangle there is what a scene bloom
        // shows over the ship on a device that does not zero new images. A window
        // from a frame when the model was alone would place that rectangle, which is
        // why the window was cleared above.
        stub_skipped_model(compositor, cache, (key, owner), boxed.boxed.extent())?;
        return Ok(());
    }
    // Only a model drawn into a layer of its own is drawn at `model_percent`: the
    // shared pass draws at the scene's size, so a model it draws gives the render
    // thread nothing to gain by lowering it.
    chains.model_drawn = true;
    // A `scene`-lit model in a 3D scene is lit by the scene's lights;
    // in a 2D scene it is studio-lit. A nested 3D scene with pixels of its
    // own is seen on them, as its model's layer has them.
    let view = camera.and_then(|camera| camera.view(shot.seen_canvas(scene_id)).ok());
    let lit = shown.lighting == Lighting::Scene && view.is_some();
    let (lights, shadowed) = light_scene(
        compositor,
        (&mut *cache, &mut *chains),
        (shot, at),
        scene_id,
        (view.as_ref().filter(|_| lit), shown.receives_shadows),
        (live, captures),
    );
    // A model that reflects its scene, in a scene whose chain reads a surface buffer,
    // draws its surface with its layer.
    let surfaces = matches!(owner, ChainOwner::Item(scene, _)
        if camera.is_some()
            && lit
            && shown.reflections
            && shot
                .chains
                .get(&ChainOwner::Scene(scene.clone()))
                .is_some_and(Chain::reads_surface));
    // Its layer holds only the part of the canvas the model can draw into, when that is
    // known and nothing reads the layer as the whole canvas: the program
    // stage's and the preview's, with no filters over it, no surface buffer and no
    // depth of field.
    let window = (cache.draws_small()
        && !surfaces
        && shot.shown_chain(owner).is_none()
        && !shot.chains.contains_key(owner)
        && !view.as_ref().is_some_and(|view| view.focus().is_some()))
    .then(|| chains.model(source))
    .flatten()
    .and_then(|model| {
        let seen = shot.seen_canvas(scene_id);
        let canvas = (seen.width, seen.height);
        model_window(model.seen_box(geometry, camera, canvas)?, canvas)
    });
    let ([width, height], extent) = match window {
        Some((_, extent)) => (
            percent_of(extent, chains.model_percent.get()),
            FrameSize::new(extent[0], extent[1]).ok(),
        ),
        None => (
            boxed.boxed.pixels(chains.model_percent.get()),
            boxed.boxed.extent(),
        ),
    };
    let window = window.map(|(window, _)| window);
    cache.layer(compositor, key, width, height)?;
    // Its layer stands for the canvas, or the part of it it holds, however many pixels
    // it has.
    if let Some(extent) = extent {
        cache.set_extent(key, extent);
    }
    cache.set_window(key, window);
    // In a 3D scene the model's depth is drawn too, for the items after it to test
    // against: before its filters run, so a blur doesn't move it.
    let depth_key = match (owner, camera) {
        (ChainOwner::Item(scene, item), Some(_)) => {
            let key = GpuKey::ModelDepth(scene.clone(), item.clone());
            cache.depth_layer(compositor, &key, width, height)?;
            if let Some(extent) = extent {
                cache.set_extent(&key, extent);
            }
            cache.set_window(&key, window);
            Some(key)
        }
        _ => None,
    };
    // A model that reflects its scene, in a scene whose chain reads a surface buffer,
    // draws its surface with its layer, so the buffer merges it
    // rather than drawing it again. One that doesn't reflect writes no surface: where it
    // is in front, the pass finds the view depth nearer than the surface and leaves it.
    let surface_keys = match owner {
        ChainOwner::Item(scene, item) if depth_key.is_some() && surfaces => {
            let keys = model_surface_keys(scene, item);
            let [width, height] = boxed.boxed.pixels(chains.model_percent.get());
            for (n, key) in keys.iter().enumerate() {
                cache.surface_layer(compositor, key, (width, height), n)?;
                if let Some(extent) = boxed.boxed.extent() {
                    cache.set_extent(key, extent);
                }
            }
            Some(keys)
        }
        _ => None,
    };
    let maps = if lit && shown.receives_shadows {
        shadow_maps(&*cache, chains, scene_id)
    } else {
        Vec::new()
    };
    let environment = if lit {
        scene_sky((shot, &*cache), chains, scene_id, at, live)
    } else {
        None
    };
    // Its materials as its item's modifiers drive them.
    let (drives, driving) = model_drives((shot, &*chains), &boxed.item, at);
    let (textures, reflection) = model_maps(shot, &*cache, source, shown);
    // What the scene's probes saw, inside one, unless it opts out.
    let probe = (lit && shown.reflections)
        .then(|| {
            probes::lookup(
                (&*cache, &*chains),
                shot,
                scene_id,
                probes::centre_of(geometry),
                (at, live),
            )
        })
        .flatten();
    let mut surfaced = false;
    let drawn = match (chains.model(source), cache.get(key)) {
        (Some(model), Some(layer)) => {
            let draw = jstream_render::ModelDraw {
                model,
                geometry,
                camera,
                lighting: shown.lighting,
                lights: lit.then_some(lights.as_slice()),
                shadows: &maps,
                environment,
                floor: None,
                materials: &drives[..driving],
                textures: &textures,
                reflection,
                probe,
            };
            let surface = surface_keys.as_ref().and_then(|keys| {
                let [Some(normal), Some(brdf), Some(reflected)] =
                    keys.each_ref().map(|key| cache.get(key))
                else {
                    return None;
                };
                Some([normal, brdf, reflected])
            });
            surfaced = surface.is_some();
            // Its view depth comes from the depth its layer's pass tests, so the model is
            // drawn once for both, and timed as the model's part.
            let depth = depth_key.as_ref().and_then(|key| cache.get(key));
            // Seen through its scene's camera, it is drawn behind the scene's other
            // models, so its layer holds only what is in front of them. One a
            // track draws is seen through the track's camera, not the scene's, and
            // drawn behind the other models tracks show through that camera.
            let nearer = match (camera, &depth, tracked) {
                (Some(camera), Some(_), None) => nearer_models(
                    compositor,
                    (&*cache, &*chains),
                    (shot, at),
                    (scene_id, item_id),
                    (live, camera),
                ),
                (Some(camera), Some(_), Some(_)) => nearer_tracked(
                    compositor,
                    &*chains,
                    (shot, at),
                    owner,
                    (live, captures, camera),
                ),
                _ => Vec::new(),
            };
            #[cfg(test)]
            chains
                .scene_model_draws
                .set(chains.scene_model_draws.get() + 1);
            profile::gpu_part(compositor, Some(profile::GpuPart::Model));
            let drawn = match (surface, depth) {
                (surface, Some(depth)) => {
                    compositor.draw_model_and_depth_behind(&draw, layer, (surface, depth), &nearer)
                }
                (Some(surface), None) => compositor.draw_model_with_surface(&draw, layer, surface),
                (None, None) => compositor.draw_model(&draw, layer),
            };
            profile::gpu_part(compositor, None);
            Some(drawn)
        }
        _ => None,
    };
    drop(maps);
    chains.lights = lights;
    chains.shadowed = shadowed;
    if let (true, Some(Ok(())), ChainOwner::Item(scene, item)) = (surfaced, &drawn, owner) {
        chains.surfaced.insert((scene.clone(), item.clone()));
    }
    match drawn {
        Some(result) => result,
        None => {
            chains.fail(owner);
            Ok(())
        }
    }
}

/// How `item`'s modifiers drive its model's materials at `at`,
/// worked out once a composition: every draw of the model reads the same.
fn model_drives<'s>(
    (shot, chains): (&'s Shot, &Chains),
    item: &ItemId,
    at: MediaTime,
) -> frame::Drives<'s> {
    let of = shot.source_drives(item);
    if of.is_empty() {
        return Default::default();
    }
    // The item's drives are its own, where the shot keeps them.
    let key = (of.as_ptr() as usize, at);
    if let Some(kept) = chains.frame.borrow_mut().drives(key, of) {
        return kept;
    }
    let drives = crate::sourced::materials(
        of,
        |m, own| shot.source_value(item, m, at, own),
        |m| shot.tint(item, m),
    );
    chains.frame.borrow_mut().keep_drives(key, of, &drives);
    drives
}

/// What model `source`, as `shown`, shows on its surfaces and reflects this frame:
/// the pictures its `texture` and `reflection` name, as the
/// chain phase drew them. A texture whose picture isn't there reads transparent; a
/// reflection whose picture isn't there leaves the environment it replaces.
fn model_maps<'c>(
    shot: &Shot,
    cache: &'c ResourceCache<GpuKey>,
    source: &SourceId,
    shown: &'c jstream_sources::ShownModel,
) -> (
    Vec<jstream_render::LiveTexture<'c>>,
    Option<&'c jstream_render::Image>,
) {
    let maps = shot.maps.get(source);
    let picture = |map: Option<&SourceRef>| map.and_then(|map| cache.get(&key(map, shot)));
    let textures = shown
        .textures
        .iter()
        .enumerate()
        .map(|(slot, texture)| jstream_render::LiveTexture {
            image: picture(maps.and_then(|maps| maps.textures.get(slot)?.as_ref())),
            on: texture.on.as_deref(),
            region: texture.region,
            map: texture.map,
        })
        .collect();
    let reflection = picture(maps.and_then(|maps| maps.reflection.as_ref()));
    (textures, reflection)
}

/// The lights of scene `scene_id` as `view` sees them, for a `scene`-lit model or a lit
/// card, with the slots of those that cast
/// shadows: taken from `chains`' kept buffers, to be handed back. With `receives`, the
/// scene's shadow maps are drawn by the first this run that needs them;
/// a map that can't be drawn leaves its light unshadowed. No `view` (a 2D
/// scene, or not lit by it) gives none.
fn light_scene(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, at): (&Shot, MediaTime),
    scene_id: &SceneId,
    (view, receives): (Option<&CameraView>, bool),
    (live, captures): (&LiveParams, &dyn Captures),
) -> (Vec<jstream_render::SceneLight>, Vec<(usize, f32)>) {
    let mut lights = std::mem::take(&mut chains.lights);
    let mut shadowed = std::mem::take(&mut chains.shadowed);
    lights.clear();
    shadowed.clear();
    let Some(view) = view else {
        return (lights, shadowed);
    };
    scene_lights(
        (shot, &*chains),
        scene_id,
        (at, view),
        live,
        (&mut lights, &mut shadowed),
    );
    if let Some(light) = arrival_light((shot, &*cache, &*chains), scene_id, at, live) {
        lights.push(light);
    }
    let shading = lights
        .iter()
        .filter(|light| light.kind != jstream_render::LightKind::Ambient)
        .count();
    if shading > jstream_render::MAX_SCENE_LIGHTS
        && !chains.lights_warned.contains(scene_id)
        && chains.lights_warned.insert(scene_id.clone())
    {
        tracing::warn!(
            scene = %scene_id,
            lights = shading,
            max = jstream_render::MAX_SCENE_LIGHTS,
            "scene has more lights than a model is lit by; the first ones in stacking order light it"
        );
    }
    if receives && !shadowed.is_empty() && chains.shadows_of(scene_id).is_none() {
        // The first model drawn draws the maps of every model that casts, so the
        // models drawn after it this frame are made ready for that first.
        ready_casting_models(compositor, &mut *chains, shot, scene_id);
        profile::gpu_part(compositor, Some(profile::GpuPart::ShadowMaps));
        let maps = draw_shadows(
            compositor,
            (&mut *cache, &mut *chains),
            (shot, at),
            scene_id,
            (&lights, &shadowed),
            (live, captures),
        )
        .unwrap_or_else(|error| {
            tracing::debug!(scene = %scene_id, %error, "shadow maps not drawn this frame");
            Vec::new()
        });
        profile::gpu_part(compositor, None);
        chains.drew_shadows(scene_id, maps);
    }
    (lights, shadowed)
}

/// Makes ready, for the shadow maps the first model drawn in scene `scene_id` draws
/// this frame, every model the scene's pass shows: its upload
/// ([`Chains::upload_model`]), which [`depth_models`] draws. Its pose doesn't need its
/// layer ([`layer_pose`]), so a model whose layer is its effects' output, made only
/// when its chain runs, casts too (#1674). Without this a model drawn later in the
/// frame, or not drawn before, casts no shadow in that frame: the first frame of a scene
/// with two models would be lit as if only the first one drawn were there. An upload
/// that fails or is still coming leaves its model out, as its own draw reports. The
/// upload is marked used this frame, which keeps nothing alive that wouldn't be: the
/// model is in this frame's pass, so its own draw uses it too.
fn ready_casting_models(
    compositor: &mut Compositor,
    chains: &mut Chains,
    shot: &Shot,
    scene_id: &SceneId,
) {
    let Some(pass) = scene_pass(shot, scene_id) else {
        return;
    };
    for layer in &pass.layers {
        if !layer.boxed.is_some_and(|boxed| boxed.model) {
            continue;
        }
        // A model's layer, or its effects' output over it: either is posed as the model.
        let Some((scene, item)) = layer.image.boxed_item() else {
            continue;
        };
        let Some(boxed) = shot
            .boxes
            .get(&ChainOwner::Item(scene.clone(), item.clone()))
        else {
            continue;
        };
        let SourceRef::Frame(source) = &boxed.source else {
            continue;
        };
        let Some(shown) = shot
            .frames
            .get(source)
            .and_then(|frame| frame.model.as_ref())
        else {
            continue;
        };
        // A failed upload is logged where the model's own draw reports it.
        let _ = chains.upload_model(compositor, source, &shown.model);
    }
}

/// The shadow maps drawn for scene `scene_id` this run, as a receiver reads them.
fn shadow_maps<'c>(
    cache: &'c ResourceCache<GpuKey>,
    chains: &Chains,
    scene_id: &SceneId,
) -> Vec<jstream_render::ShadowMap<'c>> {
    chains
        .shadows_of(scene_id)
        .unwrap_or_default()
        .iter()
        .filter_map(|drawn| {
            Some(jstream_render::ShadowMap {
                light: drawn.light,
                image: cache.get(&drawn.key)?,
                camera: drawn.camera,
                softness: drawn.softness,
            })
        })
        .collect()
}

/// Scene `scene_id`'s sky: its first environment light, any after
/// it logged once.
fn scene_sky<'c>(
    (shot, cache): (&Shot, &'c ResourceCache<GpuKey>),
    chains: &mut Chains,
    scene_id: &SceneId,
    at: MediaTime,
    live: &LiveParams,
) -> Option<jstream_render::Environment<'c>> {
    let (environment, skies) = scene_environment((shot, cache, chains), scene_id, at, live);
    if skies > 1
        && !chains.environments_warned.contains(scene_id)
        && chains.environments_warned.insert(scene_id.clone())
    {
        tracing::warn!(
            scene = %scene_id,
            environments = skies,
            "scene has more than one environment light; the first in stacking order lights it"
        );
    }
    environment
}

/// Records `item` of scene `id` in `out`'s lights when what it shows, `source`, is a
/// `light` source's frame, once per item however often the scene is planned.
fn note_light(
    out: &mut Shot,
    id: &SceneId,
    item: &GraphItem,
    through: Option<&Through>,
    source: &SourceRef,
    groups: &Groups,
) {
    let SourceRef::Frame(source) = source else {
        return;
    };
    let Some(frame) = out.frames.get(source) else {
        return;
    };
    // A reflection probe is noted as a light is.
    let light = match (&frame.light, &frame.probe) {
        (Some(_), _) => true,
        (None, Some(_)) => false,
        (None, None) => return,
    };
    let noted = if light { &out.lights } else { &out.probes };
    if noted
        .get(id)
        .is_some_and(|lights| lights.iter().any(|lit| &lit.item == item.id()))
    {
        return;
    }
    if light && let Some(drives) = crate::sourced::of(item) {
        out.sourced.insert(item.id().clone(), drives);
    }
    let noted = if light {
        &mut out.lights
    } else {
        &mut out.probes
    };
    let lights = noted.entry(id.clone()).or_default();
    lights.push(Lit {
        item: item.id().clone(),
        through: through.cloned(),
        source: source.clone(),
        placement: placement(item.placement()),
        crop: crop(item.crop()),
        opacity: item.opacity().get(),
        motion: TrackMotion::same(item.id().clone(), motion::of(item)),
        groups: groups.clone(),
    });
}

/// Draws scene `scene_id`'s shadow maps for this run: for each of
/// the first [`jstream_render::MAX_SHADOW_MAPS`] of `shadowed` (indices into `lights`),
/// the view depth of the scene's cards and casting models seen from the light, into
/// its [`GpuKey::ShadowMap`]. A spot light looks along its aim through its cone; a
/// directional light from far along its aim, with a narrow view fitted to the casters'
/// bounds, which stands in for an orthographic one. More shadowed lights are logged
/// once. Returns the maps drawn; none for a scene no pass draws or a 2D one.
///
/// # Errors
/// What the compositor reports for making or drawing into a map.
fn draw_shadows(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, at): (&Shot, MediaTime),
    scene_id: &SceneId,
    (lights, shadowed): (&[jstream_render::SceneLight], &[(usize, f32)]),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<Vec<DrawnShadow>, RenderError> {
    let max = jstream_render::MAX_SHADOW_MAPS;
    if shadowed.len() > max
        && !chains.shadows_warned.contains(scene_id)
        && chains.shadows_warned.insert(scene_id.clone())
    {
        tracing::warn!(
            scene = %scene_id,
            lights = shadowed.len(),
            max,
            "scene has more lights that cast shadows than are drawn; the first ones in stacking order cast them"
        );
    }
    let Some(pass) = scene_pass(shot, scene_id) else {
        return Ok(Vec::new());
    };
    let canvas = shot.canvas()?;
    let side = jstream_render::SHADOW_MAP_PX;
    // A lone shadowed directional light takes the spare map for the part of the scene
    // near the camera.
    let near = matches!(shadowed, [(light, _)] if lights
        .get(*light)
        .is_some_and(|light| light.kind == jstream_render::LightKind::Directional));
    let keys: Vec<GpuKey> = (0..(shadowed.len() + usize::from(near)).min(max))
        .map(|slot| GpuKey::ShadowMap(scene_id.clone(), slot as u8))
        .collect();
    for key in &keys {
        cache.depth_layer(compositor, key, side, side)?;
    }
    let mut items = Vec::new();
    let Some(camera) = fill_items(
        &mut items,
        (&*cache, &*chains),
        (shot, pass),
        (at, canvas),
        (live, captures),
    ) else {
        return Ok(Vec::new());
    };
    // A card that only adds light blocks none.
    items.retain(casts_shadow);
    // What the maps would be drawn of. A map kept from an earlier frame that was drawn
    // of the same things through the same light, and not written since, is left alone.
    let casters = casters_of(
        &items,
        (&*cache, &*chains),
        (shot, pass),
        (at, canvas, camera),
        live,
    );
    let bounds = caster_bounds(&items, &casters);
    let kept = chains
        .shadow_maps
        .remove(scene_id)
        .filter(|kept| kept.casters == casters);
    let mut maps = Vec::with_capacity(keys.len());
    let map_canvas = FrameSize::new(side, side).map_err(|_| RenderError::Invalid {
        what: "shadow map",
        detail: "a shadow map has no pixels".into(),
    })?;
    let mut drawn = Vec::with_capacity(keys.len());
    let mut cast = Vec::with_capacity(items.len());
    // Each map's light, softness and view: the near map first, so a receiver it covers
    // reads it before the light's map of the whole scene.
    let mut views: Vec<(usize, f32, SceneCamera)> = shadowed
        .iter()
        .take(max)
        .filter_map(|&(light, softness)| {
            let from = lights
                .get(light)
                .and_then(|light| light_camera(light, bounds))?;
            Some((light, softness, from))
        })
        .collect();
    if near && let [(light, softness, _)] = views[..] {
        let fitted = lights.get(light).and_then(|scene_light| {
            near_light_camera(
                scene_light,
                bounds,
                (camera, shot.seen_canvas(scene_id)),
                softness,
            )
        });
        if let Some((from, near_softness)) = fitted {
            views.insert(0, (light, near_softness, from));
        }
    }
    for (key, (light, softness, from)) in keys.iter().zip(views) {
        let Some(target) = cache.get(key) else {
            continue;
        };
        let holds = kept.as_ref().is_some_and(|kept| {
            kept.maps
                .iter()
                .any(|(of, through, held)| of == key && *through == from && held.still(target))
        });
        if !holds {
            cast.clear();
            cast.extend(items.iter().map(|item| Item {
                camera: item.camera.map(|_| from),
                depth: None,
                ..*item
            }));
            let seen = scene(map_canvas, Color::TRANSPARENT, &cast);
            draw_view_depth(
                compositor,
                (&*cache, &*chains),
                (shot, pass, &seen),
                key,
                (at, canvas, camera),
                (live, Some((from, true, None)), false),
            )?;
            #[cfg(test)]
            {
                chains.shadow_draws.set(chains.shadow_draws.get() + 1);
            }
        }
        maps.push((key.clone(), from, target.seen()));
        drawn.push(DrawnShadow {
            light,
            key: key.clone(),
            camera: from,
            softness,
        });
    }
    drop(items);
    chains
        .shadow_maps
        .insert(scene_id.clone(), KeptShadows { casters, maps });
    Ok(drawn)
}

/// A model item a pass shows, to draw again through another camera: for the floor's
/// reflection and a reflection probe's capture.
struct PassModel<'s> {
    /// The layer the pass places for it.
    layer: &'s GpuKey,
    scene: &'s SceneId,
    item: &'s ItemId,
    model: &'s jstream_render::GpuModel,
    shown: &'s jstream_sources::ShownModel,
    /// Where it is placed in the scene now.
    geometry: ItemGeometry,
    /// Its item's opacity and blend now.
    opacity: f32,
    blend: BlendMode,
    /// The source that shows it.
    source: &'s SourceId,
}

/// The models `pass` shows, placed as `camera` sees them now on a canvas of `size`.
fn pass_models<'s>(
    (cache, chains): (&ResourceCache<GpuKey>, &'s Chains),
    shot: &'s Shot,
    pass: &'s Pass,
    (at, size): (MediaTime, [f32; 2]),
    live: &LiveParams,
    camera: SceneCamera,
) -> Vec<PassModel<'s>> {
    let mut models = Vec::new();
    for layer in &pass.layers {
        if !layer.boxed.is_some_and(|boxed| boxed.model) {
            continue;
        }
        let Some((scene_id, item_id)) = layer.image.boxed_item() else {
            continue;
        };
        // Placed as its layer would be, whether or not that layer is there: a model the
        // scene pass draws with others has none.
        let extent = cache.get(&layer.image).map(jstream_render::Image::extent);
        let Some((geometry, opacity, blend)) = layer_pose(
            layer,
            (cache, chains),
            shot,
            (at, size),
            (live, extent),
            Some(camera),
        )
        .and_then(|posed| match posed.placement {
            Placement::Layer(geometry) => Some((geometry, posed.opacity, posed.blend)),
            _ => None,
        }) else {
            continue;
        };
        let Some((model, shown, source)) =
            shot.box_of(scene_id, item_id)
                .and_then(|boxed| match &boxed.source {
                    SourceRef::Frame(source) => Some((
                        chains.model(source)?,
                        shot.frames.get(source)?.model.as_ref()?,
                        source,
                    )),
                    _ => None,
                })
        else {
            continue;
        };
        models.push(PassModel {
            layer: &layer.image,
            scene: scene_id,
            item: item_id,
            model,
            shown,
            geometry,
            opacity,
            blend,
            source,
        });
    }
    models
}

/// Draws `pass`'s scene through `camera` mirrored in the floor `mirror.floor`
/// into its [`GpuKey::Reflection`], with that picture's view depth in its
/// [`GpuKey::ReflectionDepth`]: its cards with their cameras mirrored, and each model it
/// shows drawn again through the mirrored camera into its [`GpuKey::ReflectedModel`],
/// lit as it is but unshadowed, in place of its layer. An item without a camera isn't in
/// the scene's space and isn't mirrored. A filter's mirror (one with a `reach`) has its
/// models drawn single-sampled and only where the floor is, widened by the reach; a
/// glossy ground's whole, with the frame's anti-aliasing. Returns the two keys and the
/// floor, or `None` for a camera that can't be mirrored or seen.
///
/// # Errors
/// What the compositor reports for making or drawing into the layers.
fn draw_reflection(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &Chains),
    (shot, at): (&Shot, MediaTime),
    pass: &Pass,
    (mirror, camera): (FloorMirror, SceneCamera),
    lights: &[jstream_render::SceneLight],
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<Option<(GpuKey, GpuKey, f32)>, RenderError> {
    let FloorMirror {
        floor,
        divisor,
        reach,
    } = mirror;
    // A nested 3D scene with pixels of its own is mirrored on them.
    let seen = shot.seen_canvas(&pass.scene);
    let Some(mirrored) = mirrored_camera(camera, floor, seen) else {
        return Ok(None);
    };
    // No pixel can be on a floor the camera doesn't see, so the filter would read none of
    // the mirror: it isn't drawn, and the filter leaves the picture as it is.
    let Ok(view) = camera.view(seen) else {
        return Ok(None);
    };
    let size = (seen.width, seen.height);
    let Some(seen) = floor_region(&view, floor, size, FLOOR_MARGIN + reach.unwrap_or(0.0)) else {
        return Ok(None);
    };
    // A filter's mirror is read faded and blurred: its models are drawn single-sampled
    // and not smoothed after, as a probe's faces are, and only where the
    // filter reads them; the frame's settings are put back after. A ground's is read
    // sharp and keeps them.
    let samples = compositor.model_antialiasing();
    let post = compositor.model_post_antialiasing();
    let clip = compositor.set_model_clip(None);
    if reach.is_some() {
        compositor.set_model_antialiasing(1);
        compositor.set_model_post_antialiasing(jstream_render::PostAntialiasing::Off);
        let cx = f64::from(view.principal()[0]);
        compositor.set_model_clip(Some(mirror_clip(seen, cx, divisor)));
    }
    let drawn = draw_reflection_models(
        compositor,
        (cache, chains),
        (shot, at),
        pass,
        ((floor, divisor), camera, mirrored),
        lights,
        (live, captures),
    );
    compositor.set_model_antialiasing(samples);
    compositor.set_model_post_antialiasing(post);
    compositor.set_model_clip(clip);
    drawn
}

/// How far past the canvas, in pixels, a floor counts as seen: a pixel within the floor
/// filter's footprint of the plane (two pixels at its distance) is then counted.
const FLOOR_MARGIN: f32 = 4.0;

/// The part of a canvas of `size` the camera `view` sees the floor plane `y = floor`
/// in, widened by `margin` pixels each way: the box `[x0, y0, x1, y1]`, in canvas pixels,
/// around the pixels whose ray heads towards the plane, or `None` when none does. Those
/// rays are a half-plane of the canvas, bounded by the horizon line, so the box is that
/// of the canvas (widened) cut by it.
fn floor_region(
    view: &jstream_protocol::CameraView,
    floor: f32,
    size: (u32, u32),
    margin: f32,
) -> Option<[f64; 4]> {
    let margin = f64::from(margin);
    let (w, h) = (f64::from(size.0), f64::from(size.1));
    let corners = [
        (-margin, -margin),
        (w + margin, -margin),
        (w + margin, h + margin),
        (-margin, h + margin),
    ];
    let to_floor = f64::from(floor) - view.position()[1];
    if to_floor == 0.0 {
        return Some([-margin, -margin, w + margin, h + margin]);
    }
    let [right, down, forward] = view.axes();
    let focal = f64::from(view.focal_px());
    let [cx, cy] = view.principal().map(f64::from);
    // How far a ray through (x, y) heads towards the plane: above 0 where it reaches it.
    let towards = |(x, y): (f64, f64)| {
        (right[1] * (x - cx) / focal + down[1] * (y - cy) / focal + forward[1]) * to_floor
    };
    let mut inside: Vec<(f64, f64)> = Vec::with_capacity(5);
    for (i, &p) in corners.iter().enumerate() {
        let q = corners[(i + 1) % corners.len()];
        let (tp, tq) = (towards(p), towards(q));
        if tp > 0.0 {
            inside.push(p);
        }
        if (tp > 0.0) != (tq > 0.0) && tp != tq {
            let t = tp / (tp - tq);
            inside.push((p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t));
        }
    }
    if !corners.iter().any(|&p| towards(p) > 0.0) {
        return None;
    }
    let fold = |pick: fn(f64, f64) -> f64, of: fn(&(f64, f64)) -> f64, start: f64| {
        inside.iter().map(of).fold(start, pick)
    };
    Some([
        fold(f64::min, |p| p.0, f64::INFINITY),
        fold(f64::min, |p| p.1, f64::INFINITY),
        fold(f64::max, |p| p.0, f64::NEG_INFINITY),
        fold(f64::max, |p| p.1, f64::NEG_INFINITY),
    ])
}

/// The texels of a mirror drawn `divisor` times smaller than the canvas that the floor
/// filter reads for the pixels of the canvas box `seen`, `[x0, y0, x1, y1]`, for
/// [`Compositor::set_model_clip`]: the filter reads a pixel's mirror at `2 cx - x` on its
/// own row (`floor.wgsl`), so the box is turned about the principal point's `cx`. The
/// compositor cuts it to the mirror.
fn mirror_clip(seen: [f64; 4], cx: f64, divisor: u32) -> [u32; 4] {
    let seen = [2.0 * cx - seen[2], seen[1], 2.0 * cx - seen[0], seen[3]];
    let d = f64::from(divisor.max(1));
    // In range for a u32 once clamped; the compositor cuts it to the target.
    let texel = |v: f64, round: fn(f64) -> f64| round(v / d).clamp(0.0, f64::from(u32::MAX)) as u32;
    [
        texel(seen[0], f64::floor),
        texel(seen[1], f64::floor),
        texel(seen[2], f64::ceil),
        texel(seen[3], f64::ceil),
    ]
}

/// [`draw_reflection`] past its checks, with the models' anti-aliasing set for the
/// mirror. Every draw of the mirror belongs in here: [`draw_reflection`] sets one sample
/// and no post-process anti-aliasing around this call only for a blurred mirror,
/// so a mirror draw made outside it would take the frame's
/// settings.
fn draw_reflection_models(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &Chains),
    (shot, at): (&Shot, MediaTime),
    pass: &Pass,
    ((floor, divisor), camera, mirrored): ((f32, u32), SceneCamera, SceneCamera),
    lights: &[jstream_render::SceneLight],
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<Option<(GpuKey, GpuKey, f32)>, RenderError> {
    let canvas = shot.canvas()?;
    let size = [canvas.width() as f32, canvas.height() as f32];
    // A blurred mirror is drawn smaller. Seen through a camera, a
    // canvas smaller each way draws the same picture smaller: a camera's focal length
    // and centre follow the canvas. What is placed stays in the scene's own pixels. A
    // nested 3D scene's is its own pixels'.
    let divisor = divisor.max(1);
    let seen = shot.seen_size(&pass.scene)?;
    let Ok(drawn) = FrameSize::new(
        seen.width().div_ceil(divisor),
        seen.height().div_ceil(divisor),
    ) else {
        return Ok(None);
    };
    let (width, height) = (drawn.width(), drawn.height());
    let image_key = GpuKey::Reflection(pass.scene.clone());
    let depth_key = GpuKey::ReflectionDepth(pass.scene.clone());
    cache.layer(compositor, &image_key, width, height)?;
    cache.depth_layer(compositor, &depth_key, width, height)?;
    // Each model the pass shows, drawn through the mirrored camera, by the layer the
    // pass places for it.
    let mut models: Vec<(&GpuKey, GpuKey)> = Vec::new();
    // The models the scene pass draws together are drawn together in the mirror too, in
    // one mirrored pass with one depth, rather than into a layer each.
    let mut sharing: Vec<PassModel<'_>> = Vec::new();
    for shown in pass_models((&*cache, chains), shot, pass, (at, size), live, camera) {
        if model_layer_shares(shot, shown.layer, Some(camera)) {
            sharing.push(shown);
            continue;
        }
        pose((compositor, chains), shown.model, shown.shown);
        let (drives, driving) = model_drives((shot, chains), shown.item, at);
        let reflected = GpuKey::ReflectedModel(shown.scene.clone(), shown.item.clone());
        cache.layer(compositor, &reflected, width, height)?;
        let (textures, reflection) = model_maps(shot, &*cache, shown.source, shown.shown);
        let Some(target) = cache.get(&reflected) else {
            continue;
        };
        compositor.draw_model(
            &jstream_render::ModelDraw {
                model: shown.model,
                geometry: shown.geometry,
                camera: Some(mirrored),
                lighting: shown.shown.lighting,
                lights: (shown.shown.lighting == Lighting::Scene).then_some(lights),
                shadows: &[],
                environment: scene_environment((shot, &*cache, chains), &pass.scene, at, live).0,
                // Only what stands above the floor is reflected in it.
                floor: Some(floor),
                materials: &drives[..driving],
                textures: &textures,
                reflection,
                probe: None,
            },
            target,
        )?;
        models.push((shown.layer, reflected));
    }
    let mut items = Vec::new();
    if fill_items(
        &mut items,
        (&*cache, chains),
        (shot, pass),
        (at, canvas),
        (live, captures),
    )
    .is_none()
    {
        return Ok(None);
    }
    let mut mirror = Vec::with_capacity(items.len());
    for item in &items {
        let Some(_) = item.camera else {
            continue;
        };
        // A sharing model is in the mirror's shared pass, not its (empty) layer.
        if sharing.iter().any(|shown| {
            cache
                .get(shown.layer)
                .is_some_and(|image| image.texture() == item.image.texture())
        }) {
            continue;
        }
        // A card lying in the floor, or below it, would hide what stands on it from the
        // mirrored camera, which looks up at the floor from under it.
        if let Placement::Geometry(geometry) = item.placement
            && geometry
                .corners_in_scene()
                .iter()
                .all(|corner| corner[1] >= f64::from(floor) - 0.5)
        {
            continue;
        }
        let image = models
            .iter()
            .find(|(shown, _)| {
                cache
                    .get(shown)
                    .is_some_and(|image| image.texture() == item.image.texture())
            })
            .and_then(|(_, reflected)| cache.get(reflected))
            .unwrap_or(item.image);
        // The model's depth was drawn through the scene's camera, not the mirrored one.
        mirror.push(Item {
            image,
            camera: Some(mirrored),
            depth: None,
            ..*item
        });
    }
    let (Some(target), Some(_)) = (cache.get(&image_key), cache.get(&depth_key)) else {
        return Ok(None);
    };
    let seen = scene(drawn, Color::TRANSPARENT, &mirror);
    let folded = !sharing.is_empty();
    if folded {
        draw_mirrored_shared(
            compositor,
            (&*cache, chains),
            (shot, at),
            pass,
            &sharing,
            (mirrored, floor, lights),
            (live, &seen),
        )?;
    } else {
        compositor.render_into(&seen, target)?;
    }
    // The mirrored shared pass left its depth in the scene depth, cut at the floor as
    // the depth draws cut it, so its models aren't drawn again for the mirror's view
    // depth: it is folded in under the cards, as the scene's own is.
    draw_view_depth(
        compositor,
        (&*cache, chains),
        (shot, pass, &seen),
        &depth_key,
        (at, canvas, camera),
        (live, Some((mirrored, false, Some(floor))), folded),
    )?;
    if folded && let Some(depth) = cache.get(&depth_key) {
        compositor.blend_scene_depth(depth)?;
    }
    Ok(Some((image_key, depth_key, floor)))
}

/// Draws `shown`, the sharing models of `pass`, with their items' opacity and blend,
/// through the `mirrored` camera into the scene's
/// [`GpuKey::Reflection`] in one shared pass, cut at the floor and lit as
/// each is but unshadowed, as [`draw_reflection`] draws a model of its own. The pass
/// clears the picture, and the mirror's cards `seen` are composited over it, tested
/// against its depth. Like the scene's own shared pass it draws in linear light,
/// whatever the canvas blends in.
///
/// # Errors
/// What the compositor reports for the pass.
fn draw_mirrored_shared(
    compositor: &mut Compositor,
    (cache, chains): (&ResourceCache<GpuKey>, &Chains),
    (shot, at): (&Shot, MediaTime),
    pass: &Pass,
    shown: &[PassModel<'_>],
    (mirrored, floor, lights): (SceneCamera, f32, &[jstream_render::SceneLight]),
    (live, seen): (&LiveParams, &Scene<'_>),
) -> Result<(), RenderError> {
    let Some(target) = cache.get(&GpuKey::Reflection(pass.scene.clone())) else {
        return Ok(());
    };
    let environment = scene_environment((shot, cache, chains), &pass.scene, at, live).0;
    let mut drives: Vec<frame::Drives<'_>> = frame::lend(chains.scratch.drives.take());
    let mut pictures: Vec<frame::Pictures<'_>> = frame::lend(chains.scratch.pictures.take());
    for model in shown {
        pose((compositor, chains), model.model, model.shown);
        drives.push(model_drives((shot, chains), model.item, at));
        pictures.push(model_maps(shot, cache, model.source, model.shown));
    }
    let mut shared: Vec<jstream_render::SharedModel<'_>> =
        frame::lend(chains.scratch.shared.take());
    shared.extend(shown.iter().enumerate().map(|(i, model)| {
        let lit = model.shown.lighting == Lighting::Scene;
        jstream_render::SharedModel {
            draw: jstream_render::ModelDraw {
                model: model.model,
                geometry: model.geometry,
                camera: Some(mirrored),
                lighting: model.shown.lighting,
                lights: lit.then_some(lights),
                shadows: &[],
                environment,
                // Only what stands above the floor is reflected in it.
                floor: Some(floor),
                materials: &drives[i].0[..drives[i].1],
                textures: &pictures[i].0,
                reflection: pictures[i].1,
                probe: None,
            },
            opacity: model.opacity,
            blend: model.blend,
            reflects: false,
        }
    }));
    #[cfg(test)]
    chains
        .mirrored_model_draws
        .set(chains.mirrored_model_draws.get() + shared.len() as u64);
    let encoded = compositor.blending() == Blending::Srgb;
    if encoded {
        compositor.set_blending(Blending::Linear);
    }
    let drawn = compositor
        .draw_shared_models(target, &shared)
        .and_then(|()| compositor.render_over(seen, target));
    if encoded {
        compositor.set_blending(Blending::Srgb);
    }
    chains.scratch.shared.set(frame::lend(shared));
    chains.scratch.pictures.set(frame::lend(pictures));
    chains.scratch.drives.set(frame::lend(drives));
    drawn?;
    // The models can cover any texel, so a filter reads the whole picture.
    target.mark_everywhere();
    Ok(())
}

/// Draws what the running `transition`'s tracks show mirrored in the floor `floor` into
/// scene `scene`'s [`GpuKey::Reflection`], for its glossy ground, as [`draw_reflection`]
/// draws a scene pass's: while a transition runs its tracks composite the scene, which
/// then has no pass of its own. Each track seen through a camera is drawn through that
/// camera mirrored: a model's drawn again into its [`GpuKey::ReflectedModel`], lit as it
/// is but unshadowed, in place of its layer, and a card lying in the floor or below it
/// left out. Returns the picture's key, or `None` for a camera that can't be mirrored or
/// sees no floor.
///
/// # Errors
/// What the compositor reports for making or drawing into the layers.
fn draw_track_reflection(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &Chains),
    (shot, transition, scene_id): (&Shot, &Transitioning, &SceneId),
    (floor, camera): (f32, SceneCamera),
    lights: &[jstream_render::SceneLight],
    (at, canvas): (MediaTime, FrameSize),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<Option<GpuKey>, RenderError> {
    let (width, height) = (canvas.width(), canvas.height());
    let seen = Canvas { width, height };
    let Ok(view) = camera.view(seen) else {
        return Ok(None);
    };
    if mirrored_camera(camera, floor, seen).is_none()
        || floor_region(&view, floor, (width, height), FLOOR_MARGIN).is_none()
    {
        return Ok(None);
    }
    let image_key = GpuKey::Reflection(scene_id.clone());
    cache.layer(compositor, &image_key, width, height)?;
    let elapsed = transition::elapsed_ms(transition.start, at);
    let cameras = moving_cameras((shot, transition), chains, at, (live, captures));
    // Each model a track shows, drawn through its track's camera mirrored, by the
    // layer the track places.
    let mut models: Vec<(&GpuKey, GpuKey)> = Vec::new();
    for entry in &transition.tracks {
        let (key, track, seen_by, ..) = entry;
        if chains.failed(key) || !shot.is_model_box(key) {
            continue;
        }
        let Some((scene, item)) = key.boxed_item() else {
            continue;
        };
        let Some(mirrored) = transition
            .camera(&cameras, (key, track, *seen_by), elapsed)
            .and_then(|camera| mirrored_camera(camera, floor, seen))
        else {
            continue;
        };
        let Some(boxed) = shot.box_of(scene, item) else {
            continue;
        };
        let SourceRef::Frame(source) = &boxed.source else {
            continue;
        };
        let (Some(model), Some(shown), Some(geometry)) = (
            chains.model(source),
            shot.frames
                .get(source)
                .and_then(|frame| frame.model.as_ref()),
            tracked_model_geometry(shot, (entry, boxed), (elapsed, at), live),
        ) else {
            continue;
        };
        pose((compositor, chains), model, shown);
        let (drives, driving) = model_drives((shot, chains), item, at);
        let reflected = GpuKey::ReflectedModel(scene.clone(), item.clone());
        cache.layer(compositor, &reflected, width, height)?;
        let (textures, reflection) = model_maps(shot, &*cache, source, shown);
        let Some(target) = cache.get(&reflected) else {
            continue;
        };
        compositor.draw_model(
            &jstream_render::ModelDraw {
                model,
                geometry,
                camera: Some(mirrored),
                lighting: shown.lighting,
                lights: (shown.lighting == Lighting::Scene).then_some(lights),
                shadows: &[],
                environment: scene_environment((shot, &*cache, chains), scene, at, live).0,
                // Only what stands above the floor is reflected in it.
                floor: Some(floor),
                materials: &drives[..driving],
                textures: &textures,
                reflection,
                probe: None,
            },
            target,
        )?;
        models.push((key, reflected));
    }
    let cache = &*cache;
    let mut items = Vec::new();
    fill_tracks(
        &mut items,
        (cache, chains),
        (shot, transition),
        canvas,
        at,
        (live, captures),
    );
    let mut mirror = Vec::with_capacity(items.len());
    for item in &items {
        let Some(mirrored) = item
            .camera
            .and_then(|camera| mirrored_camera(camera, floor, seen))
        else {
            continue;
        };
        let image = match item.placement {
            // A model's layer stands in for the model drawn again mirrored, or for
            // nothing when it wasn't.
            Placement::Layer(_) => {
                let Some(image) = models
                    .iter()
                    .find(|(shown, _)| {
                        cache
                            .get(shown)
                            .is_some_and(|image| image.texture() == item.image.texture())
                    })
                    .and_then(|(_, reflected)| cache.get(reflected))
                else {
                    continue;
                };
                image
            }
            // A card lying in the floor, or below it, would hide what stands on it from
            // the mirrored camera, which looks up at the floor from under it.
            Placement::Geometry(geometry)
                if geometry
                    .corners_in_scene()
                    .iter()
                    .all(|corner| corner[1] >= f64::from(floor) - 0.5) =>
            {
                continue;
            }
            _ => item.image,
        };
        mirror.push(Item {
            image,
            camera: Some(mirrored),
            depth: None,
            ..*item
        });
    }
    let Some(target) = cache.get(&image_key) else {
        return Ok(None);
    };
    compositor.render_into(&scene(canvas, Color::TRANSPARENT, &mirror), target)?;
    Ok(Some(image_key))
}

/// `camera` mirrored in the floor `y = floor`, as a right-handed
/// camera: its position and target mirrored, rolled so its down axis is the mirrored
/// down. Its right axis is then the mirrored right reversed, so what it sees is the
/// reflection with x running the other way about the principal point. `None` for a
/// camera that can't be seen on `canvas` or a mirror out of range.
fn mirrored_camera(
    camera: SceneCamera,
    floor: f32,
    canvas: jstream_protocol::Canvas,
) -> Option<SceneCamera> {
    let flip = |v: jstream_protocol::Vec3| {
        Some(jstream_protocol::Vec3 {
            y: jstream_protocol::Finite32::new(2.0 * floor - v.y.get())?,
            ..v
        })
    };
    let level = SceneCamera {
        position: flip(camera.position)?,
        target: flip(camera.target)?,
        roll_deg: jstream_protocol::Finite32::ZERO,
        ..camera
    };
    let [_, down, _] = camera.view(canvas).ok()?.axes();
    let mirrored_down = [down[0], -down[1], down[2]];
    let [right0, down0, _] = level.view(canvas).ok()?.axes();
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let roll = dot(mirrored_down, right0)
        .atan2(dot(mirrored_down, down0))
        .to_degrees();
    Some(SceneCamera {
        roll_deg: jstream_protocol::Finite32::new(roll as f32)?,
        ..level
    })
}

/// The pass that composites scene `id` this frame: a chain's, the program's or a
/// mix's.
fn scene_pass<'s>(shot: &'s Shot, id: &SceneId) -> Option<&'s Pass> {
    shot.chain_steps
        .iter()
        .find_map(|step| match step {
            ChainStep::Pass(pass) if &pass.scene == id => Some(&**pass),
            _ => None,
        })
        .or_else(|| shot.drawn_passes().find(|pass| &pass.scene == id))
}

/// Whether `item` is drawn into a shadow map: a model's layer, or a card
/// whose blend can darken what is under it. A card with the `additive` or `screen` blend
/// only adds light, so it blocks none and casts no shadow.
fn casts_shadow(item: &Item<'_>) -> bool {
    matches!(item.placement, Placement::Layer(_))
        || !matches!(item.blend, BlendMode::Additive | BlendMode::Screen)
}

/// The sphere around what `items` and the models of `casters` place in the scene's
/// space, as a centre and radius: each box's centre at its depth, out to its corners and
/// as deep. A casting model counts whether or not its layer is there yet (#1674).
fn caster_bounds(items: &[Item<'_>], casters: &[Caster]) -> Option<([f64; 3], f64)> {
    let mut min = [f64::INFINITY; 3];
    let mut max = [f64::NEG_INFINITY; 3];
    let placed = items.iter().filter_map(|item| match item.placement {
        Placement::Geometry(g) | Placement::Layer(g) => Some(g),
        Placement::Legacy(_) => None,
    });
    let models = casters.iter().filter_map(|caster| match caster {
        Caster::Model { geometry, .. } => Some(*geometry),
        Caster::Card { .. } => None,
    });
    for g in placed.chain(models) {
        let reach = f64::from(g.size.width.get().hypot(g.size.height.get())) * 0.5;
        let centre = [g.center.x.get(), g.center.y.get(), g.depth_px.get()].map(f64::from);
        for axis in 0..3 {
            min[axis] = min[axis].min(centre[axis] - reach);
            max[axis] = max[axis].max(centre[axis] + reach);
        }
    }
    if !min.iter().chain(&max).all(|c| c.is_finite()) {
        return None;
    }
    let centre = [0, 1, 2].map(|axis| (min[axis] + max[axis]) * 0.5);
    let radius = (0..3)
        .map(|axis| (max[axis] - centre[axis]).powi(2))
        .sum::<f64>()
        .sqrt();
    Some((centre, radius.max(1.0)))
}

/// The view a shadowed `light` draws its map through: a spot
/// light's from where it is along its aim, through its cone and a little more; a
/// directional light's from far back along its aim at the casters' `bounds`, through
/// the narrow view that just holds them. `None` for a light that can't be placed, or
/// a directional light with nothing to cast.
fn light_camera(
    light: &jstream_render::SceneLight,
    bounds: Option<([f64; 3], f64)>,
) -> Option<SceneCamera> {
    let length = light.aim.iter().map(|c| c * c).sum::<f64>().sqrt();
    if !(length.is_finite() && length > 0.0) {
        return None;
    }
    let aim = light.aim.map(|c| c / length);
    let (position, target, fov) = match light.kind {
        jstream_render::LightKind::Spot => {
            let at = light.position;
            let fov = (light.cone_deg * 1.1)
                .clamp(jstream_protocol::MIN_FOV_DEG, jstream_protocol::MAX_FOV_DEG);
            (at, [0, 1, 2].map(|i| at[i] + aim[i] * 100.0), fov)
        }
        jstream_render::LightKind::Directional => {
            let (centre, radius) = bounds?;
            // Half of 30°: the sphere fits the view with a margin.
            let distance = whole_map_distance(radius);
            (
                [0, 1, 2].map(|i| centre[i] - aim[i] * distance),
                centre,
                30.0,
            )
        }
        _ => return None,
    };
    let vec3 = |p: [f64; 3]| jstream_protocol::Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
    let camera = SceneCamera {
        position: vec3(position)?,
        target: vec3(target)?,
        fov_deg: jstream_protocol::Finite32::new(fov)?,
        roll_deg: jstream_protocol::Finite32::ZERO,
        depth_sort: false,
        focus_px: None,
        blur_px: jstream_protocol::Finite32::ZERO,
        autofocus: false,
        fixed_aperture: false,
    };
    camera.validate().ok().map(|()| camera)
}

/// Of a light's map of the whole scene, how far the caster sphere's middle is from the
/// light, in radii: the sphere then fills a little under 30° of its view.
fn whole_map_distance(radius: f64) -> f64 {
    radius / 14f64.to_radians().sin() + radius
}

/// How deep a slice of the camera's view, as a part of the casters' radius, a lone
/// directional light's near map covers.
const NEAR_SHARE: f64 = 0.25;

/// The view a lone shadowed directional `light` draws its near map through,
/// and the softness that keeps its shadows' edges as wide in the scene as the whole map's
/// `softness` makes them: a narrow view along its aim fitted to the sphere around the
/// first [`NEAR_SHARE`] of the casters' radius `bounds` in front of `camera`, from the
/// whole map's own eye, so the two maps cast each shadow from the same point and put it
/// in the same place. Its middle is turned to whole steps of its texel, so a camera that
/// moves a little moves the map's texels by whole texels, or not at all, and a still
/// camera keeps its map. `None` where that sphere is not much smaller than the
/// casters', misses them, or a view can't be made.
fn near_light_camera(
    light: &jstream_render::SceneLight,
    bounds: Option<([f64; 3], f64)>,
    (camera, canvas): (SceneCamera, jstream_protocol::Canvas),
    softness: f32,
) -> Option<(SceneCamera, f32)> {
    let (centre, radius) = bounds?;
    let length = light.aim.iter().map(|c| c * c).sum::<f64>().sqrt();
    if !(length.is_finite() && length > 0.0) {
        return None;
    }
    let aim = light.aim.map(|c| c / length);
    let view = camera.view(canvas).ok()?;
    let at = view.position();
    let [_, _, forward] = view.axes();
    let focal = f64::from(view.focal_px());
    let [px, py] = view.principal().map(f64::from);
    let (w, h) = (f64::from(canvas.width), f64::from(canvas.height));
    // The tangents of the view's widest half-angles across and down.
    let tx = px.max(w - px) / focal;
    let ty = py.max(h - py) / focal;
    let spread = tx * tx + ty * ty;
    // The sphere around the pyramid from the eye to the slice's far rectangle: its middle
    // is as far from the eye as from the rectangle's corners, or, past the rectangle,
    // the rectangle's own circle.
    let deep = radius * NEAR_SHARE;
    let along = deep * (1.0 + spread) * 0.5;
    let (along, reach) = if along <= deep {
        (along, along)
    } else {
        (deep, deep * spread.sqrt())
    };
    let middle: [f64; 3] = [0, 1, 2].map(|i| at[i] + forward[i] * along);
    let apart = (0..3)
        .map(|i| (middle[i] - centre[i]).powi(2))
        .sum::<f64>()
        .sqrt();
    if !(reach.is_finite() && reach > 0.0) || reach > radius * 0.6 || apart > radius + reach {
        return None;
    }
    // From the whole map's own eye, so both maps cast every shadow from the same point
    // and agree on where it falls; only narrower, toward the slice.
    let eye: [f64; 3] = [0, 1, 2].map(|i| centre[i] - aim[i] * whole_map_distance(radius));
    let to = [0, 1, 2].map(|i| middle[i] - eye[i]);
    let dot = |a: [f64; 3], b: [f64; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let ahead_by = dot(to, aim);
    if ahead_by <= reach {
        return None;
    }
    // Quantised so a small move of the camera keeps the view, and with it the map.
    let step = reach * 0.25;
    let distance = (dot(to, to).sqrt() / step).ceil() * step;
    let half = (reach / distance).asin() * 1.1;
    let fov = (2.0 * half.to_degrees()).clamp(
        f64::from(jstream_protocol::MIN_FOV_DEG),
        f64::from(jstream_protocol::MAX_FOV_DEG),
    );
    let side = f64::from(jstream_render::SHADOW_MAP_PX);
    let texel = 2.0 * distance * (fov.to_radians() * 0.5).tan() / side;
    let camera_to = |target: [f64; 3]| {
        let vec3 = |p: [f64; 3]| jstream_protocol::Vec3::new(p[0] as f32, p[1] as f32, p[2] as f32);
        let camera = SceneCamera {
            position: vec3(eye)?,
            target: vec3(target)?,
            fov_deg: jstream_protocol::Finite32::new(fov as f32)?,
            roll_deg: jstream_protocol::Finite32::ZERO,
            depth_sort: false,
            focus_px: None,
            blur_px: jstream_protocol::Finite32::ZERO,
            autofocus: false,
            fixed_aperture: false,
        };
        camera.validate().ok().map(|()| camera)
    };
    // The whole map's axes, across and down its picture: the slice's middle, seen from
    // the eye, is moved to whole steps of this map's texel there, so a camera that moves
    // a little turns the view by whole texels, or not at all.
    let map_canvas = jstream_protocol::Canvas {
        width: jstream_render::SHADOW_MAP_PX,
        height: jstream_render::SHADOW_MAP_PX,
    };
    let [right, down, _] = camera_to(centre)?.view(map_canvas).ok()?.axes();
    let snap = |v: f64| (v / texel).round() * texel;
    let (x, y) = (
        snap(dot(to, right) / ahead_by * distance),
        snap(dot(to, down) / ahead_by * distance),
    );
    let snapped: [f64; 3] =
        [0, 1, 2].map(|i| eye[i] + aim[i] * distance + right[i] * x + down[i] * y);
    let from = camera_to(snapped)?;
    // The whole map's texel there, in the same units, and the disc its softness makes,
    // in this map's texels, up to the widest a disc reads (`shadow_view`'s 12).
    let whole = 2.0 * distance * 15f64.to_radians().tan() / side;
    let disc = (0.75 + 11.25 * f64::from(softness.clamp(0.0, 1.0))) * whole / texel;
    let near_softness = ((disc.min(12.0) - 0.75) / 11.25).clamp(0.0, 1.0) as f32;
    Some((from, near_softness))
}

/// The lights scene `id` places at `at`, in its stacking order:
/// each `light` item at the centre of its box and shining out of its back, with its
/// live values and motion applied, at its kind's intensity times its opacity. A light
/// that isn't placed by a box (a filled or canvas placement) has no position, and is
/// left out. A billboard light turns to face the camera `view`,
/// so it shines away from it.
fn scene_lights(
    (shot, chains): (&Shot, &Chains),
    id: &SceneId,
    (at, view): (MediaTime, &CameraView),
    live: &LiveParams,
    (lights, shadowed): (&mut Vec<jstream_render::SceneLight>, &mut Vec<(usize, f32)>),
) {
    // Placed once a composition, however many views of the scene ask (#1982).
    let kept = chains.frame.borrow_mut().lights(id, at);
    let placed = match kept {
        Some(placed) => placed,
        None => {
            let placed: std::sync::Arc<[frame::PlacedLight]> =
                place_lights(shot, id, at, live).into();
            chains
                .frame
                .borrow_mut()
                .keep_lights(id, at, std::sync::Arc::clone(&placed));
            placed
        }
    };
    for light in placed.iter() {
        let (position, aim) = light.geometry.light_pose_seen(view);
        let [r, g, b] = light.look.color;
        lights.push(jstream_render::SceneLight {
            kind: light.kind,
            position,
            aim,
            color: Color { r, g, b, a: 1.0 },
            intensity: light.look.intensity * light.opacity,
            range_px: light.look.range_px,
            cone_deg: light.look.cone_deg,
            softness: light.look.softness,
        });
        if light.shadows {
            shadowed.push((lights.len() - 1, light.look.shadow_softness));
        }
    }
}

/// The lights scene `id` places at `at`, as [`scene_lights`] says, before any camera
/// sees them.
fn place_lights(
    shot: &Shot,
    id: &SceneId,
    at: MediaTime,
    live: &LiveParams,
) -> Vec<frame::PlacedLight> {
    let mut placed_lights = Vec::new();
    let Some(placed) = shot.lights.get(id) else {
        return placed_lights;
    };
    for placed in placed {
        // An environment light lights through its sky, not as a light.
        let Some(light) = shot
            .frames
            .get(&placed.source)
            .and_then(|frame| frame.light.as_ref())
            .filter(|light| light.kind != LightType::Environment)
        else {
            continue;
        };
        let (placement, crop) = live.apply_at(
            &placed.item,
            placed.through.as_ref(),
            (placed.placement, placed.crop),
            at,
        );
        let (item, modifiers) = &placed.motion.to;
        let by = shot.motion_at(item, modifiers, at);
        let (placement, _, opacity) = motion::apply(&by, placement, crop, placed.opacity);
        // A light in a 3D group lights the whole scene from where it is placed.
        let Some((Placement::Geometry(geometry), opacity)) =
            groups::place_placement(&placed.groups, (placement, opacity), shot, at, live)
        else {
            continue;
        };
        // Its settings as its item's modifiers drive them.
        let look = crate::sourced::light(
            light,
            shot.source_drives(&placed.item),
            |m, own| shot.source_value(&placed.item, m, at, own),
            |m| shot.tint(&placed.item, m),
        );
        placed_lights.push(frame::PlacedLight {
            geometry,
            kind: match light.kind {
                LightType::Point => jstream_render::LightKind::Point,
                LightType::Spot => jstream_render::LightKind::Spot,
                LightType::Directional => jstream_render::LightKind::Directional,
                LightType::Ambient | LightType::Environment => jstream_render::LightKind::Ambient,
            },
            look,
            opacity,
            // A spot or directional light may cast shadows, unless
            // the shadows switch is off.
            shadows: light.shadows
                && shot.features.shadows
                && matches!(light.kind, LightType::Spot | LightType::Directional),
        });
    }
    placed_lights
}

/// The sky of scene `id` at `at`: its first environment light, in
/// stacking order, at its intensity times its item's opacity, oriented by its item's
/// turn, tilt and rotation,
/// with its picture when that source's frame was uploaded this frame. Also how many
/// environment lights the scene places, so a caller can log the ones that don't count.
///
/// A backdrop whose warp is aimed ahead lights the scene as it is drawn: laid
/// out around the travel, as its sky's state last stepped.
fn scene_environment<'c>(
    (shot, cache, chains): (&Shot, &'c ResourceCache<GpuKey>, &Chains),
    id: &SceneId,
    at: MediaTime,
    live: &LiveParams,
) -> (Option<jstream_render::Environment<'c>>, usize) {
    let (first, count) = first_environment(shot, id);
    let found = first.map(|(placed, light, sky)| {
        let (environment, _, opacity) =
            environment_at((shot, cache, chains), (placed, light, sky), at, live);
        let [turn_deg, tilt_deg, roll_deg] = chains
            .skies
            .borrow()
            .get(&sky_family(shot, id))
            .filter(|_| sky.backdrop)
            .map_or(
                [
                    environment.turn_deg,
                    environment.tilt_deg,
                    environment.roll_deg,
                ],
                |state| state.angles(warp_aiming(&environment, sky)),
            );
        jstream_render::Environment {
            intensity: environment.intensity * opacity,
            turn_deg,
            tilt_deg,
            roll_deg,
            ..environment
        }
    });
    (found, count)
}

/// The first environment light scene `id` places, in stacking order, with its source's
/// light and sky, and how many environment lights the scene places.
fn first_environment<'s>(
    shot: &'s Shot,
    id: &SceneId,
) -> (
    Option<(&'s Lit, &'s ShownLight, &'s ShownEnvironment)>,
    usize,
) {
    let Some(placed) = shot.lights.get(id) else {
        return (None, 0);
    };
    let mut found = None;
    let mut count = 0;
    for placed in placed {
        let Some((light, sky)) = shot
            .frames
            .get(&placed.source)
            .and_then(|frame| frame.light.as_ref())
            .and_then(|light| light.environment.as_ref().map(|sky| (light, sky)))
        else {
            continue;
        };
        count += 1;
        if found.is_none() {
            found = Some((placed, light, sky));
        }
    }
    (found, count)
}

/// An environment light's sky at `at`, at the light's own intensity, spun by its item's
/// turn, with its picture when that source's frame was uploaded this frame, and its
/// item's opacity; also the sky's settings as its item's modifiers change them
/// ([`crate::sourced::environment`]), which a backdrop draws with.
fn environment_at<'c>(
    (shot, cache, chains): (&Shot, &'c ResourceCache<GpuKey>, &Chains),
    (placed, light, sky): (&Lit, &ShownLight, &ShownEnvironment),
    at: MediaTime,
    live: &LiveParams,
) -> (
    jstream_render::Environment<'c>,
    crate::sourced::SkyLook,
    f32,
) {
    // Placed once a composition, however many draws of the scene ask (#1982).
    let key = (std::ptr::from_ref(placed).addr(), at);
    let kept = chains.frame.borrow_mut().environment(key);
    let (environment, look, opacity) = match kept {
        Some(kept) => kept,
        None => {
            let worked = environment_now(shot, (placed, light, sky), at, live);
            chains.frame.borrow_mut().keep_environment(key, worked);
            worked
        }
    };
    let environment = jstream_render::Environment {
        image: sky
            .image
            .as_ref()
            .and_then(|image| cache.get(&GpuKey::Frame(image.clone()))),
        ..environment
    };
    (environment, look, opacity)
}

/// [`environment_at`] without its picture, worked out.
fn environment_now(
    shot: &Shot,
    (placed, light, sky): (&Lit, &ShownLight, &ShownEnvironment),
    at: MediaTime,
    live: &LiveParams,
) -> (
    jstream_render::Environment<'static>,
    crate::sourced::SkyLook,
    f32,
) {
    let (placement, crop) = live.apply_at(
        &placed.item,
        placed.through.as_ref(),
        (placed.placement, placed.crop),
        at,
    );
    let (item, modifiers) = &placed.motion.to;
    let by = shot.motion_at(item, modifiers, at);
    let (placement, _, opacity) = motion::apply(&by, placement, crop, placed.opacity);
    // A light in a 3D group is placed through it; one that can't be draws
    // nothing.
    let (placement, opacity) =
        groups::place_placement(&placed.groups, (placement, opacity), shot, at, live)
            .unwrap_or((placement, 0.0));
    // Its item's turn, tilt and rotation orient the sky.
    let [turn_deg, tilt_deg, roll_deg] = match placement {
        Placement::Geometry(geometry) => [
            geometry.turn_deg.get(),
            geometry.tilt_deg.get(),
            geometry.rotation_deg.get(),
        ],
        _ => [0.0; 3],
    };
    let colour = |[r, g, b]: [f32; 3]| Color { r, g, b, a: 1.0 };
    let look = crate::sourced::environment(
        light.intensity,
        sky,
        shot.source_drives(&placed.item),
        |m, own| shot.source_value(&placed.item, m, at, own),
        |m| shot.tint(&placed.item, m),
    );
    let environment = jstream_render::Environment {
        sky: colour(look.sky),
        horizon: colour(look.horizon),
        ground: colour(look.ground),
        intensity: look.intensity,
        turn_deg,
        tilt_deg,
        roll_deg,
        image: None,
    };
    (environment, look, opacity)
}

/// Draws the sky backdrop of `pass` at `at` into its [`GpuKey::Sky`] layer,
/// when it is a 3D scene whose first environment light is drawn as a backdrop: the sky
/// through the camera its items are seen through, which [`under_sky`] then places under
/// them.
///
/// # Errors
/// What the compositor reports for the layer or the draw.
fn draw_sky(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &Chains),
    (shot, pass): (&Shot, &Pass),
    (at, canvas): (MediaTime, FrameSize),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    // Only a scene with a backdrop works out its camera for one.
    let backdrop = first_environment(shot, &pass.scene)
        .0
        .is_some_and(|(_, _, sky)| sky.backdrop);
    if !backdrop {
        return Ok(());
    }
    let camera = moved_camera(
        live.camera(pass),
        pass.camera.as_ref(),
        (shot, at, shot.pass_shown(pass)),
        (live, captures),
        chains,
    );
    draw_sky_of(
        compositor,
        (cache, chains),
        (shot, &pass.scene),
        camera,
        (at, canvas, 1.0),
        live,
    )
}

/// Draws scene `scene`'s sky backdrop at `at` through `camera` into its [`GpuKey::Sky`]
/// layer, at its item's opacity times `fade`, and records that it drew it this frame;
/// nothing for a scene whose first environment light isn't a backdrop, or without a
/// camera.
///
/// # Errors
/// What the compositor reports for the layer or the draw.
fn draw_sky_of(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &Chains),
    (shot, scene): (&Shot, &SceneId),
    camera: Option<SceneCamera>,
    (at, canvas, fade): (MediaTime, FrameSize, f32),
    live: &LiveParams,
) -> Result<(), RenderError> {
    let (Some((placed, light, sky)), _) = first_environment(shot, scene) else {
        return Ok(());
    };
    let (true, Some(camera)) = (sky.backdrop, camera) else {
        return Ok(());
    };
    let key = GpuKey::Sky(scene.clone());
    // The sky steps once a frame, before its layers are drawn.
    let state = {
        let (environment, look, _) =
            environment_at((shot, &*cache, chains), (placed, light, sky), at, live);
        let mut skies = chains.skies.borrow_mut();
        let state = skies.entry(sky_family(shot, scene)).or_default();
        state.step(
            cache.frame(),
            at.as_secs_f64(),
            (look.warp, sky.warp_ramp_s),
            warp_aiming(&environment, sky),
            (sky_pictures(shot, placed).len(), sky.sky_seed),
        );
        *state
    };
    // A sky drawn fully opaque goes in a packed layer, half the memory, where the device
    // can draw one and textures are compact; one under full opacity keeps its
    // alpha.
    let opaque = {
        let (_, _, opacity) =
            environment_at((shot, &*cache, chains), (placed, light, sky), at, live);
        opacity * fade * state.faded_in(at.as_secs_f64()) >= 1.0
    } && compositor.compact_textures();
    cache.layer_packed(compositor, &key, (canvas.width(), canvas.height()), opaque)?;
    // A warp aimed ahead that has just started cross-fades from the sky laid out before
    // it, still, drawn under this one.
    let leaving_key = GpuKey::SkyLeaving(scene.clone());
    if state.leaving.is_some() {
        cache.layer(compositor, &leaving_key, canvas.width(), canvas.height())?;
    }
    let cache = &*cache;
    let Some(target) = cache.get(&key) else {
        return Ok(());
    };
    let (environment, look, opacity) =
        environment_at((shot, cache, chains), (placed, light, sky), at, live);
    let colour = |[r, g, b]: [f32; 3]| Color { r, g, b, a: 1.0 };
    // Its arrival's pictures, where their frames were uploaded this
    // frame, at `shown`, over the deep sky's fade `with_deep`.
    let pinned = |arrival: Option<crate::chain::Arrival>, (shown, with_deep): (f32, bool)| {
        let mut pictures = [None; jstream_render::MAX_SKY_PICTURES];
        let parts =
            arrival.and_then(|arrival| Some((arrival, arrival_parts(shot, placed, arrival)?)));
        if let Some((arrival, parts)) = parts {
            for (slot, part) in pictures.iter_mut().zip(parts) {
                *slot = cache.get(&GpuKey::Frame(part.source.clone())).map(|image| {
                    jstream_render::SkyPicture {
                        image,
                        direction: arrival.part(part.offset_deg).map(|v| v as f32),
                        width_deg: (sky.sky_picture_deg * part.scale).clamp(1.0, 120.0),
                        opacity: shown,
                        with_deep,
                    }
                });
            }
        }
        pictures
    };
    let draw = |[turn_deg, tilt_deg, roll_deg]: [f32; 3],
                (opacity, warp, travel, dropping),
                (arrival, pictured)| {
        jstream_render::SkyDraw {
            environment: jstream_render::Environment {
                turn_deg,
                tilt_deg,
                roll_deg,
                ..environment
            },
            camera,
            stars: look.stars,
            star_brightness: look.star_brightness,
            opacity,
            deep: jstream_render::DeepSky {
                nebula: look.nebula,
                nebula_colors: look.nebula_colors.map(colour),
                galaxy: look.galaxy,
                seed: sky.sky_seed,
            },
            warp,
            travel,
            dropping,
            pictures: pinned(arrival, pictured),
        }
    };
    // The new sky shows at `shown * faded`, over the leaving one; drawing the leaving one
    // at `shown * (1 - faded) / (1 - shown * faded)` makes them `shown * faded` of the new
    // and `shown * (1 - faded)` of the old, `shown` in all, whatever the backdrop's
    // opacity, so nothing pops when the leaving sky is dropped.
    let shown = opacity * fade;
    let faded = state.faded_in(at.as_secs_f64());
    let mut left = None;
    if let (Some(leaving), Some(under)) = (state.leaving, cache.get(&leaving_key)) {
        let behind = shown * faded;
        let under_opacity = if behind < 1.0 {
            (shown * (1.0 - faded) / (1.0 - behind)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        compositor.draw_sky(
            &draw(
                leaving.angles,
                (under_opacity, 0.0, leaving.travel, 0.0),
                // Drawn still, its picture fades by the warp now.
                (
                    leaving.arrival,
                    (
                        crate::chain::picture_shown(
                            state.warp,
                            state.dropping,
                            sky.sky_picture_reveal,
                        ),
                        true,
                    ),
                ),
            ),
            under,
        )?;
        left = Some(cache.frame());
    }
    compositor.draw_sky(
        &draw(
            state.angles(warp_aiming(&environment, sky)),
            (shown * faded, state.warp, state.travel, state.dropping),
            (
                state.arrival,
                (
                    crate::chain::picture_opacity(
                        state.warp,
                        state.dropping,
                        sky.sky_picture_reveal,
                    ),
                    sky.sky_picture_reveal == jstream_sources::PictureReveal::WithStars,
                ),
            ),
        ),
        target,
    )?;
    chains
        .skies_drawn
        .borrow_mut()
        .insert(scene.clone(), (Some(cache.frame()), left));
    Ok(())
}

/// Draws `pass`'s ground at `at` through the camera its items are seen
/// through, which [`under_sky`] then places over its sky and under its items; nothing
/// for a scene whose first environment light lays no ground.
///
/// # Errors
/// What the compositor reports for the layer or the draw.
fn draw_ground(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, pass): (&Shot, &Pass),
    (at, canvas): (MediaTime, FrameSize),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    // Only a scene with a ground works out its camera for one.
    let grounded = first_environment(shot, &pass.scene)
        .0
        .is_some_and(|(_, _, sky)| sky.ground_plane.is_some());
    if !grounded {
        return Ok(());
    }
    let camera = moved_camera(
        live.camera(pass),
        pass.camera.as_ref(),
        (shot, at, shot.pass_shown(pass)),
        (live, captures),
        chains,
    );
    draw_ground_of(
        compositor,
        (cache, chains),
        (shot, &pass.scene),
        camera,
        (at, canvas, 1.0),
        (live, captures),
    )
}

/// Draws scene `scene`'s ground at `at` through `camera` into its [`GpuKey::Ground`]
/// layer, at its environment light item's opacity times `fade`, lit by the scene's
/// lights and their shadow maps, which it draws if no model has this frame, and records
/// that it drew it this frame; nothing for a scene without a ground or a camera. A
/// glossy ground that mirrors the scene first draws the scene's pass mirrored in its
/// plane, as [`draw_reflection`] does for `floor_reflection`, or while a transition runs
/// and the scene has no pass, what its tracks show ([`draw_track_reflection`]).
///
/// # Errors
/// What the compositor reports for the layer or the draw.
fn draw_ground_of(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, scene): (&Shot, &SceneId),
    camera: Option<SceneCamera>,
    (at, canvas, fade): (MediaTime, FrameSize, f32),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    let (Some((placed, light, sky)), _) = first_environment(shot, scene) else {
        return Ok(());
    };
    let (Some(plane), Some(camera)) = (sky.ground_plane, camera) else {
        return Ok(());
    };
    let key = GpuKey::Ground(scene.clone());
    cache.layer(compositor, &key, canvas.width(), canvas.height())?;
    let view = camera
        .view(Canvas {
            width: canvas.width(),
            height: canvas.height(),
        })
        .ok();
    let (lights, shadowed) = light_scene(
        compositor,
        (&mut *cache, &mut *chains),
        (shot, at),
        scene,
        (view.as_ref(), true),
        (live, captures),
    );
    let surface = ground_surface(plane.surface);
    let mirrors = surface.mirrors() && plane.reflection > 0.0;
    let pass = scene_pass(shot, scene).filter(|_| mirrors);
    let mirrored = match pass {
        Some(pass) => draw_reflection(
            compositor,
            (&mut *cache, &*chains),
            (shot, at),
            pass,
            (
                FloorMirror {
                    floor: plane.height_px,
                    divisor: 1,
                    reach: None,
                },
                camera,
            ),
            &lights,
            (live, captures),
        )
        .unwrap_or_else(|error| {
            tracing::debug!(%scene, %error, "the ground's mirror not drawn this frame");
            None
        }),
        None => None,
    };
    // While a transition runs its tracks show the scene, and the mirror is drawn from
    // them: the ground of either end mirrors what is on screen.
    let tracked = match (&shot.transition, mirrors && pass.is_none()) {
        (Some(transition), true) => draw_track_reflection(
            compositor,
            (&mut *cache, &*chains),
            (shot, transition, scene),
            (plane.height_px, camera),
            &lights,
            (at, canvas),
            (live, captures),
        )
        .unwrap_or_else(|error| {
            tracing::debug!(%scene, %error, "the ground's mirror of the tracks not drawn this frame");
            None
        }),
        _ => None,
    };
    // Only a scene pass's mirror is one its chain's floor filter can take this frame.
    if mirrored.is_some() {
        chains
            .ground_mirrors
            .insert(scene.clone(), (cache.frame(), plane.height_px));
    }
    let drawn = {
        let cache = &*cache;
        let shadows = shadow_maps(cache, chains, scene);
        let mirror = mirrored
            .as_ref()
            .map(|(image, _, _)| image)
            .or(tracked.as_ref())
            .and_then(|image| cache.get(image))
            .map(|image| (image, plane.reflection));
        let (environment, _, opacity) =
            environment_at((shot, cache, chains), (placed, light, sky), at, live);
        let [r, g, b] = plane.tint;
        match cache.get(&key) {
            Some(target) => compositor
                .draw_ground(
                    &jstream_render::GroundDraw {
                        surface,
                        height_px: plane.height_px,
                        scale_px: plane.scale_px,
                        fade_px: plane.fade_px,
                        tint: Color { r, g, b, a: 1.0 },
                        opacity: opacity * fade,
                        time_s: at.as_secs_f64(),
                        hazes: sky.backdrop,
                        camera,
                        lights: &lights,
                        shadows: &shadows,
                        environment: Some(environment),
                        mirror,
                    },
                    target,
                )
                .map(|()| true),
            None => Ok(false),
        }
    };
    chains.lights = lights;
    chains.shadowed = shadowed;
    if drawn? {
        chains.grounds_drawn.insert(scene.clone(), cache.frame());
    }
    Ok(())
}

/// A ground's surface in the compositor's terms.
fn ground_surface(surface: jstream_sources::GroundSurface) -> jstream_render::GroundSurface {
    use jstream_render::GroundSurface as Drawn;
    use jstream_sources::GroundSurface as Set;
    match surface {
        Set::Grass => Drawn::Grass,
        Set::Sand => Drawn::Sand,
        Set::Water => Drawn::Water,
        Set::Rock => Drawn::Rock,
        Set::Snow => Drawn::Snow,
        Set::Studio => Drawn::Studio,
        Set::Grid => Drawn::Grid,
    }
}

/// The light scene `scene_id`'s arrival picture shines into it at `at`: a
/// directional light from where its backdrop shows the picture, in the picture's average
/// colour, at the environment light's intensity times its item's opacity times its
/// `sky_picture_light`, fading as the picture does at warp. `None` while it shows none.
pub(crate) fn arrival_light(
    (shot, cache, chains): (&Shot, &ResourceCache<GpuKey>, &Chains),
    scene_id: &SceneId,
    at: MediaTime,
    live: &LiveParams,
) -> Option<jstream_render::SceneLight> {
    let (placed, light, sky) = first_environment(shot, scene_id).0?;
    if !sky.backdrop || sky.sky_picture_light <= 0.0 {
        return None;
    }
    let state = chains
        .skies
        .borrow()
        .get(&sky_family(shot, scene_id))
        .copied()?;
    let arrival = state.arrival?;
    // The arrival lights the scene from its last picture: a sun over a planet.
    let part = arrival_parts(shot, placed, arrival)?.last()?;
    let source = &part.source;
    let (environment, look, opacity) =
        environment_at((shot, cache, chains), (placed, light, sky), at, live);
    let shown = crate::chain::picture_shown(state.warp, state.dropping, sky.sky_picture_reveal);
    let intensity = look.intensity * opacity * sky.sky_picture_light * shown;
    if intensity <= 0.0 {
        return None;
    }
    // Where the backdrop shows it, in the scene; the light shines from there.
    let rotation = crate::warp_aim::from_angles(state.angles(warp_aiming(&environment, sky)));
    let d = arrival.part(part.offset_deg);
    let from = [0, 1, 2].map(|r| (0..3).map(|k| rotation[r][k] * d[k]).sum::<f64>());
    // Its colour is taken in the frame after it is picked, while it is still faint.
    let [r, g, b] = chains.picture_means.get(source)?.1;
    Some(jstream_render::SceneLight {
        kind: jstream_render::LightKind::Directional,
        position: [0.0; 3],
        aim: from.map(|v| -v),
        color: Color { r, g, b, a: 1.0 },
        intensity,
        range_px: 0.0,
        cone_deg: 45.0,
        softness: 0.0,
    })
}

/// Takes the average colour of arrival picture `source`'s `frame`, once per
/// version, for the light it shines: the colour of its opaque parts, straight sRGB. A
/// frame whose pixels aren't at hand here (a texture, or a still the program stage
/// holds none of now) shines white, and a still asks for its pixels again so a later
/// frame takes it.
fn note_picture_mean(chains: &mut Chains, (source, frame): (&SourceId, &Frame), program: bool) {
    if chains
        .picture_means
        .get(source)
        .is_some_and(|(version, _)| *version == frame.version)
    {
        return;
    }
    let mean = match &frame.pixels {
        Pixels::Copied(_) | Pixels::Video(_) => mean_rgb(frame.rgba()),
        Pixels::Slot(slot) => mean_rgb(slot.latest().rgba()),
        Pixels::Still(still) => {
            match if program { still.held() } else { still.read() } {
                Some(pixels) => mean_rgb(crate::slot::rgba(&pixels)),
                None => {
                    still.want();
                    // Asked for again; white until then.
                    chains
                        .picture_means
                        .insert(source.clone(), (u64::MAX, [1.0; 3]));
                    return;
                }
            }
        }
        Pixels::Gpu { .. } => None,
    };
    chains
        .picture_means
        .insert(source.clone(), (frame.version, mean.unwrap_or([1.0; 3])));
}

/// How many arrival pictures' means a drawer keeps before it lets go of those it
/// doesn't draw now ([`note_picture_mean`]).
const PICTURE_MEANS_KEPT: usize = 32;

/// The scene family whose sky state scene `scene`'s backdrop shows: its
/// parent for a keyframe scene, so every view of a scene shows one sky, else itself.
fn sky_family(shot: &Shot, scene: &SceneId) -> SceneId {
    shot.cameras
        .get(scene)
        .map_or_else(|| scene.clone(), |camera| camera.family.clone())
}

/// The sources of the arrival pictures the scenes' backdrops show now, as
/// their sky state picked them.
fn shown_arrivals(shot: &Shot, chains: &Chains) -> BTreeSet<SourceId> {
    if shot.sky_pictures.is_empty() {
        return BTreeSet::new();
    }
    let skies = chains.skies.borrow();
    shot.lights
        .keys()
        .filter_map(|scene| {
            let state = skies.get(&sky_family(shot, scene))?;
            let (placed, _, _) = first_environment(shot, scene).0?;
            let part = arrival_parts(shot, placed, state.arrival?)?.last()?;
            Some(part.source.clone())
        })
        .collect()
}

/// The average colour of the opaque parts of straight-alpha sRGB `rgba`, straight sRGB,
/// from at most about 4096 of its pixels; `None` when none is opaque.
fn mean_rgb(rgba: &[u8]) -> Option<[f32; 3]> {
    let pixels = rgba.len() / 4;
    if pixels == 0 {
        return None;
    }
    let step = (pixels / 4096).max(1);
    let linear = |c: u8| (f32::from(c) / 255.0).powf(2.2);
    let mut sum = [0.0_f64; 3];
    let mut weight = 0.0_f64;
    for pixel in rgba.chunks_exact(4).step_by(step) {
        let a = f64::from(pixel[3]) / 255.0;
        for (total, c) in sum.iter_mut().zip(&pixel[..3]) {
            *total += f64::from(linear(*c)) * a;
        }
        weight += a;
    }
    (weight > 0.0).then(|| sum.map(|total| ((total / weight) as f32).powf(1.0 / 2.2)))
}

/// The arrivals of environment light `placed`'s backdrop: what its
/// `sky_pictures` scene shows, bottom first; none without one.
fn sky_pictures<'s>(shot: &'s Shot, placed: &Lit) -> &'s [Vec<SkyPart>] {
    shot.sky_pictures
        .get(&placed.source)
        .map_or(&[], Vec::as_slice)
}

/// The pictures of the environment light `placed`'s arrival `arrival`, the first ahead.
fn arrival_parts<'s>(
    shot: &'s Shot,
    placed: &Lit,
    arrival: crate::chain::Arrival,
) -> Option<&'s [SkyPart]> {
    let arrivals = sky_pictures(shot, placed);
    let count = u32::try_from(arrivals.len())
        .ok()
        .filter(|count| *count > 0)?;
    arrivals
        .get(usize::try_from(arrival.index % count).ok()?)
        .map(Vec::as_slice)
}

/// Where in the sky a picture `offset_deg` (turn to the right, tilt up) from an
/// arrival's first picture at `main` is, in the sky's frame (x right, y down): turned
/// about the sky's up through `main`, then tilted toward it.
pub(crate) fn part_direction(main: [f64; 3], [turn_deg, tilt_deg]: [f32; 2]) -> [f64; 3] {
    if turn_deg == 0.0 && tilt_deg == 0.0 {
        return main;
    }
    let length = (main[0] * main[0] + main[1] * main[1] + main[2] * main[2]).sqrt();
    if length.is_nan() || length <= 1e-9 {
        return main;
    }
    let f = main.map(|v| v / length);
    // Its right and up, as the backdrop draws a picture there: up toward the sky's
    // (-y), or toward ahead (-z) straight up or down.
    let sky_up = if f[1].abs() > 0.999 {
        [0.0, 0.0, -1.0]
    } else {
        [0.0, -1.0, 0.0]
    };
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let r = cross(sky_up, f);
    let rl = (r[0] * r[0] + r[1] * r[1] + r[2] * r[2]).sqrt();
    let right = r.map(|v| v / rl);
    let up = cross(f, right);
    let angle = |deg: f32| {
        if deg.is_finite() {
            f64::from(deg.clamp(-360.0, 360.0)).to_radians()
        } else {
            0.0
        }
    };
    let (st, ct) = angle(tilt_deg).sin_cos();
    let (su, cu) = angle(turn_deg).sin_cos();
    [0, 1, 2].map(|i| ct * cu * f[i] + ct * su * right[i] + st * up[i])
}

/// How much an arrival picture's item scales its width: its box's width over
/// `canvas`'s, or a legacy transform's horizontal scale; 1 where that isn't a positive
/// finite number.
pub(crate) fn picture_scale(placement: &GraphPlacement, canvas: Canvas) -> f32 {
    let scale = match placement {
        GraphPlacement::Geometry(geometry) => {
            geometry.size.width.get() / canvas.width.max(1) as f32
        }
        GraphPlacement::Legacy(transform) => transform.scale.x.get().abs(),
        // A placement a later graph adds: the setting as it is.
        _ => 1.0,
    };
    if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    }
}

/// How the warp of an environment light's backdrop is aimed, oriented as
/// `environment` is by its item.
fn warp_aiming(
    environment: &jstream_render::Environment<'_>,
    sky: &ShownEnvironment,
) -> crate::chain::WarpAiming {
    crate::chain::WarpAiming {
        angles: [
            environment.turn_deg,
            environment.tilt_deg,
            environment.roll_deg,
        ],
        ahead: (sky.warp_aim == jstream_sources::WarpAim::Ahead).then_some(sky.warp_look_deg),
    }
}

/// Marks the layers [`compose`] draws `view` at `output` through as used in the cache's
/// current frame, allocating any that are missing, without drawing: each nested
/// scene's, the program layer when `output` isn't the canvas size, or for an output's
/// frame with an output stage the mix's layer ([`GpuKey::Mixed`]), and the layers of the
/// video chains that ran in an earlier frame ([`Chains::claim`]). The render
/// thread calls it for every mix not due on a tick, so a mix with a divisor keeps its
/// layers between the ticks it draws on and a steady frame allocates no texture.
///
/// # Errors
/// What the compositor reports for a layer it allocates.
pub(crate) fn claim_layers(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    shot: &Shot,
    view: View<'_>,
    output: FrameSize,
) -> Result<(), RenderError> {
    chains.claim(compositor, cache);
    let canvas = shot.canvas()?;
    let mix = view.mix;
    // The output stage's layer, which a frame for an output with a stage draws into
    // instead of the output or the program layer.
    let staged = view.stage && shot.stage_of(mix, view.owner).is_some();
    if staged {
        cache.layer(
            compositor,
            &GpuKey::Mixed(mix.cloned()),
            canvas.width(),
            canvas.height(),
        )?;
    }
    for step in &shot.chain_steps {
        match step {
            ChainStep::Pass(pass) => {
                claim_pass_layer(compositor, cache, shot, pass, canvas)?;
                if let Some(depth) = &pass.view_depth {
                    let seen = shot.seen_size(&pass.scene)?;
                    cache.depth_layer(compositor, depth, seen.width(), seen.height())?;
                }
            }
            ChainStep::Box(owner) => {
                if let (ChainOwner::Item(scene, item), Some(boxed)) = (owner, shot.boxes.get(owner))
                {
                    let key = GpuKey::ItemBox(scene.clone(), item.clone());
                    // A model's layer that holds only its part of the canvas
                    // is kept at its own size, with its depth. Claimed at the box's
                    // size, it would be replaced by a blank layer of the whole canvas
                    // after the model was drawn, and the model would vanish (#1834).
                    // So is the one texel of a model the shared pass draws:
                    // claimed at the box's size it would be a canvas-sized layer and
                    // depth for every such model, which nothing draws or reads.
                    let windowed = cache
                        .get(&key)
                        .filter(|layer| layer.window().is_some() || is_stub(layer))
                        .map(|layer| [layer.width(), layer.height()]);
                    let [width, height] =
                        windowed.unwrap_or_else(|| boxed.boxed.pixels(chains.model_percent.get()));
                    // One that can't be made fails its item when the chains next draw.
                    let _ = cache.layer(compositor, &key, width, height);
                    if boxed.boxed.model && boxed.camera.is_some() {
                        let _ = cache.depth_layer(
                            compositor,
                            &GpuKey::ModelDepth(scene.clone(), item.clone()),
                            width,
                            height,
                        );
                    }
                }
            }
            ChainStep::Run(_) => {}
        }
    }
    let passes = shot.passes_of(mix);
    let nested = match passes.split_last() {
        // A running transition draws its tracks over every pass, all of them nested.
        _ if shot.transition.is_some() && shot.shows_program(mix) => passes,
        Some((_, nested)) => nested,
        None => return Ok(()),
    };
    for pass in nested {
        claim_pass_layer(compositor, cache, shot, pass, canvas)?;
    }
    // The show scene over program: the scenes its items nest, and program under it.
    if let Some((_, show)) = shot.show_of(mix) {
        for pass in show {
            claim_pass_layer(compositor, cache, shot, pass, canvas)?;
        }
        cache.layer(
            compositor,
            &GpuKey::UnderShow,
            canvas.width(),
            canvas.height(),
        )?;
    }
    // Program's layer: for an output of another size, or for a 3D scene whose models
    // share one depth and are drawn into it before it is placed.
    let shares = || {
        let program = shot
            .show_of(mix)
            .map(|(root, _)| root)
            .or_else(|| passes.last());
        program.is_some_and(|pass| {
            let camera = pass.camera.as_ref().and_then(|camera| {
                camera
                    .own
                    .or_else(|| camera.parent.as_ref().and_then(|(_, parent)| *parent))
                    .or(camera.supplied)
            });
            scene_shares(shot, &pass.scene, camera)
        })
    };
    if !staged && (output != canvas || shares()) {
        cache.layer(
            compositor,
            &GpuKey::Program,
            canvas.width(),
            canvas.height(),
        )?;
    }
    Ok(())
}

/// Marks the layer nested pass `pass` draws into used, allocating it when it is
/// missing, as [`claim_drawn_layer`] does, unless the pass may be placed as the one
/// picture it shows ([`passes_through`]): the frame that draws it decides that
/// ([`share_pass`]), and claims a layer only when it can't.
///
/// # Errors
/// What the compositor reports for a layer it allocates.
fn claim_pass_layer(
    compositor: &Compositor,
    cache: &mut ResourceCache<GpuKey>,
    shot: &Shot,
    pass: &Pass,
    canvas: FrameSize,
) -> Result<(), RenderError> {
    if passes_through(shot, pass) {
        return Ok(());
    }
    claim_drawn_layer(compositor, cache, shot, pass, canvas)
}

/// Marks the layer nested pass `pass` draws into used, allocating it when it is
/// missing: at the canvas size, or, for a pass [`drawn_small`] allows, at the size the
/// items that place it draw it at ([`ResourceCache::layer_drawn`]).
///
/// # Errors
/// What the compositor reports for a layer it allocates.
fn claim_drawn_layer(
    compositor: &Compositor,
    cache: &mut ResourceCache<GpuKey>,
    shot: &Shot,
    pass: &Pass,
    canvas: FrameSize,
) -> Result<(), RenderError> {
    if let Some(size) = pinned(shot, pass) {
        // Drawn with the pixels its scene asks for, placed at its own size or the
        // canvas's.
        cache.layer(compositor, &pass.key, size.width(), size.height())?;
        cache.set_extent(&pass.key, layout_of(shot, pass, canvas).0);
    } else if drawn_small(shot, pass) {
        let planned = layer_need(shot, Some(&*cache), &pass.key, MAX_NESTING);
        cache.layer_drawn(compositor, &pass.key, canvas, planned)?;
    } else {
        cache.layer(compositor, &pass.key, canvas.width(), canvas.height())?;
    }
    Ok(())
}

/// The pixels nested pass `pass` is drawn with when its scene has a resolution of its
/// own: a 2D scene's layer below the program that places no layer drawn in
/// the canvas's own pixels ([`Placement::Layer`]), whatever reads it. A video chain or a
/// model reads its texels as it reads any source's frame. A scene with a size of its own
/// and no resolution is drawn with its size's pixels. A 3D scene's are the
/// ones its camera sees it on ([`Shot::seen`]), with its view depth,
/// reflection, surface buffer and its models' own layers.
fn pinned(shot: &Shot, pass: &Pass) -> Option<FrameSize> {
    // A 3D scene's composite, which its chain reads, is drawn with them too: [`see_nested`]
    // leaves out a scene that is drawn whole.
    if pass.camera.is_some() && matches!(pass.key, GpuKey::Composite(_)) {
        return shot.seen.get(&pass.scene).map(|seen| seen.pixels);
    }
    if !matches!(pass.key, GpuKey::Layer(_, depth) if depth > 0) {
        return None;
    }
    if pass.camera.is_some() {
        return shot.seen.get(&pass.scene).map(|seen| seen.pixels);
    }
    let size = pass.resolution.or(pass.size)?;
    (pass.view_depth.is_none()
        && pass.reflection.is_none()
        && !pass.surface
        && !pass.reads_shadows
        && !pass
            .layers
            .iter()
            .any(|layer| matches!(layer.placement, Placement::Layer(_))))
    .then_some(size)
}

/// The canvas nested pass `pass`'s items are laid out on, its part that the pass's
/// layer stands for, and that part's top-left in canvas pixels: the box of its scene's
/// own size centred on the canvas when [`pinned`] lets it have one,
/// else the whole canvas from its origin.
fn layout_of(shot: &Shot, pass: &Pass, canvas: FrameSize) -> (FrameSize, [f32; 2]) {
    match pass.size.filter(|_| pinned(shot, pass).is_some()) {
        Some(size) => (
            size,
            [
                (canvas.width() as f32 - size.width() as f32) / 2.0,
                (canvas.height() as f32 - size.height() as f32) / 2.0,
            ],
        ),
        None => (canvas, [0.0, 0.0]),
    }
}

/// Whether nested pass `pass` may draw into a layer with fewer pixels than the canvas:
/// a 2D scene's, below the program, whose layer only items (other scenes',
/// an item's effects box) and a transition's tracks place, whether a mix or the chains
/// draw it. A layer a video chain or a model's map reads as texels
/// ([`Shot::reads_texels`]) keeps the canvas's pixels, as filters work in them, and so
/// does a 3D scene's, and one that places a layer drawn in the canvas's own pixels
/// ([`Placement::Layer`]).
fn drawn_small(shot: &Shot, pass: &Pass) -> bool {
    pinned(shot, pass).is_none()
        && matches!(pass.key, GpuKey::Layer(_, depth) if depth > 0)
        && pass.camera.is_none()
        && pass.view_depth.is_none()
        && pass.reflection.is_none()
        && !pass.surface
        && !pass.reads_shadows
        && !pass
            .layers
            .iter()
            .any(|layer| matches!(layer.placement, Placement::Layer(_)))
        && !shot.reads_texels(&pass.key)
}

/// Whether nested pass `pass` may be placed as the one picture it shows, with no layer
/// drawn: a pass [`drawn_small`] allows whose scene has one item, without
/// effects, a move, a fade, motion or groups, opaque and in the normal mode, uncropped,
/// that is a capture (read as opaque) or shows over no background. Whether it fills the
/// canvas exactly is decided as it is drawn ([`share_pass`]).
fn passes_through(shot: &Shot, pass: &Pass) -> bool {
    drawn_small(shot, pass)
        && match pass.layers.as_slice() {
            [layer] => {
                layer.boxed.is_none()
                    && layer.moving.is_none()
                    && layer.fading.is_none()
                    && layer.groups.is_none()
                    && layer.through.is_none()
                    && layer.motion.is_still()
                    && layer.opacity == OPAQUE
                    && layer.blend == BlendMode::Normal
                    && layer.crop == Crop::NONE
                    && (matches!(layer.image, GpuKey::Capture(_)) || pass.background.a == 0.0)
            }
            _ => false,
        }
}

/// Places [`passes_through`] pass `pass`'s layer as its one picture
/// ([`ResourceCache::share`]) when that picture, posed this frame with its live values,
/// fills the canvas exactly as the pass would draw it: whole, flat, at the canvas's box
/// (to a hundredth of a pixel), and stretched or of the canvas's aspect ratio, turned
/// by 0 or 180 degrees and flipped or not. A picture shown mirrored is placed so by the
/// items that place the layer ([`mirror_layer`]), and so only when nothing else reads
/// the layer: a transition's track, an item's effects or a model's texture. Returns
/// whether it did; when it didn't, the caller draws the pass.
fn share_pass(
    cache: &mut ResourceCache<GpuKey>,
    chains: &mut Chains,
    (shot, pass): (&Shot, &Pass),
    (at, canvas): (MediaTime, FrameSize),
    (live, captures): (&LiveParams, &dyn Captures),
) -> bool {
    let [layer] = pass.layers.as_slice() else {
        return false;
    };
    let mirror = {
        let mut items = Vec::new();
        let camera = fill_items(
            &mut items,
            (&*cache, &*chains),
            (shot, pass),
            (at, canvas),
            (live, captures),
        );
        match items.as_slice() {
            [item]
                if camera.is_none()
                    && item.visible
                    && item.opacity == OPAQUE
                    && item.blend == BlendMode::Normal
                    && item.crop == Crop::NONE
                    && item.camera.is_none()
                    && item.depth.is_none() =>
            {
                fills_canvas(item.placement, item.image.extent(), canvas)
            }
            _ => None,
        }
    };
    let Some(mirror) =
        mirror.filter(|&mirror| mirror == (false, false) || only_items_read(shot, &pass.key))
    else {
        return false;
    };
    if !cache.share(&pass.key, &layer.image, canvas) {
        return false;
    }
    if mirror != (false, false) {
        chains.mirrored.insert(pass.key.clone(), mirror);
    }
    true
}

/// Whether only scenes' items read layer `key`: no running transition's track, no
/// item's effects (whose box reads a nested scene's layer) and no model's texture.
fn only_items_read(shot: &Shot, key: &GpuKey) -> bool {
    let reads = |source: &SourceRef| matches!(source, SourceRef::Scene(id) if GpuKey::reference(id) == *key);
    !shot
        .transition
        .as_ref()
        .is_some_and(|transition| transition.tracks.iter().any(|(shown, ..)| shown == key))
        && !shot.boxes.values().any(|boxed| reads(&boxed.source))
        && !shot
            .maps
            .values()
            .flat_map(|maps| maps.textures.iter().flatten())
            .any(reads)
}

/// Whether `placement` draws an image of `extent` over exactly the whole of a canvas of
/// `canvas`, with nothing cut off or left out, and if so whether it shows it mirrored
/// across and down: a geometry turned by 180 degrees is mirrored both ways, and each
/// flip mirrors its own way again. Positions and sizes count within a hundredth of a
/// pixel, angles within a thousandth of a degree.
fn fills_canvas(
    placement: Placement,
    (width, height): (u32, u32),
    canvas: FrameSize,
) -> Option<(bool, bool)> {
    let (cw, ch) = (canvas.width(), canvas.height());
    match placement {
        Placement::Legacy(transform) => (transform == LegacyTransform::IDENTITY
            && (width, height) == (cw, ch))
            .then_some((false, false)),
        Placement::Geometry(geometry) => {
            let whole = ItemGeometry::covering_canvas(cw, ch).ok()?;
            let near = |a: jstream_protocol::Finite32, b: jstream_protocol::Finite32| {
                (a.get() - b.get()).abs() <= 0.01
            };
            let aspect = u64::from(width) * u64::from(ch) == u64::from(height) * u64::from(cw);
            let turn = geometry.rotation_deg.get().rem_euclid(360.0);
            let turned = if turn <= 1e-3 || turn >= 360.0 - 1e-3 {
                false
            } else if (turn - 180.0).abs() <= 1e-3 {
                true
            } else {
                return None;
            };
            (near(geometry.center.x, whole.center.x)
                && near(geometry.center.y, whole.center.y)
                && near(geometry.size.width, whole.size.width)
                && near(geometry.size.height, whole.size.height)
                && geometry.is_neutral_3d()
                && (geometry.fit_mode == jstream_protocol::FitMode::Stretch || aspect))
                .then_some((geometry.flip_h != turned, geometry.flip_v != turned))
        }
        Placement::Layer(_) => None,
    }
}

/// `placement` and `crop` of an image of `extent`, mirrored across and down as `mirror`
/// says within where they draw it: a layer placed as a picture it shows mirrored
/// ([`share_pass`]). A geometry flips its content and the crop swaps its sides; a legacy
/// transform runs the other way from the far edge. `None` for a layer drawn in the
/// canvas's own pixels, which no such layer is.
fn mirror_layer(
    (placement, crop): (Placement, Crop),
    (width, height): (u32, u32),
    (across, down): (bool, bool),
) -> Option<(Placement, Crop)> {
    let mut crop = crop;
    if across {
        std::mem::swap(&mut crop.left, &mut crop.right);
    }
    if down {
        std::mem::swap(&mut crop.top, &mut crop.bottom);
    }
    let placement = match placement {
        Placement::Geometry(mut geometry) => {
            geometry.flip_h ^= across;
            geometry.flip_v ^= down;
            Placement::Geometry(geometry)
        }
        Placement::Legacy(mut transform) => {
            // The cropped picture's far corner along each mirrored axis, in canvas
            // pixels from the position, turned with it.
            let shown = [
                width.saturating_sub(crop.left.saturating_add(crop.right)) as f32,
                height.saturating_sub(crop.top.saturating_add(crop.bottom)) as f32,
            ];
            let (sin, cos) = transform.rotation_deg.to_radians().sin_cos();
            let mut by = [0.0_f32; 2];
            if across {
                by[0] += transform.scale[0] * shown[0];
                transform.scale[0] = -transform.scale[0];
            }
            if down {
                by[1] += transform.scale[1] * shown[1];
                transform.scale[1] = -transform.scale[1];
            }
            transform.position[0] += by[0] * cos - by[1] * sin;
            transform.position[1] += by[0] * sin + by[1] * cos;
            Placement::Legacy(transform)
        }
        Placement::Layer(_) => return None,
    };
    Some((placement, crop))
}

/// How much of the canvas's resolution the placements of layer `key` say it needs,
/// over every pass of the shot, as [`Shot::scales`] measures a source: the most it is
/// enlarged where a 2D scene shows it, times the share of the canvas that scene's own
/// layer has when it is drawn small too (as `cache` holds it, or else as its own
/// placements plan, up to `levels` scenes up), and all of it where a running
/// transition's track shows it. A 3D scene's placements, and a model's texture, say
/// nothing here: what the camera makes of them is measured as they are drawn. 0 when
/// nothing says.
fn layer_need(
    shot: &Shot,
    cache: Option<&ResourceCache<GpuKey>>,
    key: &GpuKey,
    levels: usize,
) -> f32 {
    if shot
        .transition
        .as_ref()
        .is_some_and(|transition| transition.tracks.iter().any(|(shown, ..)| shown == key))
    {
        return 1.0;
    }
    let extent = [shot.canvas.width, shot.canvas.height];
    let mut most = 0.0_f32;
    let chained = shot.chain_steps.iter().filter_map(|step| match step {
        ChainStep::Pass(pass) => Some(&**pass),
        _ => None,
    });
    for pass in shot
        .drawn_passes()
        .chain(chained)
        .filter(|pass| pass.camera.is_none())
    {
        let placed = pass
            .layers
            .iter()
            .filter(|layer| layer.image == *key)
            .map(|layer| magnification(layer.placement, layer.crop, extent))
            .fold(0.0, f32::max);
        if placed == 0.0 {
            continue;
        }
        let parent = if levels > 0 && (drawn_small(shot, pass) || pinned(shot, pass).is_some()) {
            let held = cache
                .and_then(|cache| cache.get(&pass.key))
                .map(|layer| layer.width() as f32 / layer.extent().0.max(1) as f32);
            held.unwrap_or_else(|| layer_need(shot, cache, &pass.key, levels - 1))
        } else {
            0.0
        };
        // A parent nothing measured is counted whole.
        let parent = if parent > 0.0 { parent.min(1.0) } else { 1.0 };
        most = most.max(placed * parent);
    }
    most
}

/// Places `items`, laid out on the canvas, on a layer of `drawn` pixels that stands
/// for the part `layout` of it whose top-left is at `origin`: a nested scene drawn into
/// a layer with fewer pixels, with pixels of its own, or of a size
/// of its own. Positions are moved by `origin`, then each axis is scaled by
/// its own ratio; lengths along neither (an item's depth and perspective) by their
/// mean. A layer rounds its size up, so the two ratios differ by less than a texel's
/// worth, and a rotated item is drawn as at their mean.
fn scale_items(items: &mut [Item<'_>], (layout, origin): (FrameSize, [f32; 2]), drawn: FrameSize) {
    let sx = drawn.width() as f32 / layout.width() as f32;
    let sy = drawn.height() as f32 / layout.height() as f32;
    let mean = (sx + sy) / 2.0;
    for item in items {
        item.placement = match item.placement {
            Placement::Legacy(transform) => Placement::Legacy(LegacyTransform {
                position: [
                    (transform.position[0] - origin[0]) * sx,
                    (transform.position[1] - origin[1]) * sy,
                ],
                scale: [transform.scale[0] * sx, transform.scale[1] * sy],
                rotation_deg: transform.rotation_deg,
            }),
            Placement::Geometry(geometry) => Placement::Geometry(scaled_geometry(
                moved_geometry(geometry, origin),
                [sx, sy],
                mean,
            )),
            // `drawn_small` leaves out a pass that places one.
            Placement::Layer(geometry) => Placement::Layer(geometry),
        };
    }
}

/// `geometry` with its centre moved by minus `origin`, or as it was where a moved value
/// would not be finite.
fn moved_geometry(
    geometry: jstream_protocol::ItemGeometry,
    origin: [f32; 2],
) -> jstream_protocol::ItemGeometry {
    if origin == [0.0, 0.0] {
        return geometry;
    }
    let mut moved = geometry;
    if let Some(center) = jstream_protocol::Vec2::new(
        geometry.center.x.get() - origin[0],
        geometry.center.y.get() - origin[1],
    ) {
        moved.center = center;
    }
    moved
}

/// `geometry` with its centre and size scaled by `[sx, sy]` and its depth and
/// perspective by `mean`, or as it was where a scaled value would not be finite.
fn scaled_geometry(
    geometry: jstream_protocol::ItemGeometry,
    [sx, sy]: [f32; 2],
    mean: f32,
) -> jstream_protocol::ItemGeometry {
    use jstream_protocol::{Finite32, Size, Vec2};
    let finite = |value: Finite32, by: f32| Finite32::new(value.get() * by).unwrap_or(value);
    let mut scaled = geometry;
    if let Some(center) = Vec2::new(geometry.center.x.get() * sx, geometry.center.y.get() * sy) {
        scaled.center = center;
    }
    if let Ok(size) = Size::try_new(
        geometry.size.width.get() * sx,
        geometry.size.height.get() * sy,
    ) {
        scaled.size = size;
    }
    scaled.depth_px = finite(geometry.depth_px, mean);
    scaled.perspective_px = geometry
        .perspective_px
        .map(|perspective| finite(perspective, mean));
    scaled
}

/// Replaces `items` with the layers of `pass`, with the live values in `live` applied,
/// and a moving layer's track sampled at `at` on a canvas of `canvas`. A layer whose
/// image is not cached (a failed or skipped upload), or whose video chain failed this
/// frame, draws nothing. Returns the camera it draws them through, `None` in 2D.
fn fill_items<'a>(
    items: &mut Vec<Item<'a>>,
    (cache, chains): (&'a ResourceCache<GpuKey>, &Chains),
    (shot, pass): (&Shot, &Pass),
    (at, canvas): (MediaTime, FrameSize),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Option<SceneCamera> {
    let size = [canvas.width() as f32, canvas.height() as f32];
    let camera = moved_camera(
        live.camera(pass),
        pass.camera.as_ref(),
        (shot, at, shot.pass_shown(pass)),
        (live, captures),
        chains,
    );
    items.clear();
    items.extend(
        pass.layers
            .iter()
            .filter_map(|layer| layer_item(layer, (cache, chains), shot, (at, size), live, camera)),
    );
    camera
}

/// Puts `pass`'s sky backdrop under `items` when [`draw_sky`] drew it this
/// frame and the pass is seen through `camera`: flat over the canvas and seen through no
/// camera, so it sorts with nothing, has no depth and casts no shadow. Only a scene's
/// colour passes place it; its view depth, shadow maps and reflection leave it out.
fn under_sky<'a>(
    items: &mut Vec<Item<'a>>,
    (cache, chains): (&'a ResourceCache<GpuKey>, &Chains),
    pass: &Pass,
    canvas: FrameSize,
    camera: Option<SceneCamera>,
) {
    if camera.is_none() {
        return;
    }
    for (under, image) in sky_layers(&pass.scene, (cache, chains), canvas)
        .into_iter()
        .enumerate()
    {
        items.insert(under, sky_item(image));
    }
}

/// The layers scene `scene`'s sky backdrop drew this frame at the canvas size, bottom
/// first: the sky a warp aimed ahead cross-fades from while it does, then
/// the sky.
fn sky_layers<'a>(
    scene: &SceneId,
    (cache, chains): (&'a ResourceCache<GpuKey>, &Chains),
    canvas: FrameSize,
) -> Vec<&'a jstream_render::Image> {
    let sized = |key: GpuKey| {
        cache
            .get(&key)
            .filter(|image| (image.width(), image.height()) == (canvas.width(), canvas.height()))
    };
    // The ground goes over the sky, when it was drawn this frame.
    let ground = (chains.grounds_drawn.get(scene) == Some(&cache.frame()))
        .then(|| sized(GpuKey::Ground(scene.clone())))
        .flatten();
    let Some((drawn, left)) = chains.skies_drawn.borrow().get(scene).copied() else {
        return ground.into_iter().collect();
    };
    let frame = Some(cache.frame());
    if drawn != frame {
        return ground.into_iter().collect();
    }
    let leaving = (left == frame)
        .then(|| sized(GpuKey::SkyLeaving(scene.clone())))
        .flatten();
    leaving
        .into_iter()
        .chain(sized(GpuKey::Sky(scene.clone())))
        .chain(ground)
        .collect()
}

/// A sky backdrop's layer as the item under a scene's items: the canvas, whole.
fn sky_item(image: &jstream_render::Image) -> Item<'_> {
    Item {
        image,
        placement: Placement::Legacy(LegacyTransform::IDENTITY),
        crop: Crop::NONE,
        opacity: OPAQUE,
        blend: BlendMode::Normal,
        visible: true,
        camera: None,
        depth_run: 0,
        depth: None,
        occludes: false,
    }
}

/// The item `layer` of a pass draws at `at`, through `camera`, as [`fill_items`] says.
fn layer_item<'a>(
    layer: &Layer,
    (cache, chains): (&'a ResourceCache<GpuKey>, &Chains),
    shot: &Shot,
    (at, size): (MediaTime, [f32; 2]),
    live: &LiveParams,
    camera: Option<SceneCamera>,
) -> Option<Item<'a>> {
    let image = cache.get(&layer.image)?;
    let posed = layer_pose(
        layer,
        (cache, chains),
        shot,
        (at, size),
        (live, Some(image.extent())),
        camera,
    )?;
    // A nested scene placed as the picture it shows mirrored.
    let (placement, crop) = match chains.mirrored.get(&layer.image) {
        Some(&mirror) => mirror_layer((posed.placement, posed.crop), image.extent(), mirror)?,
        None => (posed.placement, posed.crop),
    };
    Some(Item {
        image,
        placement,
        crop,
        opacity: posed.opacity,
        blend: posed.blend,
        visible: true,
        camera,
        depth_run: 0,
        depth: posed.depth,
        occludes: posed.occludes,
    })
}

/// Where [`layer_item`] places `layer` at `at`, through `camera`, whether or not its
/// layer image is there yet: the shadow maps a frame's first model draws read a model's
/// pose through this, before a model with effects has its effects' output (#1674).
struct LayerPose<'a> {
    /// Where it is placed.
    placement: Placement,
    /// What of it is shown.
    crop: Crop,
    /// How opaque it is.
    opacity: f32,
    /// How it blends.
    blend: BlendMode,
    /// A model's own depth layer, as [`Item::depth`] carries it.
    depth: Option<&'a jstream_render::Image>,
    /// Whether that depth occludes other models.
    occludes: bool,
}

/// [`LayerPose`] of `layer`; `None` for a layer that draws nothing at `at`. `extent` is
/// its image's ([`jstream_render::Image::extent`]) when known, which a 3D group's child
/// with a legacy transform is boxed by ([`groups::legacy_box`]); without it such a child
/// has no pose.
fn layer_pose<'a>(
    layer: &Layer,
    (cache, chains): (&'a ResourceCache<GpuKey>, &Chains),
    shot: &Shot,
    (at, size): (MediaTime, [f32; 2]),
    (live, extent): (&LiveParams, Option<(u32, u32)>),
    camera: Option<SceneCamera>,
) -> Option<LayerPose<'a>> {
    if chains.failed(&layer.image) {
        return None;
    }
    // Placed once a composition, however many draws of its scene ask (#1982).
    // Only a 3D group's child is boxed by its image's extent: any other is posed alike
    // with or without it.
    let extent = extent.filter(|_| layer.groups.is_some());
    let key = frame::PoseKey::new(std::ptr::from_ref(layer).addr(), at, size, extent);
    let kept = chains.frame.borrow_mut().pose(&key);
    let posed = match kept {
        Some(posed) => posed,
        None => {
            let posed = layer_posed(layer, shot, (at, size), (live, extent));
            chains.frame.borrow_mut().keep_pose(key, posed);
            posed
        }
    }?;
    // A layer moving through a Move carries no depth of its own.
    if layer.moving.is_some() {
        return Some(LayerPose {
            placement: posed.placement,
            crop: posed.crop,
            opacity: posed.opacity,
            blend: posed.blend,
            depth: None,
            occludes: false,
        });
    }
    // A model's own depth, in a 3D scene, for the cards after it
    // to test and the view depth. Its layer is placed untested: it was drawn behind the
    // scene's other models. The view depth and a scene-depth write still
    // require half opacity, where those passes check.
    // A model the shared pass draws has its depth in the scene target. Its private
    // depth image is never drawn, so carrying it would copy an undefined rectangle
    // the size of the item over the view depth a bloom filter reads.
    let depth = if model_layer_shares(shot, &layer.image, camera) {
        None
    } else {
        match (&layer.boxed, layer.image.boxed_item(), camera) {
            (Some(boxed), Some((scene, item)), Some(_)) if boxed.model => {
                cache.get(&GpuKey::ModelDepth(scene.clone(), item.clone()))
            }
            _ => None,
        }
    };
    let occludes =
        depth.is_some() && layer.blend == BlendMode::Normal && model_occludes(shot, &layer.image);
    Some(LayerPose {
        placement: posed.placement,
        crop: posed.crop,
        opacity: posed.opacity,
        blend: posed.blend,
        depth,
        occludes,
    })
}

/// Where [`layer_pose`] places `layer`, worked out: what depends neither on the camera
/// it is seen through nor on what the frame has drawn so far.
fn layer_posed(
    layer: &Layer,
    shot: &Shot,
    (at, size): (MediaTime, [f32; 2]),
    (live, extent): (&LiveParams, Option<(u32, u32)>),
) -> Option<frame::Posed> {
    if let Some((start, track)) = &layer.moving {
        let elapsed = transition::elapsed_ms(*start, at);
        let by = layer
            .motion
            .offsets(track, elapsed, |item, m| shot.motion_at(item, m, at));
        let sampled = moved_track(
            shot.is_canvas_box(&layer.image),
            &by,
            track.sample(elapsed, size)?,
        );
        return Some(frame::Posed {
            placement: track_placement(shot, &layer.image, sampled.geometry),
            crop: sampled.crop,
            opacity: sampled.opacity,
            blend: sampled.blend,
        });
    }
    let (placement, crop) = live.apply_at(
        &layer.item,
        layer.through.as_ref(),
        (layer.placement, layer.crop),
        at,
    );
    // Its motion moves it on top of its live values.
    let (item, modifiers) = &layer.motion.to;
    let by = shot.motion_at(item, modifiers, at);
    let (placement, crop, opacity) = motion::apply(&by, placement, crop, layer.opacity);
    let (placement, crop) = match &layer.boxed {
        // A model's layer is in the canvas's pixels; it sorts by the model's pose.
        Some(boxed) if boxed.model => match placement {
            Placement::Geometry(geometry) => (Placement::Layer(geometry), Crop::NONE),
            _ => return None,
        },
        Some(boxed) => {
            let geometry = boxed.geometry_of(placement, crop)?;
            (Placement::Geometry(boxed.around(&geometry)?), Crop::NONE)
        }
        None => (placement, crop),
    };
    // A 3D group's child is placed through its groups as they are now, one
    // with a legacy transform as the box it draws.
    let placement = match extent {
        Some(extent) => groups::legacy_box(&layer.groups, placement, crop, extent),
        None => placement,
    };
    let (placement, opacity) =
        groups::place_placement(&layer.groups, (placement, opacity), shot, at, live)?;
    let (placement, opacity) = match &layer.fading {
        Some(fade) => faded(fade, (placement, crop, opacity, layer.blend), at, size)?,
        None => (placement, opacity),
    };
    Some(frame::Posed {
        placement,
        crop,
        opacity,
        blend: layer.blend,
    })
}

/// Whether the model `image` places writes depth: it has an opaque or
/// masked material. A canopy does not stop the hull writing depth. A missing model
/// is treated as solid. A model whose every material is blended only tests.
fn model_occludes(shot: &Shot, image: &GpuKey) -> bool {
    let Some((scene, item)) = image.boxed_item() else {
        return true;
    };
    shot.boxes
        .get(&ChainOwner::Item(scene.clone(), item.clone()))
        .and_then(|boxed| match &boxed.source {
            SourceRef::Frame(id) => shot.frames.get(id),
            _ => None,
        })
        .and_then(|frame| frame.model.as_ref())
        .is_none_or(|shown| {
            shown
                .model
                .materials()
                .iter()
                .any(|material| !matches!(material.alpha_mode, AlphaMode::Blend))
        })
}

/// A show scene item's pose at `at` on a canvas of `size`, on its way in or out by
/// `fade` from where it is fully shown: an item with a box moves by the fade's effect
/// as a transition's item would, any other only fades. `None` when it draws nothing.
fn faded(
    fade: &ShowFade,
    (placement, crop, opacity, blend): (Placement, Crop, f32, BlendMode),
    at: MediaTime,
    size: [f32; 2],
) -> Option<(Placement, f32)> {
    let elapsed = transition::elapsed_ms(fade.start, at);
    match placement {
        Placement::Geometry(geometry) => {
            let whole = Endpoint {
                geometry,
                crop,
                opacity,
                blend,
            };
            let sampled = fade.sample(whole, elapsed, size)?;
            Some((Placement::Geometry(sampled.geometry), sampled.opacity))
        }
        other => {
            let opacity = opacity * fade.shown(elapsed);
            (opacity > 0.0).then_some((other, opacity))
        }
    }
}

/// Another camera a scene's view depth is drawn through, as a shadow map or the mirrored
/// floor pass draws it: the camera, whether only shadow casters are drawn,
/// and the floor its models are cut at.
type DepthFrom = (SceneCamera, bool, Option<f32>);

/// Draws the view depth of `pass`, a 3D scene's composite that its chain reads depth
/// from, into `key`: its cards as `drawn` places them, then each
/// model it shows at least half opaque, posed as its layer is. Returns the camera's view
/// the depth is measured through, or `None` for a camera that can't be seen on the
/// canvas.
///
/// `folded` says the pass's shared models were just drawn into the scene depth, which
/// the caller folds into `key` after this. The opaque and masked
/// primitives of a fully drawn model are there already, so only its blended primitives
/// are drawn here. A faded or additive item wrote no scene depth and is drawn whole.
///
/// # Errors
/// What the compositor reports for drawing into the layer.
fn draw_view_depth(
    compositor: &mut Compositor,
    (cache, chains): (&ResourceCache<GpuKey>, &Chains),
    (shot, pass, drawn): (&Shot, &Pass, &Scene<'_>),
    key: &GpuKey,
    (at, canvas, camera): (MediaTime, FrameSize, SceneCamera),
    (live, from, folded): (&LiveParams, Option<DepthFrom>, bool),
) -> Result<Option<CameraView>, RenderError> {
    let Ok(view) = camera.view(shot.seen_canvas(&pass.scene)) else {
        return Ok(None);
    };
    let Some(target) = cache.get(key) else {
        return Ok(None);
    };
    compositor.render_view_depth(drawn, target)?;
    // Which depth this is: the scene's own, a light's shadow map or a floor's mirror.
    let kind = match from {
        None => DepthKind::View,
        Some((_, true, _)) => DepthKind::Shadow,
        Some((_, false, _)) => DepthKind::Mirror,
    };
    let mut batch: Vec<(jstream_render::ModelDepth<'_>, &jstream_sources::ShownModel)> = Vec::new();
    for DepthModel {
        model,
        shown,
        geometry,
        in_layer,
        item: (scene_id, item_id),
        opacity,
        blend,
        ..
    } in depth_models(
        (cache, chains),
        (shot, pass),
        (at, canvas, camera),
        live,
        kind,
    ) {
        // Through the scene's own camera, a model whose depth layer its item carries is
        // already there: `render_view_depth` wrote that layer, as the pass tests it.
        if from.is_none() && in_layer {
            continue;
        }
        // What the shared pass wrote of it into the scene depth is not drawn again.
        let in_scene_depth = folded
            && opacity >= 1.0
            && blend == BlendMode::Normal
            && model_shares(
                shot,
                &ChainOwner::Item(scene_id.clone(), item_id.clone()),
                Some(camera),
            );
        if in_scene_depth && !model.has_blended() {
            continue;
        }
        // A batch draws after every pose it holds is written, so another pose of a model
        // already in it draws what is there first.
        if shown.pose.is_some()
            && batch.iter().any(|(drawn, other)| {
                drawn.draw.model.same_upload(model) && !std::ptr::eq(*other, shown)
            })
        {
            draw_depth_batch(compositor, &mut batch, target)?;
        }
        pose((compositor, chains), model, shown);
        #[cfg(test)]
        match from {
            None => chains
                .scene_model_draws
                .set(chains.scene_model_draws.get() + 1),
            Some((_, false, Some(_))) => chains
                .mirror_depth_draws
                .set(chains.mirror_depth_draws.get() + 1),
            Some(_) => {}
        }
        let draw = jstream_render::ModelDraw {
            model,
            geometry,
            camera: Some(from.map_or(camera, |(from, _, _)| from)),
            lighting: shown.lighting,
            lights: None,
            shadows: &[],
            environment: None,
            floor: from.and_then(|(_, _, floor)| floor),
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        };
        // A light's shadow map keeps a caster's fragments by a hash of their alpha and
        // its item's opacity, so glass and a faded model cast a partial shadow.
        // A floor's mirror keeps every fragment that
        // shows, so faint glass is reflected.
        let alpha = match kind {
            DepthKind::View => jstream_render::DepthAlpha::Half,
            DepthKind::Shadow => jstream_render::DepthAlpha::Hashed { opacity },
            DepthKind::Mirror => jstream_render::DepthAlpha::Seen,
        };
        batch.push((
            jstream_render::ModelDepth {
                draw,
                blended_only: in_scene_depth,
                alpha,
            },
            shown,
        ));
    }
    // Every model in one pass and one submit, not one a model (#1983).
    draw_depth_batch(compositor, &mut batch, target)?;
    // The scene's ground, where it drew one this frame: through its own
    // camera only, as a shadow map's casters and the mirror's view don't include it.
    if from.is_none() && chains.grounds_drawn.get(&pass.scene) == Some(&cache.frame()) {
        draw_ground_depth(
            compositor,
            (shot, cache, chains),
            &pass.scene,
            (at, camera),
            live,
            target,
        )?;
    }
    Ok(Some(view))
}

/// Max-blends scene `scene`'s ground into `target`, its view depth through `camera`,
/// at its environment light item's opacity; nothing for a scene without a
/// ground.
///
/// # Errors
/// What the compositor reports for the draw.
fn draw_ground_depth(
    compositor: &mut Compositor,
    (shot, cache, chains): (&Shot, &ResourceCache<GpuKey>, &Chains),
    scene: &SceneId,
    (at, camera): (MediaTime, SceneCamera),
    live: &LiveParams,
    target: &jstream_render::Image,
) -> Result<(), RenderError> {
    let (Some((placed, light, sky)), _) = first_environment(shot, scene) else {
        return Ok(());
    };
    let Some(plane) = sky.ground_plane else {
        return Ok(());
    };
    let (_, _, opacity) = environment_at((shot, cache, chains), (placed, light, sky), at, live);
    compositor.draw_ground_depth(
        &jstream_render::GroundDraw {
            surface: ground_surface(plane.surface),
            height_px: plane.height_px,
            scale_px: plane.scale_px,
            fade_px: plane.fade_px,
            tint: Color::WHITE,
            opacity,
            time_s: 0.0,
            hazes: sky.backdrop,
            camera,
            lights: &[],
            shadows: &[],
            environment: None,
            mirror: None,
        },
        target,
    )
}

/// Draws `batch`, the models [`draw_view_depth`] gathered, into `target` together and
/// empties it.
///
/// # Errors
/// What the compositor reports for drawing into the layer.
fn draw_depth_batch(
    compositor: &mut Compositor,
    batch: &mut Vec<(jstream_render::ModelDepth<'_>, &jstream_sources::ShownModel)>,
    target: &jstream_render::Image,
) -> Result<(), RenderError> {
    if batch.is_empty() {
        return Ok(());
    }
    let models: Vec<_> = batch.drain(..).map(|(model, _)| model).collect();
    compositor.draw_models_depth(&models, target)
}

/// The layers of scene `id`'s surface buffer, in the order
/// [`jstream_render::Compositor::draw_model_surface`] takes them.
fn surface_keys(id: &SceneId) -> [GpuKey; 3] {
    [0, 1, 2].map(|n| GpuKey::Surface(id.clone(), n))
}

/// Draws `pass`'s surface buffer, a 3D scene's whose chain
/// reflects what is on screen: cleared, then each model its view depth holds, through
/// `camera`, the nearest kept. A model lit by the scene that doesn't opt out of
/// reflections is shaded with the scene's `lights`, sky and probe, as its layer was, so
/// the pass knows the environment's reflection it may replace; any other only covers
/// what is behind it. Returns its keys, or `None` when its layers aren't there.
///
/// # Errors
/// What the compositor reports for drawing into the layers.
/// The keys of the three layers a model item's surface is drawn into with its layer.
fn model_surface_keys(scene: &SceneId, item: &ItemId) -> [GpuKey; 3] {
    [0, 1, 2].map(|n| GpuKey::ModelSurface(scene.clone(), item.clone(), n))
}

fn draw_surface(
    compositor: &mut Compositor,
    (cache, chains): (&ResourceCache<GpuKey>, &Chains),
    (shot, pass): (&Shot, &Pass),
    (at, canvas, camera): (MediaTime, FrameSize, SceneCamera),
    (lights, live): (&[jstream_render::SceneLight], &LiveParams),
) -> Result<Option<[GpuKey; 3]>, RenderError> {
    let keys = surface_keys(&pass.scene);
    let [Some(normal), Some(brdf), Some(reflected)] = keys.each_ref().map(|key| cache.get(key))
    else {
        return Ok(None);
    };
    let targets = [normal, brdf, reflected];
    // The models the shared pass wrote into the buffer as it shaded them,
    // when it wrote it: the buffer holds them already.
    let shared = chains.shared_surface.get(&pass.scene);
    // Only a model that reflects its scene has a surface: one that doesn't, in front, is
    // nearer in the view depth, which the pass checks.
    let models: Vec<_> = depth_models(
        (cache, chains),
        (shot, pass),
        (at, canvas, camera),
        live,
        DepthKind::View,
    )
    .into_iter()
    .filter(|drawn| drawn.shown.lighting == Lighting::Scene && drawn.shown.reflections)
    .filter(|drawn| !shared.is_some_and(|written| written.contains(drawn.item.1)))
    .collect();
    if shared.is_some() {
        // The rest (a faded or additive item of the pass, a model with its own layer)
        // go in only where they are nearer than what the pass wrote.
        if models.is_empty() {
            return Ok(Some(keys));
        }
        compositor.seed_surface(targets)?;
    } else if let [only] = models.as_slice() {
        // One model alone, its surface drawn with its layer this frame at the buffer's
        // size: merging it would copy it, so its own layers are the buffer.
        let (scene, item) = only.item;
        let own = model_surface_keys(scene, item);
        let fits = own
            .each_ref()
            .map(|key| cache.get(key))
            .iter()
            .all(|layer| {
                layer.is_some_and(|layer| {
                    (layer.width(), layer.height()) == (targets[0].width(), targets[0].height())
                })
            });
        if fits && chains.surfaced.contains(&(scene.clone(), item.clone())) {
            return Ok(Some(own));
        }
        compositor.clear_surface(targets)?;
    } else {
        compositor.clear_surface(targets)?;
    }
    // Their draws are one batch, its merges each submitted in their place.
    compositor.begin_model_surfaces();
    let drawn = draw_surface_models(
        compositor,
        (cache, chains),
        (shot, pass),
        (at, camera),
        (lights, live),
        (models, targets),
    );
    compositor.end_model_surfaces();
    drawn.map(|()| Some(keys))
}

/// Draws `models` into `targets`, `pass`'s surface buffer, for [`draw_surface`]: each
/// one's surface drawn with its layer this frame merged, any other drawn again.
fn draw_surface_models(
    compositor: &mut Compositor,
    (cache, chains): (&ResourceCache<GpuKey>, &Chains),
    (shot, pass): (&Shot, &Pass),
    (at, camera): (MediaTime, SceneCamera),
    (lights, live): (&[jstream_render::SceneLight], &LiveParams),
    (models, targets): (Vec<DepthModel<'_>>, [&jstream_render::Image; 3]),
) -> Result<(), RenderError> {
    for drawn in models {
        // Its surface drawn with its layer this frame, merged; else drawn again here.
        let (scene, item) = drawn.item;
        let layers = model_surface_keys(scene, item).map(|key| cache.get(&key));
        if let (true, [Some(normal), Some(brdf), Some(reflected)]) = (
            chains.surfaced.contains(&(scene.clone(), item.clone())),
            layers,
        ) {
            // Whatever its size: one drawn with fewer pixels than the canvas is spread
            // over the buffer.
            compositor.merge_model_surface([normal, brdf, reflected], targets)?;
            continue;
        }
        let shown = drawn.shown;
        pose((compositor, chains), drawn.model, shown);
        let reflects = shown.lighting == Lighting::Scene && shown.reflections;
        let environment = reflects
            .then(|| scene_environment((shot, cache, chains), &pass.scene, at, live).0)
            .flatten();
        let probe = reflects
            .then(|| {
                probes::lookup(
                    (cache, chains),
                    shot,
                    &pass.scene,
                    probes::centre_of(drawn.geometry),
                    (at, live),
                )
            })
            .flatten();
        // Its live texture and its materials' drives, as its layer was drawn with.
        let (textures, reflection) = model_maps(shot, cache, drawn.source, shown);
        let (drives, driving) = model_drives((shot, chains), item, at);
        #[cfg(test)]
        chains
            .scene_model_draws
            .set(chains.scene_model_draws.get() + 1);
        compositor.draw_model_surface(
            &jstream_render::ModelDraw {
                model: drawn.model,
                geometry: drawn.geometry,
                camera: Some(camera),
                lighting: shown.lighting,
                lights: reflects.then_some(lights),
                shadows: &[],
                environment,
                floor: None,
                materials: &drives[..driving],
                textures: &textures,
                reflection: reflection.filter(|_| reflects),
                probe,
            },
            targets,
        )?;
    }
    Ok(())
}

/// The models `pass` shows that write a view depth at `at`, each with what it shows and
/// where its item places it through `camera`: every model whose layer is drawn this
/// frame at least half opaque, as a card writes depth; for a shadow map or a floor's
/// mirror (`kind`) every model drawn at all, and for a shadow map only those
/// that cast shadows. The flag is whether its item carries the
/// model's depth layer ([`Item::depth`]), drawn with it through `camera`.
fn depth_models<'a>(
    (cache, chains): (&ResourceCache<GpuKey>, &'a Chains),
    (shot, pass): (&'a Shot, &'a Pass),
    (at, canvas, camera): (MediaTime, FrameSize, SceneCamera),
    live: &LiveParams,
    kind: DepthKind,
) -> Vec<DepthModel<'a>> {
    let size = [canvas.width() as f32, canvas.height() as f32];
    let mut models = Vec::new();
    for layer in &pass.layers {
        if !layer.boxed.is_some_and(|boxed| boxed.model) {
            continue;
        }
        // A model's layer, or its effects' output over it: either is posed as the model.
        let Some((scene_id, item_id)) = layer.image.boxed_item() else {
            continue;
        };
        // A model under half opaque leaves the view depth to what is behind it, as a
        // card does. Its pose doesn't wait for its layer: a model with effects has its
        // effects' output only once its chain has run, after the first model of the
        // frame drew the shadow maps (#1674).
        let Some(item) = layer_pose(
            layer,
            (cache, chains),
            shot,
            (at, size),
            (live, None),
            Some(camera),
        ) else {
            continue;
        };
        let Placement::Layer(geometry) = item.placement else {
            continue;
        };
        // A shadow map and a floor's mirror take a fainter one too, as much as it shows.
        let least = if kind == DepthKind::View {
            0.5
        } else {
            f32::MIN_POSITIVE
        };
        if item.opacity < least {
            continue;
        }
        let Some(source) = shot
            .box_of(scene_id, item_id)
            .and_then(|boxed| match &boxed.source {
                SourceRef::Frame(source) => Some(source),
                _ => None,
            })
        else {
            continue;
        };
        let (Some(model), Some(shown)) = (
            chains.model(source),
            shot.frames
                .get(source)
                .and_then(|frame| frame.model.as_ref()),
        ) else {
            continue;
        };
        // A shadow map leaves out a model that casts none.
        if kind == DepthKind::Shadow && !shown.casts_shadows {
            continue;
        }
        models.push(DepthModel {
            item: (scene_id, item_id),
            model,
            shown,
            geometry,
            in_layer: item.depth.is_some(),
            source,
            opacity: item.opacity,
            blend: item.blend,
        });
    }
    models
}

/// Which view depth [`depth_models`] lists the models of.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DepthKind {
    /// The scene's own through its camera: a model at least half opaque.
    View,
    /// A light's shadow map: a model that casts shadows, at any opacity, which a hash
    /// turns into how much of a shadow it casts.
    Shadow,
    /// A floor's mirror: a model at any opacity, as faint as it shows.
    Mirror,
}

/// A model [`depth_models`] lists: its upload and what it shows, where its item places
/// it, whether its item carries its depth layer, and its source.
struct DepthModel<'a> {
    /// Its item, by the scene its layer's key names.
    item: (&'a SceneId, &'a ItemId),
    model: &'a jstream_render::GpuModel,
    shown: &'a jstream_sources::ShownModel,
    geometry: ItemGeometry,
    in_layer: bool,
    source: &'a SourceId,
    /// Its item's opacity and blend, as [`layer_pose`] gives them.
    opacity: f32,
    blend: BlendMode,
}

/// `base`, a pass's camera with its live camera applied, moved by its family's camera
/// motion and follow camera at `at`, for a pass first shown at `shown`,
/// turned by its family's live aim, and framed on its box where its scene is
/// a nested 3D scene with pixels of its own ([`Lens`]).
fn moved_camera(
    base: Option<SceneCamera>,
    planned: Option<&PassCamera>,
    (shot, at, shown): (&Shot, MediaTime, Option<MediaTime>),
    (live, captures): (&LiveParams, &dyn Captures),
    chains: &Chains,
) -> Option<SceneCamera> {
    // Worked out once a composition, however many draws of the pass ask (#1982).
    let key = frame::CameraKey {
        planned: planned.map_or(0, |planned| std::ptr::from_ref(planned).addr()),
        base,
        at,
        shown,
    };
    if let Some(camera) = chains.frame.borrow_mut().camera(&key) {
        return camera;
    }
    let camera = moved_camera_now(base, planned, (shot, at, shown), (live, captures), chains);
    // A nested 3D scene with pixels of its own is seen through it in its box.
    let camera = match planned.and_then(|planned| shot.lens(&planned.scene)) {
        Some(lens) => camera.map(|camera| lens.apply(camera)),
        None => camera,
    };
    chains.frame.borrow_mut().keep_camera(key, camera);
    camera
}

/// `camera`, which nested pass `pass` was drawn through, as its scene's own camera is:
/// without the lens that framed it on its box, for what reports the cameras
/// the frame drew.
fn unlensed(shot: &Shot, pass: &Pass, camera: Option<SceneCamera>) -> Option<SceneCamera> {
    match shot.lens(&pass.scene) {
        Some(lens) if pass.camera.is_some() => camera.map(|camera| lens.undo(camera)),
        _ => camera,
    }
}

/// [`moved_camera`], worked out.
fn moved_camera_now(
    base: Option<SceneCamera>,
    planned: Option<&PassCamera>,
    (shot, at, shown): (&Shot, MediaTime, Option<MediaTime>),
    (live, captures): (&LiveParams, &dyn Captures),
    chains: &Chains,
) -> Option<SceneCamera> {
    // A family whose camera glides through a Move draws the Move's camera.
    let base = match planned.and_then(|camera| camera.glide.as_deref()) {
        Some(glide) => glide.camera(at).or(base)?,
        None => base?,
    };
    // An editor's view of the scene is drawn as it is: what moves the scene's
    // camera doesn't move it.
    if let Some(view) = live.view_of(planned) {
        return Some(view);
    }
    let moved = match planned.and_then(|camera| camera.moves.as_deref()) {
        Some(moves) => moves.apply(
            base,
            (at, shown),
            shot.canvas,
            captures,
            &mut chains.cameras(),
            (live.zooms(&moves.family), shot.audio()),
        ),
        None => base,
    };
    let aimed = match planned {
        Some(planned) => live.aimed(&planned.family, moved, at),
        None => moved,
    };
    // A camera that rides with a 3D group is turned and moved inside it, then placed
    // through the group as it is now.
    let placed = match planned.and_then(|planned| planned.anchor.as_deref()) {
        Some(anchor) => groups::place_camera_at(anchor, aimed, shot, at, live),
        None => aimed,
    };
    // A pilot puts it where the pilot's eye is, looking where the pilot looks.
    let placed = match planned {
        Some(planned) => live.piloted(&planned.family, placed, at),
        None => placed,
    };
    // Then it focuses on what is at the frame's centre, when it autofocuses:
    // measured once per frame time, however many items draw through it.
    Some(match planned {
        Some(planned) if placed.autofocus => {
            chains.cameras().autofocus(&planned.family, placed, at, || {
                centre_distance(shot, &planned.family, placed, at)
            })
        }
        _ => placed,
    })
}

/// The opacity under which autofocus sees through an item: mostly faded, it shows more of
/// what is behind it than of itself.
const MIN_FOCUS_OPACITY: f32 = 0.5;

/// How far along `camera`'s viewing axis the nearest item that the passes of scene family
/// `family` draw meets it (the program's, a mix's, the show scene's, or a chain phase's,
/// which draws a scene with a video chain), at `at` with each item's motion: what autofocus focuses on.
/// An item placed through a 3D group, one blended onto what is
/// behind it (any blend mode but `normal`), or one under [`MIN_FOCUS_OPACITY`], is
/// passed over, since none of them hides what is behind it; a model is met at the surface it draws, and a model whose
/// mesh this frame doesn't have, or whose search isn't built yet, isn't met. `None` when
/// the axis meets none.
fn centre_distance(
    shot: &Shot,
    family: &SceneId,
    camera: SceneCamera,
    at: MediaTime,
) -> Option<f64> {
    let view = camera.view(shot.canvas).ok()?;
    let (origin, forward) = (view.position(), view.axes()[2]);
    let mut nearest: Option<f64> = None;
    // A scene with a video chain is drawn by a chain phase's pass, not the program's.
    let chain_passes = shot.chain_steps.iter().filter_map(|step| match step {
        ChainStep::Pass(pass) => Some(&**pass),
        ChainStep::Run(_) | ChainStep::Box(_) => None,
    });
    for pass in shot.drawn_passes().chain(chain_passes) {
        if pass.camera.as_ref().is_none_or(|c| c.family != *family) {
            continue;
        }
        for layer in pass.layers.iter().filter(|layer| layer.groups.is_none()) {
            let (item, modifiers) = &layer.motion.to;
            let by = shot.motion_at(item, modifiers, at);
            let (placement, _, opacity) =
                motion::apply(&by, layer.placement, layer.crop, layer.opacity);
            let (Placement::Geometry(geometry) | Placement::Layer(geometry)) = placement else {
                continue;
            };
            // Only what hides what is behind it is focused on: a see-through item, one
            // blended onto what is behind (a glow or a hologram added on), or mostly
            // faded, is passed over, so it can't pull the focus off the scene behind it.
            if layer.blend != BlendMode::Normal || opacity < MIN_FOCUS_OPACITY {
                continue;
            }
            let met = if layer.boxed.is_some_and(|boxed| boxed.model) {
                shot.shown_model(&layer.image)
                    .and_then(|shown| model_distance(shown, geometry, &view))
            } else {
                crate::follow::ray_meets(origin, forward, geometry.corners_in_scene())
            };
            if let Some(t) = met {
                nearest = Some(nearest.map_or(t, |n| n.min(t)));
            }
        }
    }
    nearest
}

/// Each item scene family `family`'s passes draw, once, placed as it is drawn at `at`:
/// through its 3D groups, with its motion and live values, and not faded out. `f` gets
/// the pass, the layer, its geometry and the model it draws, if it is a model.
fn each_placed<'s>(
    shot: &'s Shot,
    family: &SceneId,
    at: MediaTime,
    live: &LiveParams,
    mut f: impl FnMut(&'s Pass, &'s Layer, ItemGeometry, Option<&'s ShownModel>),
) {
    let chain_passes = shot.chain_steps.iter().filter_map(|step| match step {
        ChainStep::Pass(pass) => Some(&**pass),
        ChainStep::Run(_) | ChainStep::Box(_) => None,
    });
    let mut seen = BTreeSet::new();
    for pass in shot.drawn_passes().chain(chain_passes) {
        if pass.camera.as_ref().is_none_or(|c| c.family != *family) {
            continue;
        }
        for layer in &pass.layers {
            if !seen.insert(&layer.item) {
                continue;
            }
            let model = if layer.boxed.is_some_and(|boxed| boxed.model) {
                let Some(shown) = shot.shown_model(&layer.image) else {
                    continue;
                };
                Some(shown)
            } else {
                None
            };
            let (placement, crop) = live.apply_at(
                &layer.item,
                layer.through.as_ref(),
                (layer.placement, layer.crop),
                at,
            );
            let (item, modifiers) = &layer.motion.to;
            let by = shot.motion_at(item, modifiers, at);
            let (placement, _, opacity) = motion::apply(&by, placement, crop, layer.opacity);
            let Some((placement, opacity)) =
                groups::place_placement(&layer.groups, (placement, opacity), shot, at, live)
            else {
                continue;
            };
            let (Placement::Geometry(geometry) | Placement::Layer(geometry)) = placement else {
                continue;
            };
            // Faded out, it isn't there.
            if opacity <= 0.0 {
                continue;
            }
            f(pass, layer, geometry, model);
        }
    }
}

/// The map from `bounds`' space into the scene that `geometry` places them by, with no
/// view: a model's, or a flat item's own box. `None` for a placement that isn't valid.
fn placed_map(
    geometry: ItemGeometry,
    bounds: jstream_protocol::SolidBounds,
) -> Option<impl Fn([f64; 3]) -> [f64; 3] + Copy> {
    let solid = geometry.solid(bounds, None).ok()?;
    // Without a view, a solid maps a model point into the scene less the item's centre
    // in x and y, as `model_distance` reads it.
    let centre = [
        f64::from(geometry.center.x.get()),
        f64::from(geometry.center.y.get()),
        0.0,
    ];
    Some(move |p: [f64; 3]| {
        let seen = solid.in_view(p.map(|v| v as f32));
        [0, 1, 2].map(|i| seen[i] + centre[i])
    })
}

/// What a walking pilot of scene family `family` collides with at `at`
/// ([`crate::pilot::world`]) in the scene box `near`: the ground of the family's scene,
/// and the surface of each model its passes draw near it, placed as it is drawn. Flat
/// items don't block.
pub(crate) fn pilot_world(
    shot: &Shot,
    (family, near): (&SceneId, ([f64; 3], [f64; 3])),
    at: MediaTime,
    live: &LiveParams,
) -> crate::pilot::world::World {
    let mut world = crate::pilot::world::World::default();
    each_placed(shot, family, at, live, |pass, _, geometry, model| {
        if world.ground.is_none()
            && let (Some((_, _, sky)), _) = first_environment(shot, &pass.scene)
            && let Some(plane) = sky.ground_plane
        {
            world.ground = Some(f64::from(plane.height_px));
        }
        let Some(shown) = model else {
            return;
        };
        let bounds = shown.model.bounds();
        let solid_bounds = jstream_protocol::SolidBounds {
            min: bounds.min,
            max: bounds.max,
        };
        let Some(map) = placed_map(geometry, solid_bounds) else {
            return;
        };
        let Some(boxed) = crate::pilot::world::Solid::of(bounds.min, bounds.max, map) else {
            return;
        };
        if !boxed.overlaps(near) {
            return;
        }
        if !model_triangles(&shown.model, &map, near, &mut world.triangles) {
            // Its surface isn't searchable yet: its box, unless the pilot is in it.
            let middle = [0, 1, 2].map(|i| (near.0[i] + near.1[i]) / 2.0);
            if boxed.push(middle, 0.0).is_none() {
                world.solids.push(boxed);
            }
        }
    });
    world
}

/// The boxes, in the scene, of the items in `items` that scene family `family`'s passes
/// draw at `at`, placed as they are drawn: a model's around its bounds, a flat item's
/// its own rectangle. What a pilot uses and walks into ([`crate::pilot::Pilots::interact`]).
pub(crate) fn pilot_items(
    shot: &Shot,
    family: &SceneId,
    at: MediaTime,
    live: &LiveParams,
    items: &BTreeSet<ItemId>,
) -> Vec<(ItemId, crate::pilot::world::Solid)> {
    let mut out = Vec::new();
    if items.is_empty() {
        return out;
    }
    each_placed(shot, family, at, live, |_, layer, geometry, model| {
        if !items.contains(&layer.item) {
            return;
        }
        let (min, max) = match model {
            Some(shown) => {
                let b = shown.model.bounds();
                (b.min, b.max)
            }
            None => {
                let (w, h) = (geometry.size.width.get(), geometry.size.height.get());
                ([-w / 2.0, -h / 2.0, 0.0], [w / 2.0, h / 2.0, 0.0])
            }
        };
        let Some(map) = placed_map(geometry, jstream_protocol::SolidBounds { min, max }) else {
            return;
        };
        if let Some(solid) = crate::pilot::world::Solid::of(min, max, map) {
            out.push((layer.item.clone(), solid));
        }
    });
    out
}

/// Appends to `out` the triangles of `model`, in its rest pose, that `map` (from the
/// model's space to the scene, affine) places in the scene box `near`, in the scene.
/// `false` when the model's surface isn't searchable yet, or `map` can't be inverted.
fn model_triangles(
    model: &Arc<jstream_media::model::Model>,
    map: &impl Fn([f64; 3]) -> [f64; 3],
    (min, max): ([f64; 3], [f64; 3]),
    out: &mut Vec<crate::pilot::world::Triangle>,
) -> bool {
    let origin = map([0.0; 3]);
    let columns = [0, 1, 2].map(|axis| {
        let mut p = [0.0; 3];
        p[axis] = 1.0;
        let to = map(p);
        [0, 1, 2].map(|i| to[i] - origin[i])
    });
    let Some(inverse) = invert(columns) else {
        return false;
    };
    // The scene box's corners in the model's space, and the box around them.
    let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
    for corner in 0..8 {
        let p = [0, 1, 2].map(|i| {
            if corner & (1 << i) == 0 {
                min[i]
            } else {
                max[i]
            }
        });
        let rel = [0, 1, 2].map(|i| p[i] - origin[i]);
        let m = [0, 1, 2].map(|r| (0..3).map(|k| inverse[r][k] * rel[k]).sum::<f64>());
        for i in 0..3 {
            lo[i] = lo[i].min(m[i]);
            hi[i] = hi[i].max(m[i]);
        }
    }
    let mut found = Vec::new();
    if !model.triangles_in((lo, hi), &mut found) {
        return false;
    }
    out.extend(
        found
            .into_iter()
            .map(|t| t.map(|corner| map(corner.map(f64::from)))),
    );
    true
}

/// How far along `view`'s viewing axis the surface the model `shown` draws, placed by
/// `geometry`, first meets it: the axis carried into the model's own space
/// through the inverse of the map that places it, met against its triangles as posed
/// now. `None` when it meets none, or the placement can't be inverted (a model scaled
/// flat).
fn model_distance(shown: &ShownModel, geometry: ItemGeometry, view: &CameraView) -> Option<f64> {
    let model = &shown.model;
    let bounds = model.bounds();
    let bounds = jstream_protocol::SolidBounds {
        min: bounds.min,
        max: bounds.max,
    };
    // Without a view, a solid maps a model point into the scene less the item's centre
    // in x and y; a billboard is first turned to face the camera, as it draws.
    let solid = geometry.facing(view).solid(bounds, None).ok()?;
    let centre = [
        f64::from(geometry.center.x.get()),
        f64::from(geometry.center.y.get()),
        0.0,
    ];
    let at = |p: [f32; 3]| {
        let seen = solid.in_view(p);
        [0, 1, 2].map(|i| seen[i] + centre[i])
    };
    let origin = at([0.0; 3]);
    let unit = |axis: usize| {
        let mut p = [0.0f32; 3];
        p[axis] = 1.0;
        let to = at(p);
        [0, 1, 2].map(|i| to[i] - origin[i])
    };
    let columns = [unit(0), unit(1), unit(2)];
    let inverse = invert(columns)?;
    let camera = view.position();
    let forward = view.axes()[2];
    let from = [0, 1, 2].map(|i| camera[i] - origin[i]);
    let into = |v: [f64; 3]| {
        [0, 1, 2].map(|r| inverse[r][0] * v[0] + inverse[r][1] * v[1] + inverse[r][2] * v[2])
    };
    // The map takes the model-space direction back to the unit `forward`, so the hit's
    // parameter is its distance along the viewing axis in scene pixels; as for a box
    // (`follow::ray_meets`), a surface must be more than 1 px ahead to be met. Which side
    // of a face is its front is decided in the model's own space, so a placement that
    // mirrors the model (a flip) changes nothing: it still draws its outward faces.
    let palette = shown.pose.as_deref();
    model.ray_hit(into(from), into(forward), palette, 1.0)
}

/// The determinant of the matrix whose columns are `c`.
fn determinant(c: [[f64; 3]; 3]) -> f64 {
    c[0][0] * (c[1][1] * c[2][2] - c[2][1] * c[1][2])
        - c[1][0] * (c[0][1] * c[2][2] - c[2][1] * c[0][2])
        + c[2][0] * (c[0][1] * c[1][2] - c[1][1] * c[0][2])
}

/// The inverse, by rows, of the matrix whose columns are `c`; `None` when it is
/// singular.
fn invert(c: [[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = determinant(c);
    if !(det.is_finite() && det.abs() > 1e-12) {
        return None;
    }
    // m[r][k] = c[k][r]; the inverse is the adjugate over the determinant.
    let m = |r: usize, k: usize| c[k][r];
    let cof = |r: usize, k: usize| {
        let (r1, r2) = ((r + 1) % 3, (r + 2) % 3);
        let (k1, k2) = ((k + 1) % 3, (k + 2) % 3);
        m(r1, k1) * m(r2, k2) - m(r1, k2) * m(r2, k1)
    };
    Some([0, 1, 2].map(|r| [0, 1, 2].map(|k| cof(k, r) / det)))
}

/// Where a transition track of `image` is placed at `geometry`: a model's layer,
/// already in the canvas's pixels, flat, and anything else in its box.
fn track_placement(shot: &Shot, image: &GpuKey, geometry: ItemGeometry) -> Placement {
    if shot.is_model_box(image) {
        Placement::Layer(geometry)
    } else {
        Placement::Geometry(geometry)
    }
}

/// A track's sampled endpoint moved by `by`, its item's motion. A canvas-space layer
/// stays over the canvas: its item moves inside it ([`draw_box`]), so only
/// the layer's opacity takes the motion here.
fn moved_track(canvas_box: bool, by: &jstream_anim::Offsets, sampled: Endpoint) -> Endpoint {
    if canvas_box {
        Endpoint {
            opacity: motion::opacity_of(by, sampled.opacity),
            ..sampled
        }
    } else {
        motion::apply_endpoint(by, sampled)
    }
}

/// `track`, drawing `key`, sampled `elapsed_ms` into its transition at `at` on a canvas
/// of `size`, moved by its motion modifiers: an end that is a 3D group's child
/// is placed as the child is now, through its groups' live values and motion, with its
/// own modifiers in its group's space ([`groups::resolved_track`]); any
/// other end's modifiers move the sampled box. `None` when it draws nothing then.
fn sample_track(
    shot: &Shot,
    (key, track, moved, ends): (&GpuKey, &Track, &TrackMotion, &TrackGroups),
    (elapsed_ms, size): (f32, [f32; 2]),
    at: MediaTime,
    live: &LiveParams,
) -> Option<jstream_render::transition::Endpoint> {
    let canvas_box = shot.is_canvas_box(key);
    let resolved;
    let track = if ends.is_none() {
        track
    } else {
        resolved = groups::resolved_track(track, (ends, moved), canvas_box, shot, at, live)?;
        &resolved
    };
    let by = moved.offsets_on(track, elapsed_ms, ends.ungrouped(), |item, m| {
        shot.motion_at(item, m, at)
    });
    Some(moved_track(
        canvas_box,
        &by,
        track.sample(elapsed_ms, size)?,
    ))
}

/// Whether any of `links` has motion modifiers, which move its children each frame.
fn links_move(links: Option<&[GroupLink]>) -> bool {
    links.is_some_and(|links| links.iter().any(|link| !link.motion.is_still()))
}

/// Replaces `items` with `transition`'s tracks sampled at `at`, in drawing order. A
/// track that draws nothing then, or whose image is not cached, is left out.
fn fill_tracks<'a>(
    items: &mut Vec<Item<'a>>,
    (cache, chains): (&'a ResourceCache<GpuKey>, &Chains),
    (shot, transition): (&Shot, &Transitioning),
    canvas: FrameSize,
    at: MediaTime,
    (live, captures): (&LiveParams, &dyn Captures),
) {
    let elapsed = transition::elapsed_ms(transition.start, at);
    let size = [canvas.width() as f32, canvas.height() as f32];
    let cameras = moving_cameras((shot, transition), chains, at, (live, captures));
    items.clear();
    items.extend(
        transition
            .tracks
            .iter()
            .filter_map(|(key, track, seen, moved, groups)| {
                if chains.failed(key) {
                    return None;
                }
                let sampled =
                    sample_track(shot, (key, track, moved, groups), (elapsed, size), at, live)?;
                Some(Item {
                    image: cache.get(key)?,
                    placement: track_placement(shot, key, sampled.geometry),
                    crop: sampled.crop,
                    opacity: sampled.opacity,
                    blend: sampled.blend,
                    visible: true,
                    camera: transition.camera(&cameras, (key, track, *seen), elapsed),
                    // A stinger's items sort on their own, over the scenes under them.
                    depth_run: transition.cameras.depth_run(track, *seen),
                    depth: None,
                    occludes: false,
                })
            }),
    );
    // The sky backdrops of its ends under every track, the one it leaves
    // first, as [`draw_transition_skies`] drew them this frame.
    let (from, to) = &transition.skies;
    let skies = [
        from.as_ref().filter(|from| Some(*from) != to.as_ref()),
        to.as_ref(),
    ];
    let mut under = 0;
    for scene in skies.into_iter().flatten() {
        for image in sky_layers(scene, (cache, chains), canvas) {
            items.insert(under, sky_item(image));
            under += 1;
        }
    }
}

/// Draws the sky backdrops of `transition`'s ends at `at`, for
/// [`fill_tracks`] to place under its tracks: each through the camera its end's tracks
/// are seen through, the one it shows fading in over the transition's time and the one
/// it leaves fading out, or staying whole under the one it shows when that has a sky
/// too, so a Move between two scenes with the same sky shows it throughout.
///
/// # Errors
/// What the compositor reports for a layer or a draw.
fn draw_transition_skies(
    compositor: &mut Compositor,
    (cache, chains): (&mut ResourceCache<GpuKey>, &mut Chains),
    (shot, transition): (&Shot, &Transitioning),
    (at, canvas): (MediaTime, FrameSize),
    (live, captures): (&LiveParams, &dyn Captures),
) -> Result<(), RenderError> {
    let (from, to) = &transition.skies;
    let from = from.as_ref().filter(|from| Some(*from) != to.as_ref());
    let backdrop = |scene: Option<&SceneId>| {
        scene.is_some_and(|scene| {
            first_environment(shot, scene)
                .0
                .is_some_and(|(_, _, sky)| sky.backdrop)
        })
    };
    let grounded = |scene: Option<&SceneId>| {
        scene.is_some_and(|scene| {
            first_environment(shot, scene)
                .0
                .is_some_and(|(_, _, sky)| sky.ground_plane.is_some())
        })
    };
    if !backdrop(from) && !backdrop(to.as_ref()) && !grounded(from) && !grounded(to.as_ref()) {
        return Ok(());
    }
    let elapsed = transition::elapsed_ms(transition.start, at);
    let cameras = moving_cameras((shot, transition), chains, at, (live, captures));
    // Each end's ground fades as its sky does: the one it leaves stays whole
    // under one the scene it shows has too.
    let lands = grounded(to.as_ref());
    let progress_now = if transition.end_ms > 0.0 {
        cameras.timing.progress(elapsed).clamp(0.0, 1.0)
    } else {
        1.0
    };
    if let Some(from) = from {
        draw_ground_of(
            compositor,
            (&mut *cache, &mut *chains),
            (shot, from),
            cameras.sky_camera(true, elapsed),
            (at, canvas, if lands { 1.0 } else { 1.0 - progress_now }),
            (live, captures),
        )?;
    }
    if let Some(to) = to {
        draw_ground_of(
            compositor,
            (&mut *cache, &mut *chains),
            (shot, to),
            cameras.sky_camera(false, elapsed),
            (at, canvas, if from.is_some() { progress_now } else { 1.0 }),
            (live, captures),
        )?;
    }
    if !backdrop(from) && !backdrop(to.as_ref()) {
        return Ok(());
    }
    // The fade follows the preset's easing, as the moving camera and the tracks do.
    let progress = if transition.end_ms > 0.0 {
        cameras.timing.progress(elapsed).clamp(0.0, 1.0)
    } else {
        1.0
    };
    let shows = backdrop(to.as_ref());
    if let Some(from) = from {
        let fade = if shows { 1.0 } else { 1.0 - progress };
        draw_sky_of(
            compositor,
            (&mut *cache, chains),
            (shot, from),
            cameras.sky_camera(true, elapsed),
            (at, canvas, fade),
            live,
        )?;
    }
    if let Some(to) = to {
        draw_sky_of(
            compositor,
            (&mut *cache, chains),
            (shot, to),
            cameras.sky_camera(false, elapsed),
            // Into the scene it leaves, or from what was on screen, it is whole.
            (at, canvas, if from.is_some() { progress } else { 1.0 }),
            live,
        )?;
    }
    Ok(())
}

/// The cameras `transition`'s tracks are seen through at `at`: each end's camera as it
/// moves this frame, a follow camera's included.
fn moving_cameras(
    (shot, transition): (&Shot, &Transitioning),
    chains: &Chains,
    at: MediaTime,
    (live, captures): (&LiveParams, &dyn Captures),
) -> TrackCameras {
    let mut cameras = transition.cameras;
    let moved = |moves: &Option<Arc<CameraMoves>>,
                 family: &Option<SceneId>,
                 camera: Option<SceneCamera>,
                 shown| {
        let camera = camera?;
        let camera = match moves {
            Some(moves) => moves.apply(
                camera,
                (at, shown),
                shot.canvas,
                captures,
                &mut chains.cameras(),
                (live.zooms(&moves.family), shot.audio()),
            ),
            None => camera,
        };
        Some(match family {
            // An autofocus holds what it last measured through a Move:
            // the tracks aren't a pass's items.
            Some(family) => {
                let aimed = live.aimed(family, camera, at);
                let aimed = live.piloted(family, aimed, at);
                chains.cameras().autofocus(family, aimed, at, || None)
            }
            None => camera,
        })
    };
    // A screen held within the family is moved as the scene it moves to is, from the
    // same time, so the two ends agree where the screen and the scene do.
    let held = match (&transition.moves.0, &transition.moves.1) {
        (Some(from), Some(to)) if Arc::ptr_eq(from, to) => Some(transition.start),
        _ => None,
    };
    cameras.ends = (
        moved(
            &transition.moves.0,
            &transition.families.0,
            cameras.ends.0,
            held,
        ),
        moved(
            &transition.moves.1,
            &transition.families.1,
            cameras.ends.1,
            Some(transition.start),
        ),
    );
    cameras
}

/// `image`, of size `from`, fitted inside `into`: scaled by the same factor both ways
/// and centred, so it is never stretched and the rest stays as it was.
fn fitted(image: &jstream_render::Image, from: FrameSize, into: FrameSize) -> Item<'_> {
    let (scale, offset) = fit_inside(from, into);
    Item {
        image,
        placement: Placement::Legacy(LegacyTransform {
            position: offset,
            scale: [scale, scale],
            ..LegacyTransform::IDENTITY
        }),
        crop: Crop::NONE,
        opacity: OPAQUE,
        blend: BlendMode::Normal,
        visible: true,
        camera: None,
        depth_run: 0,
        depth: None,
        occludes: false,
    }
}

/// The scale and top-left offset that fit `from` inside `into`, centred.
fn fit_inside(from: FrameSize, into: FrameSize) -> (f32, [f32; 2]) {
    let (fw, fh) = (from.width() as f32, from.height() as f32);
    let (iw, ih) = (into.width() as f32, into.height() as f32);
    let scale = (iw / fw).min(ih / fh);
    (scale, [(iw - fw * scale) / 2.0, (ih - fh * scale) / 2.0])
}

fn cached<'a>(
    cache: &'a ResourceCache<GpuKey>,
    key: &GpuKey,
) -> Result<&'a jstream_render::Image, RenderError> {
    cache.get(key).ok_or_else(|| RenderError::Invalid {
        what: "cache",
        detail: format!("no image for {key:?}"),
    })
}

fn scene<'a>(canvas: FrameSize, background: Color, items: &'a [Item<'a>]) -> Scene<'a> {
    Scene {
        canvas,
        background,
        items,
    }
}

/// A render error as the caller sees it. No adapter is the machine's setup, not an engine
/// fault, so it is `action_failed`, as `output.start` reports it, with the driver to
/// install named on Linux (#1073); every other failure is `internal`.
fn from_render(err: RenderError) -> ProtocolError {
    if err.is_no_adapter() {
        ProtocolError::ActionFailed {
            reason: err.to_string(),
        }
    } else {
        ProtocolError::Internal {
            reason: err.to_string(),
        }
    }
}

/// The PNG size: the canvas, or the canvas scaled so its longest side is [`MAX_EDGE`].
fn fit(width: u32, height: u32) -> (u32, u32) {
    let long = width.max(height);
    if long <= MAX_EDGE || width == 0 || height == 0 {
        return (width, height);
    }
    if width >= height {
        (MAX_EDGE, div_round(height, width).max(1))
    } else {
        (div_round(width, height).max(1), MAX_EDGE)
    }
}

fn div_round(num: u32, den: u32) -> u32 {
    let n = u64::from(num) * u64::from(MAX_EDGE) + u64::from(den) / 2;
    u32::try_from(n / u64::from(den)).unwrap_or(1)
}

/// Nearest-neighbour scale. Equal sizes return `rgba` unchanged, so a 1:1 readback is
/// not resampled.
fn scale_down(src_w: u32, src_h: u32, rgba: &[u8], dst_w: u32, dst_h: u32) -> Vec<u8> {
    if src_w == dst_w && src_h == dst_h {
        return rgba.to_vec();
    }
    let mut out = vec![0u8; dst_w as usize * dst_h as usize * 4];
    for y in 0..dst_h {
        let sy = ((u64::from(y) * u64::from(src_h)) / u64::from(dst_h)) as u32;
        let sy = sy.min(src_h.saturating_sub(1));
        for x in 0..dst_w {
            let sx = ((u64::from(x) * u64::from(src_w)) / u64::from(dst_w)) as u32;
            let sx = sx.min(src_w.saturating_sub(1));
            let from = (sy as usize * src_w as usize + sx as usize) * 4;
            let to = (y as usize * dst_w as usize + x as usize) * 4;
            out[to..to + 4].copy_from_slice(&rgba[from..from + 4]);
        }
    }
    out
}

/// `rgba` as a PNG, for `video.snapshot` and a preview stream's `png` codec.
pub(crate) fn encode_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    let mut encoder = png::Encoder::new(&mut buf, width, height);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().map_err(|err| err.to_string())?;
    writer
        .write_image_data(rgba)
        .map_err(|err| err.to_string())?;
    writer.finish().map_err(|err| err.to_string())?;
    Ok(buf)
}

/// Standard base64 with padding and no line breaks: a `video.snapshot`'s PNG, and an
/// image `pack.read` returns.
pub(crate) fn base64(data: &[u8]) -> String {
    const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    let push = |out: &mut String, n: u32, count: usize| {
        for shift in [18, 12, 6, 0].into_iter().take(count) {
            out.push(ALPHA[((n >> shift) & 63) as usize] as char);
        }
    };
    let mut chunks = data.chunks_exact(3);
    for chunk in chunks.by_ref() {
        let n = (u32::from(chunk[0]) << 16) | (u32::from(chunk[1]) << 8) | u32::from(chunk[2]);
        push(&mut out, n, 4);
    }
    match chunks.remainder() {
        [a] => {
            push(&mut out, u32::from(*a) << 16, 2);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            push(&mut out, (u32::from(*a) << 16) | (u32::from(*b) << 8), 3);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// Decodes a PNG to tightly packed RGBA8. Test support for the lavapipe snapshot.
#[cfg(test)]
pub(crate) fn decode_png(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().map_err(|err| err.to_string())?;
    let len = reader
        .output_buffer_size()
        .ok_or("frame size overflows usize")?;
    let mut buf = vec![0u8; len];
    let info = reader.next_frame(&mut buf).map_err(|err| err.to_string())?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return Err(format!(
            "expected RGBA8, got {:?} {:?}",
            info.color_type, info.bit_depth
        ));
    }
    buf.truncate(info.buffer_size());
    Ok((info.width, info.height, buf))
}

/// Standard base64 with padding decoded, strictly: `=` only at the end of the last
/// four characters. For a `pack.write`'s images, which a client sends, and
/// tests that check `video.snapshot`'s `png` field.
pub(crate) fn decode_base64(text: &str) -> Result<Vec<u8>, String> {
    fn val(byte: u8) -> Result<u8, String> {
        match byte {
            b'A'..=b'Z' => Ok(byte - b'A'),
            b'a'..=b'z' => Ok(byte - b'a' + 26),
            b'0'..=b'9' => Ok(byte - b'0' + 52),
            b'+' => Ok(62),
            b'/' => Ok(63),
            _ => Err(format!("not base64: {}", byte as char)),
        }
    }
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return Err("base64 length is not a multiple of 4".into());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let last = bytes.len() / 4;
    for (index, chunk) in bytes.chunks_exact(4).enumerate() {
        let pad = chunk.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 {
            return Err("too much base64 padding".into());
        }
        if (pad > 0 && index + 1 != last) || chunk[..4 - pad].contains(&b'=') {
            return Err("base64 padding before the end".into());
        }
        let mut n = 0u32;
        for (i, byte) in chunk.iter().enumerate() {
            let v = if *byte == b'=' {
                0
            } else {
                u32::from(val(*byte)?)
            };
            n |= v << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Ok(out)
}

/// Whether `error` is the compositor finding no adapter. Tests skip on that outside CI.
#[cfg(test)]
pub(crate) fn is_no_adapter(error: &ProtocolError) -> bool {
    matches!(
        error,
        ProtocolError::ActionFailed { reason } | ProtocolError::Internal { reason }
            if reason.starts_with("no wgpu adapter")
    )
}

/// The render crate's post-process anti-aliasing for the rendering switches'.
/// The samples a frame's models are drawn with: what `model_antialiasing` asks for, at
/// least [`TEMPORAL_FALLBACK_SAMPLES`] under the temporal pass, which smooths only a shared
/// scene pass drawn over its sky: a model in its own layer is
/// multisampled instead. A floor's mirror is drawn with one sample whatever this says
/// (`draw_reflection`). One while the GPU is short of time (`economy`).
fn model_samples(features: jstream_protocol::RenderFeatures, economy: bool) -> u32 {
    if economy {
        1
    } else if features.model_post_antialiasing == jstream_protocol::PostAntialiasing::Temporal {
        features.model_antialiasing.max(TEMPORAL_FALLBACK_SAMPLES)
    } else {
        features.model_antialiasing
    }
}

/// The fewest samples a model the temporal pass doesn't smooth is drawn with:
/// 4, which every device draws.
const TEMPORAL_FALLBACK_SAMPLES: u32 = 4;

fn post_antialiasing(
    features: jstream_protocol::RenderFeatures,
) -> jstream_render::PostAntialiasing {
    match features.model_post_antialiasing {
        jstream_protocol::PostAntialiasing::Fxaa => jstream_render::PostAntialiasing::Fxaa,
        jstream_protocol::PostAntialiasing::Temporal => {
            jstream_render::PostAntialiasing::Temporal {
                history: u8::try_from(features.model_temporal_history.min(100)).unwrap_or(90),
            }
        }
        jstream_protocol::PostAntialiasing::Off | jstream_protocol::PostAntialiasing::Unknown => {
            jstream_render::PostAntialiasing::Off
        }
    }
}

#[cfg(test)]
impl Shot {
    /// Whether scene `scene`'s models share its pass, and the items the pass draws, in
    /// order, or `None` for a scene no pass composites, for tests.
    pub(crate) fn shared_items(&self, scene: &SceneId) -> Option<(bool, Vec<ItemId>)> {
        self.scene_models(scene).map(|models| {
            let items = models
                .models
                .keys()
                .filter(|item| models.sharing(item).is_some())
                .cloned()
                .collect();
            (models.shares_focused(false), items)
        })
    }

    /// The table of the shot's scene models, once a frame has asked for it, for tests.
    pub(crate) fn scene_models_built(&self) -> Option<*const ()> {
        self.scene_models
            .get()
            .map(|table| std::ptr::from_ref(table).cast())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::{
        CaptureFrame, CaptureImage, Captures, Chain, ChainOwner, Chains, FIRST_RETRY, Frame,
        GpuKey, LiveParams, MAX_NESTING, MAX_RETRY, OpenBackoff, Placed, Shot, SourceFrameError,
        SourceRef, View, base64, captures, claim_layers, compose, decode_base64, decode_png, draw,
        encode_png, fit, is_no_adapter, schedule,
    };
    use jstream_media::{FrameSize, MediaTime, Timebase};
    use jstream_protocol::{
        BlendMode, Canvas, Edit, ItemId, ProtocolError, QueryResult, Rev, SceneId, SourceId,
    };
    use jstream_render::{
        Compositor, Crop, LegacyTransform, OpenOptions, Placement, RenderError, ResourceCache,
    };
    use jstream_sources::CaptureSpec;
    use std::collections::BTreeMap;
    use std::collections::BTreeSet;

    use super::CaptureKey;
    use std::io::Write;
    use std::time::{Duration, Instant};

    /// A 16x9 frame, scaled by 120 to cover the 1920x1080 canvas.
    const FULL: Placement = Placement::Legacy(LegacyTransform {
        position: [0.0, 0.0],
        scale: [120.0, 120.0],
        rotation_deg: 0.0,
    });

    const RED: [u8; 4] = [255, 0, 0, 255];
    const GREEN: [u8; 4] = [0, 255, 0, 255];

    fn frame(rgba: [u8; 4]) -> Frame {
        let bytes: Vec<u8> = std::iter::repeat_n(rgba, 16 * 9).flatten().collect();
        Frame::new(16, 9, &bytes, u64::from(rgba[1])).expect("invariant: 16x9 RGBA8")
    }

    /// An item's effects layer is its box, which the effects pad by the outset on every
    /// side: the box is drawn into it, flat, and the result is placed over
    /// the box grown
    /// in proportion, turned as the box is. A box too large for one texture is scaled
    /// down uniformly, and a legacy transform has the box its quad covers.
    /// The mirrored camera sits mirrored in the floor, looks along
    /// the mirrored view, and is rolled so its down axis is the mirrored down; its right
    /// axis is the mirrored right reversed, so its picture runs the other way in x.
    #[test]
    fn a_camera_mirrors_in_the_floor() {
        let canvas = Canvas {
            width: 64,
            height: 36,
        };
        let finite = |v: f32| jstream_protocol::Finite32::new(v).expect("finite");
        let camera = jstream_protocol::SceneCamera {
            position: jstream_protocol::Vec3 {
                x: finite(10.0),
                y: finite(-20.0),
                z: finite(80.0),
            },
            target: jstream_protocol::Vec3 {
                x: finite(32.0),
                y: finite(30.0),
                z: finite(0.0),
            },
            roll_deg: finite(12.0),
            ..jstream_protocol::SceneCamera::framing(canvas)
        };
        let mirrored = super::mirrored_camera(camera, 40.0, canvas).expect("a mirror");
        assert_eq!(mirrored.position.y.get(), 100.0);
        assert_eq!(mirrored.target.y.get(), 50.0);
        let [right, down, forward] = camera.view(canvas).expect("a view").axes();
        let [r, d, f] = mirrored.view(canvas).expect("a view").axes();
        let mirror = |v: [f64; 3]| [v[0], -v[1], v[2]];
        let close = |a: [f64; 3], b: [f64; 3]| (0..3).all(|i| (a[i] - b[i]).abs() < 1e-5);
        assert!(close(d, mirror(down)), "{d:?} against {down:?}");
        assert!(close(f, mirror(forward)), "{f:?} against {forward:?}");
        assert!(
            close(r, mirror(right).map(|c| -c)),
            "{r:?} against {right:?}"
        );
    }

    /// The mirror is drawn only for a camera that sees some of the
    /// floor. A camera above the floor sees it looking level or down, not looking up
    /// steeply; one below it sees it only looking up.
    #[test]
    fn the_floor_is_seen_only_where_a_ray_reaches_it() {
        let canvas = Canvas {
            width: 64,
            height: 36,
        };
        let finite = |v: f32| jstream_protocol::Finite32::new(v).expect("finite");
        let looking = |y: f32, at_y: f32| {
            jstream_protocol::SceneCamera {
                position: jstream_protocol::Vec3 {
                    x: finite(32.0),
                    y: finite(y),
                    z: finite(80.0),
                },
                target: jstream_protocol::Vec3 {
                    x: finite(32.0),
                    y: finite(at_y),
                    z: finite(0.0),
                },
                ..jstream_protocol::SceneCamera::framing(canvas)
            }
            .view(canvas)
            .expect("a view")
        };
        let size = (canvas.width, canvas.height);
        let seen = |y: f32, at_y: f32| super::floor_region(&looking(y, at_y), 40.0, size, 0.0);
        // The scene's y is down: the floor at 40 is below a camera at 20.
        let level = seen(20.0, 20.0).expect("level: the floor below the horizon");
        assert_eq!(
            [level[0], level[2]],
            [0.0, 64.0],
            "level: the floor spans the canvas"
        );
        assert!(
            (level[1] - 18.0).abs() < 1e-6 && (level[3] - 36.0).abs() < 1e-9,
            "level: the floor below the horizon, the centre line, {level:?}"
        );
        assert_eq!(
            seen(20.0, 60.0).map(|r| r[1] < level[1]),
            Some(true),
            "down: more of the floor"
        );
        assert_eq!(seen(20.0, -400.0), None, "steeply up");
        assert_eq!(
            seen(60.0, -400.0),
            Some([0.0, 0.0, 64.0, 36.0]),
            "from below, steeply up: all of it"
        );
        let below = seen(60.0, 60.0).expect("from below, level: the floor above");
        assert!(
            below[1] == 0.0 && (below[3] - 18.0).abs() < 1e-6,
            "from below, level: above the centre line, {below:?}"
        );
        assert_eq!(seen(60.0, 600.0), None, "from below, steeply down");
        // Widened by a margin and drawn smaller, the box is cut in texels of the mirror.
        let wide = super::floor_region(&looking(20.0, 20.0), 40.0, size, 4.0).expect("level");
        assert_eq!([wide[0], wide[2], wide[3]], [-4.0, 68.0, 40.0], "widened");
        let clip = super::mirror_clip(wide, 32.0, 2);
        assert_eq!([clip[0], clip[2], clip[3]], [0, 34, 20], "halved");
        assert!(
            f64::from(clip[1]) <= (wide[1] / 2.0).floor(),
            "halved {clip:?}"
        );
        // The filter reads a pixel's mirror at `2 cx - x`: a box left of the centre is
        // read right of it.
        assert_eq!(
            super::mirror_clip([0.0, 10.0, 20.5, 36.0], 32.0, 2),
            [21, 5, 32, 18],
            "turned about cx"
        );
    }

    #[test]
    fn an_effects_layer_is_the_box_plus_its_outset() {
        use jstream_protocol::{Finite32, FitMode, ItemGeometry, Size, Vec2};
        let mut placed = ItemGeometry::try_new(
            Vec2::new(500.0, 300.0).expect("finite"),
            Size::try_new(100.0, 50.0).expect("positive"),
        )
        .expect("valid");
        placed.rotation_deg = Finite32::new(30.0).expect("finite");
        placed.flip_h = true;
        placed.fit_mode = FitMode::Fill;
        let boxed = super::Boxed::new(&placed, 4, None).expect("finite");
        // The box alone: the effects pad it by the outset as they run.
        assert_eq!(boxed.layer, [100, 50]);

        let inside = boxed.inside(&placed).expect("inside");
        assert_eq!((inside.center.x.get(), inside.center.y.get()), (50.0, 25.0));
        assert_eq!(
            (inside.size.width.get(), inside.size.height.get()),
            (100.0, 50.0)
        );
        assert_eq!(inside.rotation_deg.get(), 0.0);
        assert!(
            inside.flip_h && inside.fit_mode == FitMode::Fill,
            "the item's own"
        );

        // A live box twice as wide grows its outset with it.
        let mut wide = placed;
        wide.size = Size::try_new(200.0, 50.0).expect("positive");
        let around = boxed.around(&wide).expect("around");
        assert_eq!(
            (around.size.width.get(), around.size.height.get()),
            (216.0, 58.0)
        );
        assert_eq!(around.center, placed.center);
        assert_eq!(around.rotation_deg.get(), 30.0, "it turns with the item");
        assert!(!around.flip_h && around.fit_mode == FitMode::Stretch);

        let mut huge = placed;
        huge.size = Size::try_new(16_384.0, 100.0).expect("positive");
        let scaled = super::Boxed::new(&huge, 0, None).expect("finite");
        assert_eq!(scaled.layer, [8192, 50]);
        assert_eq!(scaled.scale, 0.5);

        let legacy = Placement::Legacy(LegacyTransform {
            position: [10.0, 20.0],
            scale: [2.0, 2.0],
            rotation_deg: 0.0,
        });
        let unknown = super::Boxed::new(&placed, 0, None).expect("finite");
        assert!(
            unknown.geometry_of(legacy, Crop::NONE).is_none(),
            "no size known"
        );
        let known = super::Boxed::new(&placed, 0, Some([16, 9])).expect("finite");
        let of = known.geometry_of(legacy, Crop::NONE).expect("its box");
        assert_eq!((of.size.width.get(), of.size.height.get()), (32.0, 18.0));
        assert_eq!((of.center.x.get(), of.center.y.get()), (26.0, 29.0));
    }

    /// An item whose effects run in canvas space is drawn into a canvas-sized
    /// layer where it is placed, turned and flipped as it is, and the layer covers the
    /// canvas flat. A canvas too large for one texture is scaled down uniformly.
    #[test]
    fn a_canvas_space_effects_layer_is_the_canvas() {
        use jstream_protocol::{Canvas, Finite32, FitMode, ItemGeometry, Size, Vec2};
        let mut placed = ItemGeometry::try_new(
            Vec2::new(500.0, 300.0).expect("finite"),
            Size::try_new(100.0, 50.0).expect("positive"),
        )
        .expect("valid");
        placed.rotation_deg = Finite32::new(30.0).expect("finite");
        placed.flip_v = true;
        let canvas = Canvas {
            width: 1920,
            height: 1080,
        };
        let boxed = super::Boxed::over_canvas(canvas, None).expect("finite");
        assert_eq!(boxed.layer, [1920, 1080]);

        let inside = boxed.inside(&placed).expect("inside");
        assert_eq!(inside, placed, "placed in the layer as on the canvas");

        let around = boxed.around(&placed).expect("around");
        assert_eq!(
            (around.center.x.get(), around.center.y.get()),
            (960.0, 540.0)
        );
        assert_eq!(
            (around.size.width.get(), around.size.height.get()),
            (1920.0, 1080.0)
        );
        assert!(!around.flip_v && around.rotation_deg.get() == 0.0);
        assert_eq!(around.fit_mode, FitMode::Stretch);

        let huge = Canvas {
            width: 16_384,
            height: 4_096,
        };
        let scaled = super::Boxed::over_canvas(huge, None).expect("finite");
        assert_eq!((scaled.layer, scaled.scale), ([8192, 2048], 0.5));
        let inside = scaled.inside(&placed).expect("inside");
        assert_eq!(
            (inside.center.x.get(), inside.center.y.get()),
            (250.0, 150.0)
        );
        assert_eq!(inside.size.width.get(), 50.0);
        assert!(inside.flip_v, "the item's own flip");
    }

    /// Motion on an item whose effects run over the canvas moves
    /// the item inside its layer, which stays over the canvas, on a steady frame and
    /// during a switch alike; a box's layer moves where it is placed and only cuts the
    /// crop inside (#1125 review B8).
    #[test]
    fn motion_moves_a_canvas_space_item_inside_its_layer() {
        use jstream_protocol::{Canvas, ItemGeometry, Size, Vec2};
        let placed = ItemGeometry::try_new(
            Vec2::new(500.0, 300.0).expect("finite"),
            Size::try_new(100.0, 50.0).expect("positive"),
        )
        .expect("valid");
        let by = jstream_anim::Offsets {
            x: 40.0,
            opacity: 0.5,
            crop: [2.0, 0.0, 0.0, 0.0],
            ..jstream_anim::Offsets::IDENTITY
        };
        let canvas = super::Boxed::over_canvas(
            Canvas {
                width: 1920,
                height: 1080,
            },
            None,
        )
        .expect("finite");
        let (moved, crop) = canvas.moved_inside(&by, Placement::Geometry(placed), Crop::NONE);
        let Placement::Geometry(moved) = moved else {
            panic!("a geometry");
        };
        assert_eq!(moved.center.x.get(), 540.0, "moved inside the layer");
        assert_eq!(crop.left, 2);
        let inside = canvas.inside(&moved).expect("inside");
        assert_eq!(inside.center.x.get(), 540.0);

        let boxed = super::Boxed::new(&placed, 4, None).expect("finite");
        let (kept, crop) = boxed.moved_inside(&by, Placement::Geometry(placed), Crop::NONE);
        assert_eq!(
            kept,
            Placement::Geometry(placed),
            "the box moves where placed"
        );
        assert_eq!(crop.left, 2);

        let at = super::Endpoint {
            geometry: canvas.around(&placed).expect("around"),
            crop: Crop::NONE,
            opacity: 1.0,
            blend: BlendMode::Normal,
        };
        let layer = super::moved_track(true, &by, at);
        assert_eq!(layer.geometry, at.geometry, "the canvas layer stays put");
        assert_eq!(layer.opacity, 0.5, "and takes the motion's opacity");
        let track = super::moved_track(false, &by, at);
        assert_eq!(
            track.geometry.center.x.get(),
            at.geometry.center.x.get() + 40.0
        );
    }

    fn placed(source: SourceRef, placement: Placement) -> Placed {
        Placed {
            item: ItemId::new("itm"),
            through: None,
            source,
            placement,
            crop: Crop::NONE,
            opacity: super::OPAQUE,
            blend: jstream_protocol::BlendMode::Normal,
            effects: None,
            moving: None,
            fading: None,
            motion: crate::motion::TrackMotion::same(ItemId::new("itm"), std::sync::Arc::from([])),
            groups: None,
        }
    }

    fn nest(scene: &str, placement: Placement) -> Placed {
        placed(SourceRef::Scene(SceneId::new(scene)), placement)
    }

    fn fill(source: &str) -> Placed {
        placed(SourceRef::Frame(SourceId::new(source)), FULL)
    }

    /// A shot of `scenes`, the first one on program. Sources named `red` and `green`
    /// have frames of that colour.
    fn shot(scenes: Vec<(&str, Vec<Placed>)>) -> Shot {
        let program = scenes.first().map(|(id, _)| SceneId::new(*id));
        let mut shot = Shot {
            canvas: Canvas::DEFAULT,
            program: program.clone(),
            scenes: scenes
                .into_iter()
                .map(|(id, items)| (SceneId::new(id), items))
                .collect(),
            frames: BTreeMap::from([
                (SourceId::new("red"), frame(RED)),
                (SourceId::new("green"), frame(GREEN)),
            ]),
            ..Shot::default()
        };
        if let Some(program) = &program {
            shot.passes = schedule(&shot, program);
        }
        shot.uploads = shot
            .frames
            .keys()
            .map(|id| (GpuKey::Frame(id.clone()), id.clone()))
            .collect();
        shot.captures = captures(&shot.passes);
        shot
    }

    /// What the primary display shows in these tests.
    fn primary() -> SourceRef {
        SourceRef::Capture(CaptureKey::primary())
    }

    /// Every capture shows `frame`.
    struct Every<'a>(Option<CaptureFrame<'a>>);

    impl Captures for Every<'_> {
        fn frame(&self, _: &CaptureKey) -> Option<CaptureFrame<'_>> {
            self.0
        }
    }

    /// One program scene filled with red: a shot that differs from an empty one.
    pub(crate) fn one_scene_shot() -> Shot {
        shot(vec![("program", vec![fill("red")])])
    }

    /// A chain `s0` → `s1` → … → `s{last}`, each placing the next at the full canvas,
    /// with green filling the last one over a red program background.
    fn chain(last: usize) -> Shot {
        let mut scenes = Vec::new();
        let names: Vec<String> = (0..=last).map(|i| format!("s{i}")).collect();
        for (i, name) in names.iter().enumerate() {
            let items = if i == 0 {
                vec![fill("red"), nest(&names[1], Placement::IDENTITY)]
            } else if i == last {
                vec![fill("green")]
            } else {
                vec![nest(&names[i + 1], Placement::IDENTITY)]
            };
            scenes.push((name.as_str(), items));
        }
        shot(scenes)
    }

    fn passes(shot: &Shot) -> Vec<(String, usize)> {
        shot.passes
            .iter()
            .map(|pass| (pass.scene.as_str().to_owned(), pass.depth))
            .collect()
    }

    fn layer(scene: &str, depth: usize) -> GpuKey {
        GpuKey::Layer(SceneId::new(scene), depth)
    }

    /// Inner scenes come before the scenes that place them, and a scene placed twice at
    /// one depth is composited once.
    #[test]
    fn nested_scenes_are_scheduled_inside_out_once_per_depth() {
        let half = Placement::Legacy(LegacyTransform {
            scale: [0.5, 0.5],
            ..LegacyTransform::IDENTITY
        });
        let shot = shot(vec![
            (
                "program",
                vec![nest("a", half), nest("b", half), nest("a", FULL)],
            ),
            ("a", vec![fill("green"), nest("b", half)]),
            ("b", vec![fill("red")]),
        ]);
        assert_eq!(
            passes(&shot),
            [
                ("b".to_owned(), 2),
                ("a".to_owned(), 1),
                ("b".to_owned(), 1),
                ("program".to_owned(), 0),
            ]
        );
        let sources: Vec<&GpuKey> = shot.passes[3].layers.iter().map(|l| &l.image).collect();
        assert_eq!(sources, [&layer("a", 1), &layer("b", 1), &layer("a", 1)]);
        assert_eq!(shot.passes[1].key, layer("a", 1));
        assert_eq!(
            shot.passes[1].layers[1].image,
            layer("b", 2),
            "`a` places the `b` pass one level down"
        );
    }

    /// A `scene` mix draws its own scene; program and preview mixes, no mix, and a mix
    /// the collection doesn't have draw the program's passes.
    #[test]
    fn a_scene_mix_plans_its_own_scene() {
        use jstream_graph::Graph;
        use jstream_protocol::{Edit, MixInput, MixResolution, VideoMix, VideoMixId};

        let mix = |id: &str, input| Edit::VideoMixCreate {
            mix_id: VideoMixId::new(id),
            name: id.into(),
            mix: VideoMix {
                input,
                resolution: MixResolution {
                    width: 640,
                    height: 360,
                },
                fps_divisor: 1,
            },
        };
        let mut graph = Graph::default();
        graph
            .apply(
                &[
                    Edit::SceneCreate {
                        scene_id: SceneId::new("main"),
                        name: "Main".into(),
                        role: None,
                    },
                    Edit::SceneCreate {
                        scene_id: SceneId::new("cam"),
                        name: "Camera".into(),
                        role: None,
                    },
                    mix(
                        "side",
                        MixInput::Scene {
                            scene_id: SceneId::new("cam"),
                        },
                    ),
                    mix("prog", MixInput::Program),
                    mix("prev", MixInput::Preview),
                ],
                None,
            )
            .expect("edits");
        let shot = super::plan(&graph, &BTreeMap::new());
        let root = |id: Option<&str>| {
            let id = id.map(VideoMixId::new);
            shot.root_of(id.as_ref())
                .map(|scene| scene.as_str().to_owned())
        };
        assert_eq!(root(Some("side")).as_deref(), Some("cam"));
        for mix in [None, Some("prog"), Some("prev"), Some("gone")] {
            assert_eq!(root(mix).as_deref(), Some("main"), "{mix:?}");
        }
    }

    /// A 3D scene's pass carries its camera, and a keyframe scene follows its parent's
    /// unless it overrides it; a live camera wins, on the keyframe's own scene or on the
    /// parent it follows.
    #[test]
    fn a_pass_draws_through_its_scenes_camera_and_live_cameras_win() {
        use super::{FilterAssets, LiveParams, plan_scene};
        use jstream_graph::Graph;
        use jstream_protocol::{Canvas, Edit, SceneCamera, Vec3};

        let framing = SceneCamera::framing(Canvas::DEFAULT);
        let moved = |x: f32| SceneCamera {
            position: Vec3::new(x, 100.0, 1400.0).expect("finite"),
            ..framing
        };
        let set = |scene: &str, camera: SceneCamera| Edit::SceneSetCamera {
            scene_id: SceneId::new(scene),
            camera: Some(camera),
        };
        let mut graph = Graph::default();
        graph
            .apply(
                &[
                    Edit::SceneCreate {
                        scene_id: SceneId::new("main"),
                        name: "Main".into(),
                        role: None,
                    },
                    Edit::SceneCreate {
                        scene_id: SceneId::new("flat"),
                        name: "Flat".into(),
                        role: None,
                    },
                    Edit::SceneCreateVariant {
                        scene_id: SceneId::new("k"),
                        variant_of: SceneId::new("main"),
                        name: "Follows".into(),
                    },
                    Edit::SceneCreateVariant {
                        scene_id: SceneId::new("k2"),
                        variant_of: SceneId::new("main"),
                        name: "Overrides".into(),
                    },
                    Edit::SceneCreateVariant {
                        scene_id: SceneId::new("kf"),
                        variant_of: SceneId::new("flat"),
                        name: "Flat keyframe".into(),
                    },
                    set("main", framing),
                    set("k2", moved(200.0)),
                ],
                None,
            )
            .expect("edits");
        let seen = |live: &LiveParams, program: &str| {
            let planned = plan_scene(
                &graph,
                &SceneId::new(program),
                &mut |_| None,
                &FilterAssets::default(),
            );
            live.camera(planned.shot.passes.last().expect("a pass"))
        };
        let none = LiveParams::default();
        assert_eq!(seen(&none, "main"), Some(framing));
        assert_eq!(seen(&none, "k"), Some(framing));
        assert_eq!(seen(&none, "k2"), Some(moved(200.0)));
        assert_eq!(seen(&none, "flat"), None);

        let live_main = set("main", moved(500.0));
        let live = LiveParams::from_values([(None, &live_main)]);
        assert_eq!(seen(&live, "main"), Some(moved(500.0)));
        assert_eq!(seen(&live, "k"), Some(moved(500.0)), "it follows");
        assert_eq!(seen(&live, "k2"), Some(moved(200.0)), "it overrides");
        let live_k2 = set("k2", moved(700.0));
        let live = LiveParams::from_values([(None, &live_main), (None, &live_k2)]);
        assert_eq!(seen(&live, "k2"), Some(moved(700.0)));

        // A live removal of a keyframe's override falls back to its parent's camera.
        let unset = |scene: &str| Edit::SceneSetCamera {
            scene_id: SceneId::new(scene),
            camera: None,
        };
        let drop_k2 = unset("k2");
        let live = LiveParams::from_values([(None, &drop_k2)]);
        assert_eq!(seen(&live, "k2"), Some(framing), "back to the parent's");
        let live = LiveParams::from_values([(None, &live_main), (None, &drop_k2)]);
        assert_eq!(seen(&live, "k2"), Some(moved(500.0)));
        // A live removal of the parent's camera makes every keyframe 2D, overrides too.
        let drop_main = unset("main");
        let live = LiveParams::from_values([(None, &drop_main)]);
        assert_eq!(seen(&live, "main"), None);
        assert_eq!(seen(&live, "k"), None);
        assert_eq!(seen(&live, "k2"), None, "a 2D parent's keyframes are 2D");
        // A live camera on a 2D parent reaches its keyframes.
        assert_eq!(seen(&none, "kf"), None);
        let live_flat = set("flat", moved(300.0));
        let live = LiveParams::from_values([(None, &live_flat)]);
        assert_eq!(seen(&live, "flat"), Some(moved(300.0)));
        assert_eq!(seen(&live, "kf"), Some(moved(300.0)));
    }

    /// An editor's view is what a pass of the scene it names draws through,
    /// as it is: its camera motion doesn't move it, though it moves the scene's own
    /// camera; a view of another scene, or of a 2D scene, changes nothing; and a pass
    /// seen through a view is not noted as the scene's drawn camera.
    #[test]
    fn an_editors_view_draws_its_scene_as_it_is() {
        use super::{FilterAssets, LiveParams, NoCaptures, moved_camera, plan_scene};
        use jstream_graph::Graph;
        use jstream_protocol::{
            CameraMotionModifier, CameraProperty, Canvas, Edit, Finite32, MappingMode, MotionClock,
            MotionKind, SceneCamera, Vec3,
        };

        let framing = SceneCamera::framing(Canvas::DEFAULT);
        let view = SceneCamera {
            position: Vec3::new(-400.0, 100.0, 900.0).expect("finite"),
            roll_deg: Finite32::new(10.0).expect("finite"),
            ..framing
        };
        let slide = CameraMotionModifier {
            mode: MappingMode::Add,
            modifier_id: "slide".into(),
            property: CameraProperty::PositionX,
            kind: MotionKind::Drift {
                rate_per_s: Finite32::new(100.0).expect("finite"),
                wrap: None,
            },
            clock: MotionClock::Engine,
            enabled: true,
            amount: None,
        };
        let mut graph = Graph::default();
        graph
            .apply(
                &[
                    Edit::SceneCreate {
                        scene_id: SceneId::new("main"),
                        name: "Main".into(),
                        role: None,
                    },
                    Edit::SceneCreate {
                        scene_id: SceneId::new("flat"),
                        name: "Flat".into(),
                        role: None,
                    },
                    Edit::SceneSetCamera {
                        scene_id: SceneId::new("main"),
                        camera: Some(framing),
                    },
                    Edit::SceneSetCameraMotion {
                        scene_id: SceneId::new("main"),
                        motion: vec![slide],
                    },
                ],
                None,
            )
            .expect("edits");
        let at = MediaTime::new(2_000, Timebase::new(1, 1000).expect("valid"));
        let seen = |live: &LiveParams, program: &str| {
            let planned = plan_scene(
                &graph,
                &SceneId::new(program),
                &mut |_| None,
                &FilterAssets::default(),
            );
            let pass = planned.shot.passes.last().expect("a pass");
            let camera = moved_camera(
                live.camera(pass),
                pass.camera.as_ref(),
                (&planned.shot, at, None),
                (live, &NoCaptures),
                &Chains::default(),
            );
            (camera, live.views(pass))
        };
        let none = LiveParams::default();
        let (moved, viewed) = seen(&none, "main");
        let moved = moved.expect("3D");
        assert!(
            (moved.position.x.get() - (framing.position.x.get() + 200.0)).abs() < 0.5,
            "the scene's camera slides: {moved:?}"
        );
        assert!(!viewed);
        let viewing = none.with_view(SceneId::new("main"), view);
        assert_eq!(seen(&viewing, "main"), (Some(view), true), "drawn as it is");
        let elsewhere = none.with_view(SceneId::new("flat"), view);
        assert_eq!(seen(&elsewhere, "main"), (Some(moved), false));
        assert_eq!(
            seen(&elsewhere, "flat"),
            (None, false),
            "a 2D scene is drawn as it is"
        );
    }

    /// A Move between two 3D scenes moves the camera with the preset's timing; a Fade
    /// keeps each side's camera on its own tracks.
    #[test]
    fn a_move_moves_the_camera_and_a_fade_keeps_each_sides() {
        use super::Seen;
        use jstream_protocol::{Canvas, Easing, SceneCamera, Vec3};
        use jstream_render::transition::{Effect, Timing, Track};

        let from = SceneCamera::framing(Canvas::DEFAULT);
        let to = SceneCamera {
            position: Vec3::new(1960.0, 540.0, 1304.0).expect("finite"),
            ..from
        };
        let at = |x: f32| super::Endpoint {
            geometry: jstream_protocol::ItemGeometry::try_new(
                jstream_protocol::Vec2::new(x, 100.0).expect("finite"),
                jstream_protocol::Size::try_new(100.0, 100.0).expect("size"),
            )
            .expect("geometry"),
            crop: Crop::NONE,
            opacity: 1.0,
            blend: BlendMode::Normal,
        };
        let timing = Timing {
            delay_ms: 0.0,
            duration_ms: 1000.0,
            easing: Easing::Linear,
        };
        let leaving = Track::Disappear {
            from: at(0.0),
            effect: Effect::Fade,
            timing,
        };
        let coming = Track::Appear {
            to: at(0.0),
            effect: Effect::Fade,
            timing,
        };
        let mut cameras = super::TrackCameras {
            ends: (Some(from), Some(to)),
            overlay: None,
            timing,
            pairs: true,
            overlay_run: 1,
            via: jstream_render::transition::Via::NONE,
            orbit: false,
        };
        let planned = Seen::AsPlanned;
        let halfway = cameras.camera(&leaving, planned, 500.0).expect("3D");
        assert_eq!(halfway.position.x.get(), 1460.0);
        assert_eq!(cameras.camera(&coming, planned, 1000.0), Some(to));
        cameras.pairs = false;
        assert_eq!(cameras.camera(&leaving, planned, 500.0), Some(from));
        assert_eq!(cameras.camera(&coming, planned, 500.0), Some(to));
        cameras.ends = (Some(from), None);
        assert_eq!(cameras.camera(&coming, planned, 500.0), None);
        // A stinger's items are seen through their own scene's camera, or none.
        let through = Track::Through {
            at: at(0.0),
            appear: Effect::Fade,
            enter: timing,
            disappear: Effect::Fade,
            leave: timing,
        };
        cameras.ends = (Some(from), Some(to));
        assert_eq!(
            cameras.camera(&through, planned, 500.0),
            None,
            "a 2D stinger scene"
        );
        cameras.overlay = Some(from);
        assert_eq!(cameras.camera(&through, planned, 500.0), Some(from));
        // Outside a Move, what a switch took from the screen leaves through the camera
        // it had then, 2D included, whatever the ends.
        let held = |camera| Seen::Held {
            camera,
            depth_run: 0,
        };
        assert_eq!(cameras.camera(&leaving, held(Some(to)), 500.0), Some(to));
        assert_eq!(cameras.camera(&leaving, held(None), 500.0), None);
        // A Move starts from a screen seen through one camera, its first end, and
        // moves it for every track, leaving ones too.
        cameras.pairs = true;
        let moving = cameras.camera(&leaving, held(Some(from)), 500.0);
        assert_eq!(moving.map(|camera| camera.position.x.get()), Some(1460.0));
    }

    /// A scene's background is planned with it, a keyframe scene draws its parent's and
    /// a group none; a transition fades from one background to the other.
    #[test]
    fn a_keyframe_draws_its_parents_background_and_a_transition_fades_it() {
        use super::{FilterAssets, Transitioning, plan_scene};
        use jstream_graph::Graph;
        use jstream_protocol::{Edit, SceneOptions};
        use jstream_render::Color;

        let mut graph = Graph::default();
        graph
            .apply(
                &[
                    Edit::SceneCreate {
                        scene_id: SceneId::new("main"),
                        name: "Main".into(),
                        role: None,
                    },
                    Edit::SceneCreateVariant {
                        scene_id: SceneId::new("k"),
                        variant_of: SceneId::new("main"),
                        name: "Keyframe".into(),
                    },
                    Edit::SceneSetOptions {
                        scene_id: SceneId::new("main"),
                        options: SceneOptions {
                            background: Some("#ff000080".into()),
                            ..SceneOptions::default()
                        },
                    },
                ],
                None,
            )
            .expect("edits");
        graph
            .apply(
                &[
                    Edit::SceneCreate {
                        scene_id: SceneId::new("g"),
                        name: "Group".into(),
                        role: Some(jstream_protocol::SceneRole::Group),
                    },
                    Edit::SceneSetOptions {
                        scene_id: SceneId::new("g"),
                        options: SceneOptions {
                            background: Some("#00ff00".into()),
                            ..SceneOptions::default()
                        },
                    },
                ],
                None,
            )
            .expect("a group");
        let group = plan_scene(
            &graph,
            &SceneId::new("g"),
            &mut |_| None,
            &FilterAssets::default(),
        );
        let pass = group.shot.passes.last().map(|pass| pass.background);
        assert_eq!(pass, Some(Color::TRANSPARENT), "a group has none");
        let half_red = Color::from_rgba8([255, 0, 0, 128]);
        for program in ["main", "k"] {
            let planned = plan_scene(
                &graph,
                &SceneId::new(program),
                &mut |_| None,
                &FilterAssets::default(),
            );
            let pass = planned.shot.passes.last().map(|pass| pass.background);
            assert_eq!(pass, Some(half_red), "{program}");
        }

        let fading = Transitioning {
            start: zero(),
            tracks: Vec::new(),
            backgrounds: (Color::BLACK, Color::rgb(1.0, 0.0, 0.0)),
            cameras: super::TrackCameras {
                ends: (None, None),
                overlay: None,
                timing: jstream_render::transition::Timing {
                    delay_ms: 0.0,
                    duration_ms: 1000.0,
                    easing: jstream_protocol::Easing::Linear,
                },
                pairs: false,
                overlay_run: 1,
                via: jstream_render::transition::Via::NONE,
                orbit: false,
            },
            moves: (None, None),
            families: (None, None),
            skies: (None, None),
            blends: Vec::new(),
            end_ms: 1000.0,
            whole: BTreeSet::new(),
        };
        let at = |ms: i64| MediaTime::new(ms, Timebase::new(1, 1000).expect("valid"));
        for blending in jstream_protocol::Blending::ALL {
            assert_eq!(fading.background(zero(), blending), Color::BLACK);
            assert_eq!(
                fading.background(at(1000), blending),
                Color::rgb(1.0, 0.0, 0.0)
            );
        }
        // Halfway, more than half the encoded value in linear light, half browser-style.
        let middle = fading.background(at(500), jstream_protocol::Blending::Linear);
        assert!(
            middle.r > 0.5 && middle.r < 1.0 && middle.a == 1.0,
            "{middle:?}"
        );
        let middle = fading.background(at(500), jstream_protocol::Blending::Srgb);
        assert!(
            (middle.r - 0.5).abs() < 1e-4 && middle.a == 1.0,
            "{middle:?}"
        );
    }

    /// A previewed source is planned on a copy of the collection made once per
    /// revision and live values: planning it again at the same revision reuses the copy,
    /// and an edit or new live values make a new one (#969 N2).
    #[test]
    fn a_source_preview_copies_the_collection_once_per_revision() {
        use jstream_graph::Graph;
        use jstream_protocol::{Edit, SourceKind};

        let cam = SourceId::new("cam");
        let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
        graph
            .apply(
                &[Edit::SourceCreate {
                    source_id: cam.clone(),
                    name: "Camera".into(),
                    kind: SourceKind::Builtin {
                        kind: "display".into(),
                    },
                    settings: Default::default(),
                    duplicated_from: None,
                }],
                None,
            )
            .expect("edits");
        let mut copies = super::SourceCopies::default();
        let plan = |copies: &mut super::SourceCopies, graph: &Graph| {
            super::plan_source(
                copies,
                graph,
                &cam,
                &mut |id| {
                    Some(super::Look::Capture(CaptureKey::for_source(
                        CaptureSpec::Display(None),
                        id.clone(),
                    )))
                },
                &crate::filter_assets::FilterAssets::default(),
            )
            .expect("the source is planned")
            .shot
        };
        let first = plan(&mut copies, &graph);
        assert_eq!(copies.built, 1);
        assert_eq!(
            first.program().map(SceneId::as_str),
            Some(super::SOURCE_SCENE)
        );
        let again = plan(&mut copies, &graph);
        assert_eq!(copies.built, 1, "the same revision reuses the copy");
        assert_eq!(again, first);

        graph
            .apply(
                &[Edit::CanvasSetSize {
                    width: 640,
                    height: 360,
                }],
                None,
            )
            .expect("canvas");
        let resized = plan(&mut copies, &graph);
        assert_eq!(copies.built, 2, "an edit makes a new copy");
        assert_eq!((resized.canvas.width, resized.canvas.height), (640, 360));
        let placed = resized
            .placed(&SceneId::new(super::SOURCE_SCENE))
            .expect("the source's scene");
        assert_eq!(placed.len(), 1, "one item: {placed:?}");
        let again = plan(&mut copies, &graph);
        assert_eq!(copies.built, 2);
        assert_eq!(again, resized);

        // Live values drawn over the collection change it with no edit: the next plan
        // copies it again, so a source's preview follows a drag before it is committed.
        copies.values_changed();
        plan(&mut copies, &graph);
        assert_eq!(copies.built, 3, "new live values make a new copy");
        plan(&mut copies, &graph);
        assert_eq!(copies.built, 3);

        // A source no longer previewed lets its copy go.
        copies.retain(&BTreeSet::new());
        plan(&mut copies, &graph);
        assert_eq!(copies.built, 4);
    }

    /// A display or window that only a `scene` mix shows is among the shot's captures,
    /// beside the program's, so the render thread starts it for that mix.
    #[test]
    fn a_capture_only_a_mix_shows_is_captured() {
        use jstream_graph::Graph;
        use jstream_protocol::{
            Edit, ItemId, MixInput, MixResolution, SourceKind, VideoMix, VideoMixId,
        };

        let display = |id: &str| Edit::SourceCreate {
            source_id: SourceId::new(id),
            name: id.into(),
            kind: SourceKind::Builtin {
                kind: "display".into(),
            },
            settings: Default::default(),
            duplicated_from: None,
        };
        let add = |scene: &str, source: &str| Edit::ItemAdd {
            scene_id: SceneId::new(scene),
            item_id: ItemId::new(source),
            source_id: SourceId::new(source),
            transform: None,
            geometry: None,
            opacity: None,
            blend: None,
        };
        let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
        graph
            .apply(
                &[
                    Edit::SceneCreate {
                        scene_id: SceneId::new("main"),
                        name: "Main".into(),
                        role: None,
                    },
                    Edit::SceneCreate {
                        scene_id: SceneId::new("cam"),
                        name: "Camera".into(),
                        role: None,
                    },
                    display("primary"),
                    display("second"),
                    add("main", "primary"),
                    add("cam", "second"),
                    Edit::VideoMixCreate {
                        mix_id: VideoMixId::new("side"),
                        name: "Side".into(),
                        mix: VideoMix {
                            input: MixInput::Scene {
                                scene_id: SceneId::new("cam"),
                            },
                            resolution: MixResolution {
                                width: 640,
                                height: 360,
                            },
                            fps_divisor: 1,
                        },
                    },
                ],
                None,
            )
            .expect("edits");
        let second = CaptureSpec::Display(Some("monitor:2".into()));
        let shot = super::plan_with(
            &graph,
            Some(&SceneId::new("main")),
            None,
            &mut |id| {
                let spec = match id.as_str() {
                    "second" => second.clone(),
                    _ => CaptureSpec::Display(None),
                };
                Some(super::Look::Capture(CaptureKey::for_source(
                    spec,
                    id.clone(),
                )))
            },
            &crate::filter_assets::FilterAssets::default(),
        )
        .shot;
        let specs: BTreeSet<_> = shot.captures().iter().map(|k| k.spec.clone()).collect();
        assert_eq!(specs, BTreeSet::from([CaptureSpec::Display(None), second]));
        assert!(
            shot.captures().iter().all(|k| k.source.is_some()),
            "each capture is for its source"
        );
    }

    /// A plan hands the render thread the engine's MIDI inputs, so its chains
    /// draw on the song's position; one planned without them is at the start, and a
    /// re-plan with other inputs is a new shot.
    #[test]
    fn a_shot_reads_the_song_position_from_the_engines_midi_clock() {
        use crate::filter_assets::FilterAssets;
        use crate::tempo::Tempo;
        use std::sync::Arc;
        let graph = jstream_graph::Graph::new();
        let plan = |assets: &FilterAssets| {
            super::plan_with(&graph, None, None, &mut |_| None, assets).shot
        };
        let at = MediaTime::zero(Timebase::MILLIS);
        let without = plan(&FilterAssets::default());
        assert_eq!(without.beat_at(at), 0.0);
        let midi = Arc::new(jstream_sources::MidiInputs::new());
        let assets = FilterAssets::default().with_tempo(Tempo(Arc::clone(&midi)));
        let with = plan(&assets);
        assert_eq!(with.tempo, Some(Tempo(midi)));
        assert_eq!(with.beat_at(at), 0.0, "no clock heard yet");
        assert_ne!(with, without);
        assert_eq!(with, plan(&assets), "the same inputs plan the same shot");
    }

    /// The program scene is depth 0. A scene [`MAX_NESTING`] levels down is drawn; one
    /// level further is not.
    #[test]
    fn nesting_stops_at_the_depth_bound() {
        let deepest = passes(&chain(MAX_NESTING));
        assert_eq!(deepest.len(), MAX_NESTING + 1);
        assert_eq!(deepest[0], (format!("s{MAX_NESTING}"), MAX_NESTING));

        let shot = chain(MAX_NESTING + 1);
        let too_deep = passes(&shot);
        assert_eq!(
            too_deep.len(),
            MAX_NESTING + 1,
            "s{} is not drawn",
            MAX_NESTING + 1
        );
        assert!(
            shot.passes[0].layers.is_empty(),
            "the scene at the bound places nothing deeper"
        );
    }

    /// The graph rejects cycles, so a shot never has one; if it did, the scene that
    /// closes it draws nothing instead of recursing.
    #[test]
    fn a_cycle_draws_the_closing_scene_source_as_nothing() {
        let shot = shot(vec![
            ("a", vec![fill("red"), nest("b", Placement::IDENTITY)]),
            ("b", vec![fill("green"), nest("a", Placement::IDENTITY)]),
        ]);
        assert_eq!(passes(&shot), [("b".to_owned(), 1), ("a".to_owned(), 0)]);
        assert_eq!(shot.passes[0].layers.len(), 1);
    }

    /// Draws `shot` on whatever adapter opens (software in CI) and decodes the 1280x720 PNG. `None` when there
    /// is no adapter outside CI.
    fn snap(shot: &Shot) -> Option<Vec<u8>> {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let mut compositor = match Compositor::open(OpenOptions::hardware()) {
            Ok(compositor) => compositor,
            Err(err) => {
                let error = super::from_render(err);
                assert!(is_no_adapter(&error), "opening the compositor: {error}");
                assert!(
                    std::env::var_os("CI").is_none(),
                    "CI has no wgpu adapter: {error}"
                );
                let _ = writeln!(
                    std::io::stderr(),
                    "jstream-core: skipping nested-scene GPU test, no adapter: {error}"
                );
                return None;
            }
        };
        let mut cache = ResourceCache::new();
        let result = draw(
            shot,
            &LiveParams::default(),
            Rev(1),
            zero(),
            &mut compositor,
            (&mut cache, &mut Chains::default()),
            &super::NoCaptures,
        )
        .expect("draw");
        let QueryResult::VideoSnapshot { png, .. } = result else {
            panic!("not a snapshot: {result:?}");
        };
        let (width, height, rgba) = decode_png(&decode_base64(&png).expect("base64")).expect("png");
        assert_eq!((width, height), (1280, 720));
        Some(rgba)
    }

    /// The pixel at `(x, y)` of a 1280x720 snapshot.
    fn at(rgba: &[u8], x: u32, y: u32) -> [u8; 4] {
        let i = (y as usize * 1280 + x as usize) * 4;
        [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
    }

    /// Two levels: `b` (green) at half size in the bottom-right quarter of `a`, and `a`
    /// at half size at the program's top-left over red. The nested scenes are
    /// transparent where they draw nothing, so red shows around the green.
    #[test]
    fn nested_scenes_composite_through_two_levels() {
        let half = |x: f32, y: f32| {
            Placement::Legacy(LegacyTransform {
                position: [x, y],
                scale: [0.5, 0.5],
                rotation_deg: 0.0,
            })
        };
        let shot = shot(vec![
            ("program", vec![fill("red"), nest("a", half(0.0, 0.0))]),
            ("a", vec![nest("b", half(960.0, 540.0))]),
            ("b", vec![fill("green")]),
        ]);
        let Some(rgba) = snap(&shot) else { return };
        // `b` covers canvas 480..960 x 270..540, which is 320..640 x 180..360 in the PNG.
        for (x, y) in [(330, 190), (480, 270), (630, 350)] {
            assert_eq!(at(&rgba, x, y), GREEN, "({x}, {y})");
        }
        for (x, y) in [(10, 10), (310, 190), (330, 170), (650, 350), (900, 600)] {
            assert_eq!(at(&rgba, x, y), RED, "({x}, {y})");
        }
    }

    /// A group a mix nests that a `scene` source's chain also reads, at the same depth,
    /// is drawn once a frame (#1070): the mix reads the layer the chain phase drew, and
    /// shows it both as itself and through the chain.
    #[test]
    fn a_nested_scene_a_chain_also_reads_is_drawn_once() {
        use jstream_graph::Graph;
        use serde_json::json;

        let geometry = |cx: f32, cy: f32, w: f32, h: f32| json!({"center": [cx, cy], "size": [w, h], "fit_mode": "stretch"});
        let edits = [
            json!({"type": "scene.create", "scene_id": "main", "name": "Main"}),
            json!({"type": "scene.create", "scene_id": "g", "name": "G", "role": "group"}),
            json!({"type": "source.create", "source_id": "green", "name": "Green",
                   "kind": {"type": "builtin", "kind": "image"}}),
            json!({"type": "item.add", "scene_id": "g", "item_id": "green", "source_id": "green",
                   "geometry": geometry(480.0, 270.0, 960.0, 540.0)}),
            json!({"type": "source.create", "source_id": "as-is", "name": "As is",
                   "kind": {"type": "scene", "scene_id": "g"}}),
            json!({"type": "source.create", "source_id": "blurred", "name": "Blurred",
                   "kind": {"type": "scene", "scene_id": "g"}}),
            json!({"type": "filter.add", "owner": {"type": "source", "source_id": "blurred"},
                   "chain": "video", "filter_id": "b", "kind": "blur",
                   "settings": {"radius": 2.0}}),
            json!({"type": "item.add", "scene_id": "main", "item_id": "as-is",
                   "source_id": "as-is", "geometry": geometry(960.0, 540.0, 1920.0, 1080.0)}),
            json!({"type": "item.add", "scene_id": "main", "item_id": "blurred",
                   "source_id": "blurred",
                   "geometry": geometry(1440.0, 810.0, 960.0, 540.0)}),
        ]
        .into_iter()
        .map(|edit| serde_json::from_value::<Edit>(edit).expect("an edit"))
        .collect::<Vec<_>>();
        let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
        graph.apply(&edits, None).expect("edits");
        let green = Frame::new(1, 1, &GREEN, 1).expect("a pixel");
        let frames = BTreeMap::from([(SourceId::new("green"), green)]);
        let shot = super::plan(&graph, &frames);
        let layer = GpuKey::Layer(SceneId::new("g"), 1);
        assert!(
            shot.passes.iter().any(|pass| pass.key == layer),
            "the mix nests g at depth 1"
        );

        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Ok(mut compositor) = Compositor::open(OpenOptions::hardware()) else {
            assert!(std::env::var_os("CI").is_none(), "CI has no wgpu adapter");
            return;
        };
        let mut cache = ResourceCache::new();
        let mut chains = Chains::default();
        let canvas = shot.canvas().expect("a canvas");
        cache.begin_frame();
        let output = compose(
            &mut compositor,
            (&mut cache, &mut chains),
            (
                &shot,
                MediaTime::new(0, Timebase::new(1, 1000).expect("valid")),
            ),
            View::default(),
            &LiveParams::default(),
            &super::NoCaptures,
            super::DrawAt::read(canvas),
        )
        .expect("compose");
        drop(cache.end_frame(&compositor));
        assert_eq!(
            chains.reused.load(std::sync::atomic::Ordering::Relaxed),
            1,
            "the mix read g's layer instead of drawing it again"
        );
        let frame = output.pixels().expect("read back");
        let at = |x: usize, y: usize| {
            let i = (y * frame.width() as usize + x) * 4;
            let rgba = frame.rgba();
            [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]]
        };
        // g as itself: green over its top-left quarter, black beside it.
        assert_eq!(at(480, 270), GREEN);
        assert_eq!(at(1440, 270), [0, 0, 0, 255]);
        // Through the blur, scaled into the bottom-right quarter: green in the middle
        // of its own top-left quarter.
        assert_eq!(at(1200, 675), GREEN);
        assert_eq!(at(1700, 950), [0, 0, 0, 255]);
    }

    /// A scene's background fills its canvas under its items wherever it is drawn:
    /// the nested `a`'s red fills the quarter it is placed at, over the
    /// program's blue. A background with alpha shows over black where a mix shows it,
    /// darkened in the blending space.
    #[test]
    fn a_scene_draws_its_background_nested_or_not() {
        use jstream_render::Color;
        let quarter = Placement::Legacy(LegacyTransform {
            scale: [0.5, 0.5],
            ..LegacyTransform::IDENTITY
        });
        let mut shot = shot(vec![("program", vec![nest("a", quarter)]), ("a", vec![])]);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        shot.backgrounds.insert(SceneId::new("program"), blue);
        shot.backgrounds
            .insert(SceneId::new("a"), Color::rgb(1.0, 0.0, 0.0));
        shot.passes = schedule(&shot, &SceneId::new("program"));
        let Some(rgba) = snap(&shot) else { return };
        assert_eq!(at(&rgba, 10, 10), RED);
        assert_eq!(at(&rgba, 630, 350), RED);
        for (x, y) in [(650, 10), (10, 370), (1270, 710)] {
            assert_eq!(at(&rgba, x, y), [0, 0, 255, 255], "({x}, {y})");
        }
        // Half blue over black is 0.5 in linear light, sRGB 188, and half the encoded
        // value browser-style, sRGB 128.
        shot.backgrounds
            .insert(SceneId::new("program"), Color { a: 0.5, ..blue });
        shot.passes = schedule(&shot, &SceneId::new("program"));
        for (blending, want) in [
            (jstream_protocol::Blending::Linear, 188),
            (jstream_protocol::Blending::Srgb, 128),
        ] {
            shot.blending = blending;
            let Some(rgba) = snap(&shot) else { return };
            let [r, g, b, a] = at(&rgba, 1000, 600);
            assert_eq!((r, g, a), (0, 0, 255), "{blending:?}");
            assert!(b.abs_diff(want) <= 1, "{blending:?}: {b}");
        }
    }

    /// An item's opacity multiplies its alpha, and the result blends in the collection's
    /// space: half green over red is 0.5 of each in linear light, sRGB 188,
    /// and 0.5 of each encoded value browser-style, sRGB 128. A nested scene's opacity
    /// applies to the scene as a whole, and an item at 0 draws nothing.
    #[test]
    fn opacity_blends_items_and_nested_scenes_in_the_blending_space() {
        let faded = |placed: Placed, opacity: f32| Placed { opacity, ..placed };
        // The 16x9 frames are scaled to the canvas; a nested scene's layer is canvas-sized.
        let left = Placement::Legacy(LegacyTransform {
            scale: [60.0, 120.0],
            ..LegacyTransform::IDENTITY
        });
        let right = Placement::Legacy(LegacyTransform {
            position: [960.0, 0.0],
            scale: [0.5, 1.0],
            rotation_deg: 0.0,
        });
        let mut shot = shot(vec![
            (
                "program",
                vec![
                    fill("red"),
                    faded(placed(SourceRef::Frame(SourceId::new("green")), left), 0.5),
                    faded(nest("a", right), 0.5),
                    faded(fill("green"), 0.0),
                ],
            ),
            ("a", vec![fill("green")]),
        ]);
        for (blending, half) in [
            (jstream_protocol::Blending::Linear, [188, 188, 0, 255]),
            (jstream_protocol::Blending::Srgb, [128, 128, 0, 255]),
        ] {
            shot.blending = blending;
            let Some(rgba) = snap(&shot) else { return };
            for (x, y) in [(100, 360), (1100, 360)] {
                let pixel = at(&rgba, x, y);
                for (got, want) in pixel.iter().zip(half) {
                    assert!(
                        got.abs_diff(want) <= 1,
                        "{blending:?} ({x}, {y}): {pixel:?}"
                    );
                }
            }
        }
    }

    /// Each item draws with its blend mode: additive green over red is yellow,
    /// and a nested scene's items blend with its own layer, so its difference green over
    /// the layer's transparent background stays green, which the layer then multiplies
    /// onto the red, making black.
    #[test]
    fn items_and_nested_scenes_draw_their_blend_modes() {
        let blended = |placed: Placed, blend: BlendMode| Placed { blend, ..placed };
        let left = Placement::Legacy(LegacyTransform {
            scale: [60.0, 120.0],
            ..LegacyTransform::IDENTITY
        });
        let right = Placement::Legacy(LegacyTransform {
            position: [960.0, 0.0],
            scale: [0.5, 1.0],
            rotation_deg: 0.0,
        });
        let shot = shot(vec![
            (
                "program",
                vec![
                    fill("red"),
                    blended(
                        placed(SourceRef::Frame(SourceId::new("green")), left),
                        BlendMode::Additive,
                    ),
                    blended(nest("a", right), BlendMode::Multiply),
                ],
            ),
            ("a", vec![blended(fill("green"), BlendMode::Difference)]),
        ]);
        let Some(rgba) = snap(&shot) else { return };
        for ((x, y), want) in [
            ((100, 360), [255, 255, 0, 255]),
            ((1100, 360), [0, 0, 0, 255]),
        ] {
            let pixel = at(&rgba, x, y);
            for (got, want) in pixel.iter().zip(want) {
                assert!(got.abs_diff(want) <= 1, "({x}, {y}): {pixel:?}");
            }
        }
    }

    /// At the bound the deepest scene still shows; one level past it, nothing does.
    #[test]
    fn the_depth_bound_holds_on_the_gpu() {
        let Some(rgba) = snap(&chain(MAX_NESTING)) else {
            return;
        };
        assert_eq!(at(&rgba, 640, 360), GREEN);
        let Some(rgba) = snap(&chain(MAX_NESTING + 1)) else {
            return;
        };
        assert_eq!(at(&rgba, 640, 360), RED);
    }

    /// A scene placed twice shows in both places, and a cycle still draws.
    #[test]
    fn a_scene_placed_twice_and_a_cycle_both_draw() {
        let left = LegacyTransform {
            scale: [0.5, 1.0],
            ..LegacyTransform::IDENTITY
        };
        let right = Placement::Legacy(LegacyTransform {
            position: [960.0, 0.0],
            ..left
        });
        let left = Placement::Legacy(left);
        let shot = shot(vec![
            ("program", vec![nest("a", left), nest("a", right)]),
            (
                "a",
                vec![fill("green"), nest("program", Placement::IDENTITY)],
            ),
        ]);
        let Some(rgba) = snap(&shot) else { return };
        assert_eq!(at(&rgba, 100, 360), GREEN);
        assert_eq!(at(&rgba, 1100, 360), GREEN);
    }

    /// A metered frame names each unit it ran: the uploads, the nested scene's pass
    /// and the program's composite, and its phases add up to no more than the frame.
    #[test]
    fn a_metered_frame_names_its_units() {
        use super::{DrawAt, NoCaptures, compose_metered};
        use crate::profile::UnitKey;
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let right = Placement::Legacy(LegacyTransform {
            position: [960.0, 0.0],
            scale: [0.5, 1.0],
            rotation_deg: 0.0,
        });
        let shot = shot(vec![
            ("program", vec![fill("red"), nest("a", right)]),
            ("a", vec![fill("green")]),
        ]);
        let slot = Arc::new(crate::profile::DrawerSlot::default());
        let mut meter = slot.meter(Duration::from_millis(33));
        let mut cache = ResourceCache::new();
        let started = Instant::now();
        cache.begin_frame();
        let output = compose_metered(
            &mut compositor,
            (&mut cache, &mut Chains::default(), &mut meter),
            (&shot, zero()),
            View::default(),
            &LiveParams::default(),
            &NoCaptures,
            DrawAt::read(FrameSize::new(1280, 720).expect("size")),
        );
        drop(cache.end_frame(&compositor));
        output.expect("drawn");
        let took = started.elapsed();
        // The first frame starts the second; one a second later publishes it.
        meter.end_frame(took, started, drop);
        assert!(slot.load().is_none(), "nothing published within the second");
        meter.end_frame(took, started + Duration::from_secs(1), drop);
        let totals = slot.load().expect("published");
        assert_eq!(totals.frames, 2);
        let units: Vec<_> = totals.units.iter().map(|(key, _)| key.clone()).collect();
        for want in [
            UnitKey::Upload(SourceId::new("green")),
            UnitKey::Upload(SourceId::new("red")),
            UnitKey::Pass(SceneId::new("a")),
            UnitKey::Composite,
        ] {
            assert!(units.contains(&want), "{want:?} in {units:?}");
        }
        let (_, pass) = totals
            .units
            .iter()
            .find(|(key, _)| *key == UnitKey::Pass(SceneId::new("a")))
            .expect("the pass");
        assert_eq!(pass.frames, 1, "only the drawn frame ran it");
        let phases: u64 = totals.phases.iter().sum();
        assert!(phases > 0, "the phases were timed");
        assert!(
            u128::from(phases) <= took.as_nanos(),
            "the phases fit in the frame: {phases} > {took:?}"
        );
    }

    /// Opens whatever adapter opens (software in CI) for a test that drives [`compose`]
    /// itself. `None` when
    /// there is no adapter outside CI.
    pub(crate) fn gpu() -> Option<Compositor> {
        match Compositor::open(OpenOptions::hardware()) {
            Ok(compositor) => Some(compositor),
            Err(err) => {
                let error = super::from_render(err);
                assert!(is_no_adapter(&error), "opening the compositor: {error}");
                assert!(
                    std::env::var_os("CI").is_none(),
                    "CI has no wgpu adapter: {error}"
                );
                None
            }
        }
    }

    fn zero() -> MediaTime {
        MediaTime::zero(Timebase::new(1, 1000).expect("valid"))
    }

    /// IEC 61966-2-1 encode, as the output applies it.
    fn linear_to_srgb(c: f32) -> f32 {
        if c <= 0.003_130_8 {
            12.92 * c
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    }

    /// One frame of `shot` at `size`, read back, as the render thread draws it.
    fn frame_at(
        compositor: &mut Compositor,
        cache: &mut ResourceCache<GpuKey>,
        shot: &Shot,
        capture: Option<&CaptureFrame<'_>>,
        size: FrameSize,
    ) -> jstream_render::Snapshot {
        live_frame_at(
            compositor,
            cache,
            shot,
            &LiveParams::default(),
            capture,
            size,
        )
    }

    /// [`frame_at`] with the live values `live` applied.
    fn live_frame_at(
        compositor: &mut Compositor,
        cache: &mut ResourceCache<GpuKey>,
        shot: &Shot,
        live: &LiveParams,
        capture: Option<&CaptureFrame<'_>>,
        size: FrameSize,
    ) -> jstream_render::Snapshot {
        cache.begin_frame();
        let captures = Every(capture.copied());
        let output = compose(
            compositor,
            (cache, &mut Chains::default()),
            (shot, zero()),
            View::default(),
            live,
            &captures,
            super::DrawAt::read(size),
        )
        .expect("compose");
        drop(cache.end_frame(compositor));
        output.pixels().expect("invariant: read back").clone()
    }

    /// A layer a transition moves inside a nested scene is drawn where its
    /// track is at the frame's time: the nested pass samples it, as the program's
    /// tracks are.
    #[test]
    fn a_moving_layer_is_drawn_where_its_track_is() {
        use jstream_render::transition::{Endpoint, Timing, Track};
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");
        let half = |x: f32| Endpoint {
            geometry: jstream_protocol::ItemGeometry::try_new(
                jstream_protocol::Vec2::new(x, 540.0).expect("finite"),
                jstream_protocol::Size::try_new(960.0, 1080.0).expect("positive"),
            )
            .expect("valid"),
            crop: Crop::NONE,
            opacity: super::OPAQUE,
            blend: jstream_protocol::BlendMode::Normal,
        };
        let track = Track::Pair {
            from: half(480.0),
            to: half(1440.0),
            timing: Timing {
                delay_ms: 0.0,
                duration_ms: 1000.0,
                easing: jstream_protocol::Easing::Linear,
            },
            source: None,
            via: jstream_render::transition::Stops::NONE,
        };
        let moving = Placed {
            moving: Some((zero(), track)),
            ..fill("green")
        };
        let mix = shot(vec![
            (
                "program",
                vec![fill("red"), nest("inner", Placement::IDENTITY)],
            ),
            ("inner", vec![moving]),
        ]);
        let mut at = |ms: i64| {
            cache.begin_frame();
            let output = compose(
                &mut compositor,
                (&mut cache, &mut Chains::default()),
                (
                    &mix,
                    MediaTime::new(ms, Timebase::new(1, 1000).expect("valid")),
                ),
                View::default(),
                &LiveParams::default(),
                &Every(None),
                super::DrawAt::read(size),
            )
            .expect("compose");
            drop(cache.end_frame(&compositor));
            output.pixels().expect("invariant: read back").clone()
        };
        let start = at(0);
        assert_eq!(start.pixel(8, 9), Some(GREEN), "the start: on the left");
        assert_eq!(start.pixel(24, 9), Some(RED));
        let end = at(1000);
        assert_eq!(end.pixel(8, 9), Some(RED));
        assert_eq!(end.pixel(24, 9), Some(GREEN), "the end: on the right");
    }

    /// A live value moves or crops its item where it is drawn, in every pass
    /// that places it, without a new shot; other items keep their placement.
    #[test]
    fn live_values_override_the_shot_as_it_is_drawn() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");
        let top = Placed {
            item: ItemId::new("top"),
            ..fill("green")
        };
        let mix = shot(vec![("program", vec![fill("red"), top])]);
        let out = frame_at(&mut compositor, &mut cache, &mix, None, size);
        assert_eq!(out.pixel(24, 9), Some(GREEN), "the shot's placement");

        // The same scale over half the width: the red item below shows on the right.
        let half = Edit::ItemSetTransform {
            item_id: ItemId::new("top"),
            scene_id: None,
            transform: jstream_protocol::ItemTransform {
                scale: jstream_protocol::Vec2::new(60.0, 120.0).expect("finite"),
                ..jstream_protocol::ItemTransform::IDENTITY
            },
        };
        let live = LiveParams::from_values([(None, &half)]);
        let out = live_frame_at(&mut compositor, &mut cache, &mix, &live, None, size);
        assert_eq!(out.pixel(8, 9), Some(GREEN), "still on the left");
        assert_eq!(out.pixel(24, 9), Some(RED), "moved by its live value");

        // A live crop leaves the placement as the shot has it.
        let cropped = Edit::ItemSetCrop {
            item_id: ItemId::new("top"),
            scene_id: None,
            crop: jstream_protocol::Crop {
                right: 8,
                ..jstream_protocol::Crop::NONE
            },
        };
        let live = LiveParams::from_values([(None, &cropped)]);
        let out = live_frame_at(&mut compositor, &mut cache, &mix, &live, None, size);
        assert_eq!(out.pixel(8, 9), Some(GREEN));
        assert_eq!(out.pixel(24, 9), Some(RED), "cropped away on the right");
    }

    /// Where a keyframe scene draws an item, its own live crop wins; the item's own live
    /// crop shows only while the keyframe doesn't override the crop (#846).
    #[test]
    fn a_keyframe_takes_the_items_live_crop_only_where_it_follows() {
        let item = ItemId::new("top");
        let cut = |right: u32| Edit::ItemSetCrop {
            item_id: item.clone(),
            scene_id: None,
            crop: jstream_protocol::Crop {
                right,
                ..jstream_protocol::Crop::NONE
            },
        };
        let (own, keyed) = (cut(4), cut(8));
        let k = SceneId::new("k");
        let through = |crop: bool| super::Through {
            keyframe: k.clone(),
            geometry: false,
            crop,
        };
        let right = |live: &LiveParams, through: Option<&super::Through>| {
            live.apply_to(&item, through, FULL, Crop::NONE).1.right
        };
        let live = LiveParams::from_values([(None, &own)]);
        assert_eq!(right(&live, None), 4);
        assert_eq!(right(&live, Some(&through(false))), 4, "follows the item");
        assert_eq!(
            right(&live, Some(&through(true))),
            0,
            "overridden: the shot's"
        );
        let live = LiveParams::from_values([(None, &own), (Some(&k), &keyed)]);
        assert_eq!(right(&live, None), 4, "the keyframe's isn't the item's");
        assert_eq!(right(&live, Some(&through(true))), 8);
        let other = super::Through {
            keyframe: SceneId::new("other"),
            geometry: false,
            crop: true,
        };
        assert_eq!(
            right(&live, Some(&other)),
            0,
            "another keyframe's isn't its"
        );
    }

    /// The render thread's output is the encoder size, not the canvas: with no program
    /// scene the capture fills it, a program scene is scaled from the canvas to fit it,
    /// and a `display` source shows the capture where its item is placed.
    #[test]
    fn the_program_fills_an_output_of_another_size() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");
        let blue: Vec<u8> = std::iter::repeat_n([0, 0, 255, 255], 32 * 18)
            .flatten()
            .collect();
        let capture = CaptureFrame {
            version: 1,
            image: CaptureImage::Rgba { size, rgba: &blue },
        };

        let empty = Shot::default();
        let out = frame_at(&mut compositor, &mut cache, &empty, Some(&capture), size);
        assert_eq!(
            out.pixel(16, 9),
            Some([0, 0, 255, 255]),
            "the capture fills it"
        );
        let out = frame_at(&mut compositor, &mut cache, &empty, None, size);
        assert_eq!(
            out.pixel(16, 9),
            Some([0, 0, 0, 255]),
            "black with no capture"
        );

        let green = shot(vec![("program", vec![fill("green")])]);
        let out = frame_at(&mut compositor, &mut cache, &green, Some(&capture), size);
        for (x, y) in [(0, 0), (16, 9), (31, 17)] {
            assert_eq!(out.pixel(x, y), Some(GREEN), "({x}, {y})");
        }

        // The capture (32x18) scaled by 30 covers the canvas's left half at 0.5.
        let half = Placement::Legacy(LegacyTransform {
            scale: [30.0, 60.0],
            ..LegacyTransform::IDENTITY
        });
        let display = shot(vec![(
            "program",
            vec![fill("red"), placed(primary(), half)],
        )]);
        assert_eq!(display.captures, BTreeSet::from([CaptureKey::primary()]));
        let out = frame_at(&mut compositor, &mut cache, &display, Some(&capture), size);
        assert_eq!(
            out.pixel(4, 9),
            Some([0, 0, 255, 255]),
            "the capture on the left"
        );
        assert_eq!(out.pixel(28, 9), Some(RED), "red on the right");
    }

    /// A 32x18 red frame its source drew at a density of 2, so it stands for 16x9.
    fn dense_red() -> Frame {
        let bytes: Vec<u8> = std::iter::repeat_n(RED, 32 * 18).flatten().collect();
        Frame::new(32, 18, &bytes, 7)
            .expect("invariant: 32x18 RGBA8")
            .placed_at(FrameSize::new(16, 9).expect("invariant: non-zero"))
    }

    /// A frame drawn at a density is placed at its extent, not its pixels.
    #[test]
    fn a_dense_frame_is_placed_at_its_extent() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");
        // Scaled by 60, 16x9 is the canvas's top left quarter; its 32x18 pixels would be
        // all of it.
        let quarter = Placement::Legacy(LegacyTransform {
            scale: [60.0, 60.0],
            ..LegacyTransform::IDENTITY
        });
        let mut dense = shot(vec![(
            "program",
            vec![placed(SourceRef::Frame(SourceId::new("red")), quarter)],
        )]);
        dense.frames.insert(SourceId::new("red"), dense_red());
        let out = frame_at(&mut compositor, &mut cache, &dense, None, size);
        assert_eq!(out.pixel(4, 4), Some(RED), "inside the quarter");
        assert_ne!(out.pixel(28, 15), Some(RED), "outside it");
    }

    /// A still only items draw is held at the size they draw it, on a cache that allows
    /// it, from its first upload, and still shows its colour (#1139). One a video chain
    /// reads, or one standing in for a model, is not.
    #[test]
    fn a_still_drawn_small_is_uploaded_small() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        cache.draw_uploads_small(true);
        let size = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let bytes: Vec<u8> = std::iter::repeat_n(GREEN, 1024 * 512).flatten().collect();
        let big = Frame::new(1024, 512, &bytes, 3).expect("invariant: 1024x512 RGBA8");
        // A 1024x512 frame in a 128x64 box: an eighth each way, held at a quarter.
        let small = Placement::Geometry(jstream_protocol::ItemGeometry {
            size: jstream_protocol::Size::try_new(128.0, 64.0).expect("positive"),
            ..jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("positive")
        });
        let mut drawn = shot(vec![(
            "program",
            vec![
                fill("red"),
                placed(SourceRef::Frame(SourceId::new("big")), small),
            ],
        )]);
        drawn.frames.insert(SourceId::new("big"), big);
        drawn
            .uploads
            .push((GpuKey::Frame(SourceId::new("big")), SourceId::new("big")));
        let key = GpuKey::Frame(SourceId::new("big"));
        for _ in 0..2 {
            let out = frame_at(&mut compositor, &mut cache, &drawn, None, size);
            assert_eq!(out.pixel(960, 540), Some(GREEN), "the still's centre");
            let image = cache.get(&key).expect("uploaded");
            assert_eq!(
                (image.width(), image.height(), image.extent()),
                (256, 128, (1024, 512))
            );
        }
        let frame = drawn.frames[&SourceId::new("big")].clone();
        assert!(drawn.drawn_only(&key, &frame));
        drawn.chains.insert(
            ChainOwner::Source(SourceId::new("big")),
            Chain {
                input: key.clone(),
                filters: Vec::new(),
                pad: None,
            },
        );
        assert!(!drawn.drawn_only(&key, &frame), "a chain reads its texels");
    }

    /// A capture's CPU frame only items draw is held at the size they draw it, from its
    /// first upload, and still shows its colour (#1139): a webcam shown as a small
    /// picture never fills a texture of its frame's size. One a video chain reads is
    /// uploaded whole.
    #[test]
    fn a_capture_drawn_small_is_uploaded_small() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        cache.draw_uploads_small(true);
        let size = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let info = jstream_media::VideoFrameInfo {
            size: FrameSize::new(1024, 512).expect("invariant: non-zero"),
            format: jstream_media::PixelFormat::Rgba8,
            color: jstream_media::ColorInfo::default(),
            pts: zero(),
        };
        let rgba = std::iter::repeat_n(GREEN, 1024 * 512).flatten().collect();
        let camera =
            jstream_media::VideoFrame::new(info, vec![jstream_media::Plane::new(rgba, 1024 * 4)])
                .expect("invariant: a packed frame");
        let capture = CaptureFrame {
            version: 1,
            image: CaptureImage::Cpu(&camera),
        };
        // A 1024x512 frame in a 128x64 box: an eighth each way, held at a quarter.
        let small = Placement::Geometry(jstream_protocol::ItemGeometry {
            size: jstream_protocol::Size::try_new(128.0, 64.0).expect("positive"),
            ..jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("positive")
        });
        let mut drawn = shot(vec![(
            "program",
            vec![fill("red"), placed(primary(), small)],
        )]);
        let spec = CaptureKey::primary();
        let key = GpuKey::Capture(spec.clone());
        assert_eq!(drawn.capture_need(&spec, info.size), Some(0.125));
        for _ in 0..2 {
            let out = frame_at(&mut compositor, &mut cache, &drawn, Some(&capture), size);
            assert_eq!(out.pixel(960, 540), Some(GREEN), "the capture's centre");
            let image = cache.get(&key).expect("uploaded");
            assert_eq!(
                (image.width(), image.height(), image.extent()),
                (256, 128, (1024, 512))
            );
        }
        drawn.chains.insert(
            ChainOwner::Source(SourceId::new("camera")),
            Chain {
                input: key.clone(),
                filters: Vec::new(),
                pad: None,
            },
        );
        assert_eq!(
            drawn.capture_need(&spec, info.size),
            None,
            "a chain reads its texels"
        );
        frame_at(&mut compositor, &mut cache, &drawn, Some(&capture), size);
        let image = cache.get(&key).expect("uploaded");
        assert_eq!((image.width(), image.height()), (1024, 512));
        // A model that shows it on a surface, or reflects it, reads its texels too.
        drawn.chains.clear();
        assert_eq!(drawn.capture_need(&spec, info.size), Some(0.125));
        for maps in [
            super::ModelMaps {
                textures: vec![Some(primary())],
                reflection: None,
            },
            super::ModelMaps {
                textures: Vec::new(),
                reflection: Some(primary()),
            },
        ] {
            drawn.maps.insert(SourceId::new("model"), maps);
            assert_eq!(drawn.capture_need(&spec, info.size), None);
        }
        drawn.maps.clear();
        // A capture nothing places has no planned need: its draws say what it needs.
        let unplaced = shot(vec![("program", vec![fill("red")])]);
        assert_eq!(unplaced.capture_need(&spec, info.size), Some(0.0));
    }

    /// With no program scene the primary capture fills the canvas, placed by its
    /// extent: its upload is held smaller than its frame once it is drawn small (an
    /// output much smaller than the capture, the preview), and it still fills the
    /// output, frame after frame, rather than showing its top left corner every other
    /// frame (#1660 B1).
    #[test]
    fn a_capture_held_small_still_fills_an_output_with_no_scene() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        cache.draw_uploads_small(true);
        let size = FrameSize::new(320, 180).expect("invariant: non-zero");
        let info = jstream_media::VideoFrameInfo {
            size: FrameSize::new(1024, 512).expect("invariant: non-zero"),
            format: jstream_media::PixelFormat::Rgba8,
            color: jstream_media::ColorInfo::default(),
            pts: zero(),
        };
        // Its left half green, its right half red.
        let rgba = (0..1024 * 512)
            .flat_map(|i| if i % 1024 < 512 { GREEN } else { RED })
            .collect();
        let display =
            jstream_media::VideoFrame::new(info, vec![jstream_media::Plane::new(rgba, 1024 * 4)])
                .expect("invariant: a packed frame");
        let capture = CaptureFrame {
            version: 1,
            image: CaptureImage::Cpu(&display),
        };
        let empty = shot(vec![]);
        let key = GpuKey::Capture(CaptureKey::primary());
        let mut widths = Vec::new();
        for frame in 0..5 {
            let out = frame_at(&mut compositor, &mut cache, &empty, Some(&capture), size);
            assert_eq!(
                out.pixel(80, 90),
                Some(GREEN),
                "frame {frame}: its left half"
            );
            assert_eq!(
                out.pixel(240, 90),
                Some(RED),
                "frame {frame}: its right half"
            );
            let image = cache.get(&key).expect("uploaded");
            assert_eq!(image.extent(), (1024, 512));
            widths.push(image.width());
        }
        assert_eq!(
            widths,
            [1024, 512, 512, 512, 512],
            "held small, and kept so"
        );
    }

    /// A still image's pixels are let go of once the program stage has uploaded them,
    /// and its cache keeps the upload while nothing draws it, so a cut back shows it at
    /// once. A new upload there waits for the stills thread to decode them again; any
    /// other compositor decodes them itself (#1139).
    #[test]
    fn a_still_is_drawn_from_its_upload_after_its_pixels_go() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let size = FrameSize::new(64, 36).expect("invariant: non-zero");
        let pixels = |value: [u8; 4]| {
            let info = jstream_media::VideoFrameInfo {
                size: FrameSize::new(512, 512).expect("invariant: non-zero"),
                format: jstream_media::PixelFormat::Rgba8,
                color: jstream_media::ColorInfo::default(),
                pts: zero(),
            };
            let rgba = std::iter::repeat_n(value, 512 * 512).flatten().collect();
            jstream_media::VideoFrame::new(info, vec![jstream_media::Plane::new(rgba, 512 * 4)])
                .expect("invariant: a packed frame")
        };
        let loads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = Arc::clone(&loads);
        let still = Arc::new(jstream_sources::Still::new(
            Arc::new(pixels(GREEN)),
            "still.png".into(),
            move || {
                counted.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                Ok(pixels(GREEN))
            },
        ));
        let stills = crate::still::Stills::default();
        let shown = stills.show(still);
        let mut planned = shot(vec![(
            "program",
            vec![
                fill("red"),
                placed(SourceRef::Frame(SourceId::new("still")), FULL),
            ],
        )]);
        planned.frames.insert(
            SourceId::new("still"),
            Frame::from_still(Arc::clone(&shown), 3),
        );
        let key = GpuKey::Frame(SourceId::new("still"));
        planned.uploads.push((key.clone(), SourceId::new("still")));
        let away = shot(vec![("program", vec![fill("red")])]);
        let draw_shot = |compositor: &mut Compositor,
                         cache: &mut ResourceCache<GpuKey>,
                         shot: &Shot,
                         program| {
            cache.begin_frame();
            let output = compose(
                compositor,
                (cache, &mut Chains::default()),
                (shot, zero()),
                View {
                    program,
                    ..View::default()
                },
                &LiveParams::default(),
                &Every(None),
                super::DrawAt::read(size),
            )
            .expect("compose");
            drop(cache.end_frame(compositor));
            output.pixels().expect("invariant: read back").pixel(32, 18)
        };
        let draw = |compositor: &mut Compositor, cache: &mut ResourceCache<GpuKey>, program| {
            draw_shot(compositor, cache, &planned, program)
        };
        let wait = |done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !done() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            done()
        };

        let mut program = ResourceCache::new();
        program.draw_uploads_small(true);
        assert_eq!(draw(&mut compositor, &mut program, true), Some(GREEN));
        assert!(wait(&|| shown.held().is_none()), "let go of once uploaded");
        assert_eq!(
            draw(&mut compositor, &mut program, true),
            Some(GREEN),
            "from its upload"
        );

        // Cut away and back: the program stage's cache kept the upload, so it is drawn
        // at once, with no decode.
        for _ in 0..3 {
            assert_eq!(
                draw_shot(&mut compositor, &mut program, &away, true),
                Some(RED)
            );
        }
        assert!(program.get(&key).is_some(), "kept while nothing draws it");
        assert_eq!(
            draw(&mut compositor, &mut program, true),
            Some(GREEN),
            "at once"
        );
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 0);

        // A cache with no upload of it (a new program stage): nothing to draw yet.
        let mut fresh = ResourceCache::new();
        assert_eq!(draw(&mut compositor, &mut fresh, true), Some(RED));
        assert!(fresh.get(&key).is_none(), "nothing uploaded");
        assert!(
            wait(&|| shown.held().is_some()),
            "decoded again for the draw"
        );
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert_eq!(draw(&mut compositor, &mut fresh, true), Some(GREEN));
        assert!(wait(&|| shown.held().is_none()));

        // `video.snapshot`'s compositor reads it itself.
        let mut snapshot = ResourceCache::new();
        assert_eq!(draw(&mut compositor, &mut snapshot, false), Some(GREEN));
        assert_eq!(loads.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    /// #1737: a warm scene's still is on the program stage's GPU before the
    /// cut to it, so the first program frame after the cut draws it, never nothing: one
    /// shown for the first time, and one whose pixels were let go of on another program
    /// stage (as a stage opened again finds them), whose cache has no texture of it.
    #[test]
    fn a_warm_still_draws_on_the_first_program_frame_after_the_cut() {
        use std::sync::Arc;
        use std::time::{Duration, Instant};
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let size = FrameSize::new(64, 36).expect("invariant: non-zero");
        let pixels = || {
            let info = jstream_media::VideoFrameInfo {
                size: FrameSize::new(512, 512).expect("invariant: non-zero"),
                format: jstream_media::PixelFormat::Rgba8,
                color: jstream_media::ColorInfo::default(),
                pts: zero(),
            };
            let rgba = std::iter::repeat_n(GREEN, 512 * 512).flatten().collect();
            jstream_media::VideoFrame::new(info, vec![jstream_media::Plane::new(rgba, 512 * 4)])
                .expect("invariant: a packed frame")
        };
        let stills = crate::still::Stills::default();
        let key = GpuKey::Frame(SourceId::new("still"));
        let on = |shown: &Arc<crate::still::ShownStill>| {
            let mut planned = shot(vec![(
                "program",
                vec![
                    fill("red"),
                    placed(SourceRef::Frame(SourceId::new("still")), FULL),
                ],
            )]);
            let frame = Frame::from_still(Arc::clone(shown), 3);
            planned.frames.insert(SourceId::new("still"), frame.clone());
            planned.uploads.push((key.clone(), SourceId::new("still")));
            (planned, vec![(key.clone(), frame)])
        };
        let away = shot(vec![("program", vec![fill("red")])]);
        // One tick of the program stage: the program, then the warm scenes' stills.
        let tick = |compositor: &mut Compositor,
                    cache: &mut ResourceCache<GpuKey>,
                    shot: &Shot,
                    warm: &crate::runtime::WarmStills| {
            cache.begin_frame();
            let output = compose(
                compositor,
                (cache, &mut Chains::default()),
                (shot, zero()),
                View {
                    program: true,
                    ..View::default()
                },
                &LiveParams::default(),
                &Every(None),
                super::DrawAt::read(size),
            )
            .expect("compose");
            super::keep_warm_stills(compositor, cache, warm).expect("the warm stills");
            drop(cache.end_frame(compositor));
            output.pixels().expect("invariant: read back").pixel(32, 18)
        };
        let wait = |done: &dyn Fn() -> bool| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !done() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(2));
            }
            done()
        };

        // Shown for the first time on a warm scene: uploaded while the program shows
        // another scene, and its pixels let go of.
        let first = stills.show(Arc::new(jstream_sources::Still::new(
            Arc::new(pixels()),
            "first.png".into(),
            move || Ok(pixels()),
        )));
        let (planned, warm) = on(&first);
        let mut program = ResourceCache::new();
        program.draw_uploads_small(true);
        assert_eq!(tick(&mut compositor, &mut program, &away, &warm), Some(RED));
        assert!(program.get(&key).is_some(), "uploaded while warm");
        assert!(wait(&|| first.held().is_none()), "and let go of");
        assert_eq!(
            tick(&mut compositor, &mut program, &planned, &warm),
            Some(GREEN),
            "drawn on the first frame after the cut"
        );

        // Its pixels let go of on another program stage: a new stage's cache has no
        // texture of it, so its pixels are asked for while it is warm.
        let again = stills.show(Arc::new(jstream_sources::Still::new(
            Arc::new(pixels()),
            "again.png".into(),
            move || Ok(pixels()),
        )));
        let (planned, warm) = on(&again);
        let mut before = ResourceCache::new();
        before.draw_uploads_small(true);
        assert_eq!(
            tick(&mut compositor, &mut before, &planned, &Vec::new()),
            Some(GREEN)
        );
        assert!(wait(&|| again.held().is_none()), "let go of");
        let mut stage = ResourceCache::new();
        stage.draw_uploads_small(true);
        assert_eq!(tick(&mut compositor, &mut stage, &away, &warm), Some(RED));
        assert!(stage.get(&key).is_none(), "no pixels to upload yet");
        assert!(wait(&|| again.held().is_some()), "decoded again while warm");
        assert_eq!(tick(&mut compositor, &mut stage, &away, &warm), Some(RED));
        assert!(stage.get(&key).is_some(), "uploaded while warm");
        assert_eq!(
            tick(&mut compositor, &mut stage, &planned, &warm),
            Some(GREEN),
            "drawn on the first frame after the cut, never nothing"
        );
    }

    /// A shot measures how much each frame it draws is enlarged, against the frame's
    /// extent, the most of any of its items, and a chained source as 1.
    #[test]
    fn a_shot_measures_how_enlarged_its_frames_are() {
        use jstream_protocol::{ItemGeometry, Size};
        let boxed = Placement::Geometry(ItemGeometry {
            size: Size::try_new(64.0, 36.0).expect("positive"),
            ..ItemGeometry::covering_canvas(1920, 1080).expect("positive")
        });
        let half = Placement::Legacy(LegacyTransform {
            scale: [-0.5, 0.25],
            ..LegacyTransform::IDENTITY
        });
        let green = |placement| placed(SourceRef::Frame(SourceId::new("green")), placement);
        let mut planned = shot(vec![(
            "program",
            vec![fill("red"), green(boxed), green(half)],
        )]);
        let scales = |shot: &Shot| shot.scales().into_iter().collect::<Vec<_>>();
        assert_eq!(
            scales(&planned),
            [(SourceId::new("green"), 4.0), (SourceId::new("red"), 120.0)]
        );
        planned.frames.insert(SourceId::new("red"), dense_red());
        assert_eq!(scales(&planned)[1], (SourceId::new("red"), 120.0));
        planned.chains.insert(
            ChainOwner::Source(SourceId::new("red")),
            Chain {
                input: GpuKey::Frame(SourceId::new("red")),
                filters: Vec::new(),
                pad: None,
            },
        );
        assert_eq!(scales(&planned)[1], (SourceId::new("red"), 1.0));
    }

    /// #1168: a legacy item counts only when `legacy_quad` draws it. A scale of `1e35`
    /// on a 4096-wide frame overflows and counts as 0, and so does a corner that
    /// overflows after a turn or a shift to `f32::MAX`, and a crop that leaves nothing.
    /// The same `1e35` on a 1×1 frame still draws, and a scale that stays finite still
    /// counts.
    #[test]
    fn a_legacy_scale_that_draws_nothing_is_not_magnified() {
        let legacy = |scale: [f32; 2], rotation_deg: f32, position: [f32; 2]| {
            Placement::Legacy(LegacyTransform {
                position,
                scale,
                rotation_deg,
            })
        };
        let wide = frame(RED).placed_at(FrameSize::new(4096, 2160).expect("non-zero"));
        let tiny = frame(GREEN).placed_at(FrameSize::new(1, 1).expect("non-zero"));
        let mut cut = placed(
            SourceRef::Frame(SourceId::new("cut")),
            legacy([4.0, 4.0], 0.0, [0.0, 0.0]),
        );
        cut.crop = Crop {
            left: 4096,
            ..Crop::NONE
        };
        let mut planned = shot(vec![(
            "program",
            vec![
                placed(
                    SourceRef::Frame(SourceId::new("overflow")),
                    legacy([1e35, 1.0], 0.0, [0.0, 0.0]),
                ),
                placed(
                    SourceRef::Frame(SourceId::new("turned")),
                    legacy([8e34, -1.5e35], 45.0, [0.0, 0.0]),
                ),
                placed(
                    SourceRef::Frame(SourceId::new("shifted")),
                    legacy([1e34, 1.0], 0.0, [f32::MAX, 0.0]),
                ),
                placed(
                    SourceRef::Frame(SourceId::new("tiny")),
                    legacy([1e35, 1.0], 0.0, [0.0, 0.0]),
                ),
                placed(
                    SourceRef::Frame(SourceId::new("kept")),
                    legacy([3.0, -1.5], 0.0, [0.0, 0.0]),
                ),
                cut,
            ],
        )]);
        planned
            .frames
            .insert(SourceId::new("overflow"), wide.clone());
        planned.frames.insert(SourceId::new("turned"), wide.clone());
        planned
            .frames
            .insert(SourceId::new("shifted"), wide.clone());
        planned.frames.insert(SourceId::new("cut"), wide);
        planned.frames.insert(SourceId::new("tiny"), tiny);
        planned.frames.insert(SourceId::new("kept"), frame(GREEN));
        let scale = |id: &str| {
            planned
                .scales()
                .get(&SourceId::new(id))
                .copied()
                .unwrap_or(f32::NAN)
        };
        assert_eq!(scale("overflow"), 0.0, "the size overflows");
        assert_eq!(scale("turned"), 0.0, "a corner overflows after the turn");
        assert_eq!(scale("shifted"), 0.0, "a corner overflows past f32::MAX");
        assert_eq!(scale("cut"), 0.0, "the crop leaves nothing");
        assert_eq!(scale("tiny"), 1e35, "the same scale still draws on 1x1");
        assert_eq!(scale("kept"), 3.0, "a finite scale still counts");
    }

    /// A mix whose aspect ratio differs from the canvas shows the canvas fitted inside
    /// it with black bars, never stretched, and a `scene` mix draws its own
    /// scene, not the program.
    #[test]
    fn a_mix_letterboxes_the_canvas_and_draws_its_scene() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let square = FrameSize::new(32, 32).expect("invariant: non-zero");
        let mut shot = shot(vec![
            ("program", vec![fill("green")]),
            ("cam", vec![fill("red")]),
        ]);
        use jstream_protocol::VideoMixId;
        let side = VideoMixId::new("side");
        shot.mixes.insert(side.clone(), SceneId::new("cam"));
        shot.mix_passes
            .insert(SceneId::new("cam"), schedule(&shot, &SceneId::new("cam")));

        let mut draw = |mix: Option<&VideoMixId>| {
            cache.begin_frame();
            let output = compose(
                &mut compositor,
                (&mut cache, &mut Chains::default()),
                (&shot, zero()),
                View::mix(mix),
                &LiveParams::default(),
                &super::NoCaptures,
                super::DrawAt::read(square),
            )
            .expect("compose");
            drop(cache.end_frame(&compositor));
            output.pixels().expect("invariant: read back").clone()
        };
        let program = draw(None);
        // 1920x1080 fitted into 32x32 is 32x18, centred: rows 7 to 24.
        assert_eq!(program.pixel(16, 16), Some(GREEN));
        for y in [0, 5, 27, 31] {
            assert_eq!(program.pixel(16, y), Some([0, 0, 0, 255]), "bar at row {y}");
        }
        let cam = draw(Some(&side));
        assert_eq!(cam.pixel(16, 16), Some(RED));
        assert_eq!(cam.pixel(16, 0), Some([0, 0, 0, 255]));
    }

    /// A GPU capture is sampled where it is: with no program scene it is scaled to fill
    /// an output of another size, and a `display` source shows it where its item is.
    #[test]
    fn a_gpu_capture_fills_the_output_and_shows_in_display_sources() {
        use jstream_media::{ColorInfo, MediaTime, PixelFormat, Timebase, VideoFrameInfo};
        use jstream_platform::{FrameSync, GpuFrame, PlatformError, wgpu};
        use std::sync::Arc;

        #[derive(Debug)]
        struct Ready;
        impl FrameSync for Ready {
            fn stage(&self, _queue: &wgpu::Queue) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let extent = wgpu::Extent3d {
            width: 16,
            height: 9,
            depth_or_array_layers: 1,
        };
        let texture = compositor
            .device()
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("jstream-core-test-capture"),
                size: extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Bgra8UnormSrgb,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
        // Blue in BGRA order.
        let blue: Vec<u8> = std::iter::repeat_n([255, 0, 0, 255], 16 * 9)
            .flatten()
            .collect();
        compositor.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &blue,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16 * 4),
                rows_per_image: Some(9),
            },
            extent,
        );
        let frame = GpuFrame::new(
            texture,
            VideoFrameInfo {
                size: FrameSize::new(16, 9).expect("invariant: non-zero"),
                format: PixelFormat::Bgra8,
                color: ColorInfo::default(),
                pts: MediaTime::zero(Timebase::NANOS),
            },
            Arc::new(Ready),
        );
        let capture = CaptureFrame {
            version: 1,
            image: CaptureImage::Gpu(&frame),
        };
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");

        let empty = Shot::default();
        let out = frame_at(&mut compositor, &mut cache, &empty, Some(&capture), size);
        for (x, y) in [(0, 0), (16, 9), (31, 17)] {
            assert_eq!(out.pixel(x, y), Some([0, 0, 255, 255]), "({x}, {y})");
        }
        assert_eq!(
            Arc::strong_count(frame.sync()),
            1,
            "the cache keeps no hold past the frame"
        );

        // The capture (16x9) scaled by 60 covers the canvas's left half.
        let half = Placement::Legacy(LegacyTransform {
            scale: [60.0, 120.0],
            ..LegacyTransform::IDENTITY
        });
        let display = shot(vec![(
            "program",
            vec![fill("red"), placed(primary(), half)],
        )]);
        let out = frame_at(&mut compositor, &mut cache, &display, Some(&capture), size);
        assert_eq!(
            out.pixel(4, 9),
            Some([0, 0, 255, 255]),
            "the capture on the left"
        );
        assert_eq!(out.pixel(28, 9), Some(RED), "red on the right");
    }

    /// A live source's GPU frame (a browser page) is sampled as premultiplied sRGB by a
    /// compositor on its context, and draws nothing in one with a device of its own, such
    /// as `video.snapshot`'s, even where wgpu's device IDs coincide.
    #[test]
    fn a_gpu_source_frame_draws_only_on_its_own_context() {
        use jstream_media::{ColorInfo, MediaTime, PixelFormat, Timebase, VideoFrameInfo};
        use jstream_platform::{AdapterId, FrameSync, GpuContext, GpuFrame, PlatformError, wgpu};
        use std::sync::Arc;

        #[derive(Debug)]
        struct Ready;
        impl FrameSync for Ready {
            fn stage(&self, _queue: &wgpu::Queue) -> Result<(), PlatformError> {
                Ok(())
            }
        }

        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(device) = gpu() else { return };
        let Some(mut other) = gpu() else { return };
        let context = GpuContext::new(
            device.adapter().clone(),
            device.device().clone(),
            device.queue().clone(),
            AdapterId {
                luid: None,
                vendor: 0,
            },
            None,
        );
        let mut own = Compositor::on_context(&context);
        let extent = wgpu::Extent3d {
            width: 16,
            height: 9,
            depth_or_array_layers: 1,
        };
        let texture = own.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-core-test-page"),
            size: extent,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Bgra8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        // Red at alpha 128, premultiplied in code values, in BGRA order.
        let page: Vec<u8> = std::iter::repeat_n([0, 0, 128, 128], 16 * 9)
            .flatten()
            .collect();
        own.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &page,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(16 * 4),
                rows_per_image: Some(9),
            },
            extent,
        );
        let frame = GpuFrame::new(
            texture,
            VideoFrameInfo {
                size: FrameSize::new(16, 9).expect("invariant: non-zero"),
                format: PixelFormat::Bgra8,
                color: ColorInfo::default(),
                pts: MediaTime::zero(Timebase::NANOS),
            },
            Arc::new(Ready),
        );
        let mut page_shot = shot(vec![("program", vec![fill("green"), fill("page")])]);
        page_shot.blending = jstream_protocol::Blending::Linear;
        let page_id = SourceId::new("page");
        page_shot
            .frames
            .insert(page_id.clone(), Frame::from_gpu(frame, context.key(), 7));
        page_shot
            .uploads
            .push((GpuKey::Frame(page_id.clone()), page_id));
        let canvas = page_shot.canvas().expect("canvas");

        // Half the page's red over half the green, in linear light.
        let mut cache = ResourceCache::new();
        let out = frame_at(&mut own, &mut cache, &page_shot, None, canvas);
        let half = (linear_to_srgb(128.0 / 255.0) * 255.0).round() as u8;
        let rest = (linear_to_srgb(1.0 - 128.0 / 255.0) * 255.0).round() as u8;
        let [r, g, b, a] = out.pixel(960, 540).expect("inside");
        assert!(
            r.abs_diff(half) <= 2 && g.abs_diff(rest) <= 2 && b == 0 && a == 255,
            "{:?}, expected about {:?}",
            [r, g, b, a],
            [half, rest, 0, 255]
        );

        let mut cache = ResourceCache::new();
        let out = frame_at(&mut other, &mut cache, &page_shot, None, canvas);
        assert_eq!(out.pixel(960, 540), Some(GREEN), "the page draws nothing");
    }

    /// A nested scene that only shows a capture over all of its canvas is placed as the
    /// capture, with no layer drawn, and looks as it does drawn: its key holds
    /// the capture's texture, placed at the canvas's size. Moved off the canvas's box, it
    /// is drawn into a layer again.
    #[test]
    fn a_scene_of_one_whole_capture_is_placed_as_the_capture() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let canvas = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");
        let blue: Vec<u8> = std::iter::repeat_n([0, 0, 255, 255], 32 * 18)
            .flatten()
            .collect();
        let capture = CaptureFrame {
            version: 1,
            image: CaptureImage::Rgba { size, rgba: &blue },
        };
        let whole = jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("positive");
        let small = Placement::Geometry(jstream_protocol::ItemGeometry {
            size: jstream_protocol::Size::try_new(240.0, 135.0).expect("positive"),
            ..whole
        });
        let webcam = |placement| {
            shot(vec![
                ("program", vec![fill("red"), nest("webcam", small)]),
                ("webcam", vec![placed(primary(), placement)]),
            ])
        };
        let key = layer("webcam", 1);
        let mut cache = ResourceCache::new();
        cache.draw_uploads_small(true);
        let shown = webcam(Placement::Geometry(whole));
        for _ in 0..2 {
            let out = frame_at(&mut compositor, &mut cache, &shown, Some(&capture), canvas);
            assert_eq!(out.pixel(960, 540), Some([0, 0, 255, 255]), "the capture");
            assert_eq!(out.pixel(100, 100), Some(RED), "the program around it");
            let placed = cache.get(&key).expect("shared");
            let captured = cache
                .get(&GpuKey::Capture(CaptureKey::primary()))
                .expect("uploaded");
            assert!(
                placed.texture() == captured.texture(),
                "no layer of its own"
            );
            assert_eq!(placed.extent(), (1920, 1080));
        }
        let half = Placement::Geometry(jstream_protocol::ItemGeometry {
            size: jstream_protocol::Size::try_new(960.0, 1080.0).expect("positive"),
            ..whole
        });
        let off = webcam(half);
        let out = frame_at(&mut compositor, &mut cache, &off, Some(&capture), canvas);
        assert_eq!(out.pixel(960, 540), Some([0, 0, 255, 255]), "the capture");
        let placed = cache.get(&key).expect("a layer");
        let captured = cache
            .get(&GpuKey::Capture(CaptureKey::primary()))
            .expect("uploaded");
        assert!(
            placed.texture() != captured.texture(),
            "drawn into a layer again"
        );
    }

    /// A nested scene that shows a capture turned upside down over its canvas, its
    /// centre a rounding off, is placed as the capture too, mirrored both
    /// ways where it is placed: its right half shows on the left, as drawn.
    #[test]
    fn a_scene_of_one_whole_capture_turned_over_is_placed_as_the_capture() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let canvas = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let size = FrameSize::new(32, 18).expect("invariant: non-zero");
        // Blue on the left half, green on the right.
        let halves: Vec<u8> = (0..32 * 18)
            .flat_map(|i| if i % 32 < 16 { [0, 0, 255, 255] } else { GREEN })
            .collect();
        let capture = CaptureFrame {
            version: 1,
            image: CaptureImage::Rgba {
                size,
                rgba: &halves,
            },
        };
        let whole = jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("positive");
        let turned = jstream_protocol::ItemGeometry {
            center: jstream_protocol::Vec2::new(959.999_94, 539.999_94).expect("finite"),
            rotation_deg: jstream_protocol::Finite32::new(180.0).expect("finite"),
            ..whole
        };
        let small = |geometry: jstream_protocol::ItemGeometry| {
            Placement::Geometry(jstream_protocol::ItemGeometry {
                size: jstream_protocol::Size::try_new(240.0, 135.0).expect("positive"),
                ..geometry
            })
        };
        let key = layer("webcam", 1);
        for shown in [
            Placement::Geometry(turned),
            Placement::Geometry(jstream_protocol::ItemGeometry {
                flip_h: true,
                flip_v: true,
                ..whole
            }),
        ] {
            let shot = shot(vec![
                ("program", vec![fill("red"), nest("webcam", small(whole))]),
                ("webcam", vec![placed(primary(), shown)]),
            ]);
            let mut cache = ResourceCache::new();
            cache.draw_uploads_small(true);
            for _ in 0..2 {
                let out = frame_at(&mut compositor, &mut cache, &shot, Some(&capture), canvas);
                assert_eq!(
                    out.pixel(960 - 60, 540),
                    Some(GREEN),
                    "its right half on the left"
                );
                assert_eq!(
                    out.pixel(960 + 60, 540),
                    Some([0, 0, 255, 255]),
                    "and its left on the right"
                );
                let placed = cache.get(&key).expect("shared");
                let captured = cache
                    .get(&GpuKey::Capture(CaptureKey::primary()))
                    .expect("uploaded");
                assert!(
                    placed.texture() == captured.texture(),
                    "no layer of its own"
                );
            }
        }
    }

    /// A model's layer holds a part of the canvas in a few steps of size
    /// that hold its box, inside the canvas; at half the canvas or more, all of it.
    #[test]
    fn a_models_part_of_the_canvas_is_a_step_that_holds_its_box() {
        let canvas = (1920, 1080);
        let (window, size) = super::model_window([100, 200, 150, 70], canvas).expect("a part");
        assert_eq!(size, [192, 96]);
        assert_eq!((window.x, window.y, window.canvas), (100, 200, canvas));
        // At the far corner it stays inside the canvas.
        let (window, size) = super::model_window([1900, 1070, 20, 10], canvas).expect("a part");
        assert_eq!(size, [64, 64]);
        assert_eq!((window.x, window.y), (1856, 1016));
        // Off the canvas, the least step.
        assert_eq!(
            super::model_window([0, 0, 0, 0], canvas).map(|(_, size)| size),
            Some([64, 64])
        );
        assert_eq!(super::model_window([0, 0, 1500, 600], canvas), None);
        assert_eq!(super::percent_of([192, 96], 50), [96, 48]);
        assert_eq!(super::percent_of([192, 96], 100), [192, 96]);
    }

    /// A placement and crop mirrored for a layer that shows its picture mirrored: a
    /// legacy transform runs back from the far edge of the cropped picture, so it covers
    /// the same quad.
    #[test]
    fn a_mirrored_legacy_placement_covers_the_same_quad() {
        let transform = LegacyTransform {
            position: [100.0, 50.0],
            scale: [2.0, 3.0],
            rotation_deg: 90.0,
        };
        let crop = Crop {
            left: 2,
            top: 1,
            right: 0,
            bottom: 3,
        };
        let (placement, mirrored) =
            super::mirror_layer((Placement::Legacy(transform), crop), (16, 9), (true, true))
                .expect("mirrored");
        assert_eq!(
            (mirrored.left, mirrored.right, mirrored.top, mirrored.bottom),
            (0, 2, 3, 1)
        );
        let Placement::Legacy(turned) = placement else {
            panic!("still legacy");
        };
        // Cropped to 14x5, scaled to 28x15, turned a quarter: the far corner is at
        // (100 - 15, 50 + 28), where the mirrored one starts.
        assert!((turned.position[0] - 85.0).abs() < 1e-3, "{turned:?}");
        assert!((turned.position[1] - 78.0).abs() < 1e-3, "{turned:?}");
        assert_eq!(turned.scale, [-2.0, -3.0]);
    }

    /// A program scene with a video chain (a 1-pixel blur) showing scene `monitor` in a
    /// 240x135 box at the centre: red over its left half, green over the rest.
    fn chained_monitor() -> Shot {
        use jstream_graph::Graph;
        use serde_json::json;
        let geometry = |cx: f32, cy: f32, w: f32, h: f32| json!({"center": [cx, cy], "size": [w, h], "fit_mode": "stretch"});
        let edits = [
            json!({"type": "scene.create", "scene_id": "program", "name": "Program"}),
            json!({"type": "scene.create", "scene_id": "monitor", "name": "Monitor"}),
            json!({"type": "source.create", "source_id": "green", "name": "Green",
                   "kind": {"type": "builtin", "kind": "image"}}),
            json!({"type": "source.create", "source_id": "red", "name": "Red",
                   "kind": {"type": "builtin", "kind": "image"}}),
            json!({"type": "item.add", "scene_id": "monitor", "item_id": "green", "source_id": "green",
                   "geometry": geometry(960.0, 540.0, 1920.0, 1080.0)}),
            json!({"type": "item.add", "scene_id": "monitor", "item_id": "red", "source_id": "red",
                   "geometry": geometry(480.0, 540.0, 960.0, 1080.0)}),
            json!({"type": "source.create", "source_id": "mon", "name": "Monitor",
                   "kind": {"type": "scene", "scene_id": "monitor"}}),
            json!({"type": "item.add", "scene_id": "program", "item_id": "mon", "source_id": "mon",
                   "geometry": geometry(960.0, 540.0, 240.0, 135.0)}),
            json!({"type": "filter.add", "owner": {"type": "scene", "scene_id": "program"},
                   "chain": "video", "filter_id": "b", "kind": "blur",
                   "settings": {"radius": 1.0}}),
        ]
        .into_iter()
        .map(|edit| serde_json::from_value::<Edit>(edit).expect("an edit"))
        .collect::<Vec<_>>();
        let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
        graph.apply(&edits, None).expect("edits");
        let frames = BTreeMap::from([
            (
                SourceId::new("green"),
                Frame::new(1, 1, &GREEN, 1).expect("a pixel"),
            ),
            (
                SourceId::new("red"),
                Frame::new(1, 1, &RED, 1).expect("a pixel"),
            ),
        ]);
        super::plan(&graph, &frames)
    }

    /// A nested 2D scene shown small is drawn into a layer with that many pixels, on a
    /// cache that draws small, and looks as it does drawn whole: an eighth of
    /// the canvas each way is held at a quarter, placed at the canvas's size. A scene a
    /// video chain reads, and every layer on a cache that doesn't draw small, keeps the
    /// canvas's size. So does one under a scene with a chain, which the chains draw.
    #[test]
    fn a_nested_scene_shown_small_is_drawn_small() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let canvas = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let small = Placement::Geometry(jstream_protocol::ItemGeometry {
            size: jstream_protocol::Size::try_new(240.0, 135.0).expect("positive"),
            ..jstream_protocol::ItemGeometry::covering_canvas(1920, 1080).expect("positive")
        });
        // Red over the monitor's left half, green over the rest.
        let left = Placement::Legacy(LegacyTransform {
            scale: [60.0, 120.0],
            ..LegacyTransform::IDENTITY
        });
        let shown = shot(vec![
            ("program", vec![nest("monitor", small)]),
            (
                "monitor",
                vec![
                    fill("green"),
                    placed(SourceRef::Frame(SourceId::new("red")), left),
                ],
            ),
        ]);
        let key = layer("monitor", 1);
        let pass = shown
            .passes
            .iter()
            .find(|pass| pass.key == key)
            .expect("nested");
        assert!(super::drawn_small(&shown, pass));
        assert!((super::layer_need(&shown, None, &key, MAX_NESTING) - 0.125).abs() < 1e-6);
        let mut cache = ResourceCache::new();
        cache.draw_uploads_small(true);
        for _ in 0..3 {
            let out = frame_at(&mut compositor, &mut cache, &shown, None, canvas);
            assert_eq!(out.pixel(960 - 60, 540), Some(RED), "the monitor's left");
            assert_eq!(out.pixel(960 + 60, 540), Some(GREEN), "the monitor's right");
            let image = cache.get(&key).expect("a layer");
            assert_eq!(
                (image.width(), image.height(), image.extent()),
                (480, 270, (1920, 1080))
            );
        }
        let mut whole = ResourceCache::new();
        let out = frame_at(&mut compositor, &mut whole, &shown, None, canvas);
        assert_eq!(out.pixel(960 - 60, 540), Some(RED));
        let image = whole.get(&key).expect("a layer");
        assert_eq!((image.width(), image.height()), (1920, 1080));

        // Under a scene with a video chain, the chains draw it: still small, and still
        // as it looks whole.
        let mut chained = chained_monitor();
        let pass = chained
            .chain_steps
            .iter()
            .find_map(|step| match step {
                super::ChainStep::Pass(pass) if pass.key == key => Some(pass),
                _ => None,
            })
            .expect("the chains draw it");
        assert!(super::drawn_small(&chained, pass));
        let mut cache = ResourceCache::new();
        cache.draw_uploads_small(true);
        for _ in 0..3 {
            let out = frame_at(&mut compositor, &mut cache, &chained, None, canvas);
            assert_eq!(out.pixel(960 - 60, 540), Some(RED), "the monitor's left");
            assert_eq!(out.pixel(960 + 60, 540), Some(GREEN), "the monitor's right");
            let image = cache.get(&key).expect("a layer");
            assert_eq!((image.width(), image.height()), (480, 270));
        }

        // A chain that reads its layer as texels keeps it whole.
        chained.chains.insert(
            ChainOwner::Source(SourceId::new("reads")),
            Chain {
                input: key.clone(),
                filters: Vec::new(),
                pad: None,
            },
        );
        let pass = chained
            .chain_steps
            .iter()
            .find_map(|step| match step {
                super::ChainStep::Pass(pass) if pass.key == key => Some(pass),
                _ => None,
            })
            .expect("the chains draw it");
        assert!(!super::drawn_small(&chained, pass), "a chain reads it");
    }

    /// A nested scene with a resolution of its own is drawn with exactly those
    /// pixels, of any shape, whether the cache draws small or not and whether a chain
    /// reads it, placed at the canvas's size, and looks as it does drawn whole. Its
    /// keyframe scenes have their parent's; the program scene keeps the canvas's.
    #[test]
    fn a_nested_scene_with_a_resolution_is_drawn_with_it() {
        use serde_json::json;
        let pinned = |shot: &Shot| {
            let key = layer("monitor", 1);
            shot.passes
                .iter()
                .chain(shot.chain_steps.iter().filter_map(|step| match step {
                    super::ChainStep::Pass(pass) => Some(&**pass),
                    _ => None,
                }))
                .find(|pass| pass.key == key)
                .and_then(|pass| super::pinned(shot, pass))
        };
        let mut chained = chained_monitor();
        assert_eq!(pinned(&chained), None, "none of its own");
        let resolution = |scene: &str| {
            serde_json::from_value::<Edit>(json!({"type": "scene.set_options",
                "scene_id": scene, "resolution": {"width": 64, "height": 128}}))
            .expect("an edit")
        };
        let planned = {
            use jstream_graph::Graph;
            let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
            let edits = [
                json!({"type": "scene.create", "scene_id": "program", "name": "Program"}),
                json!({"type": "scene.create", "scene_id": "monitor", "name": "Monitor"}),
                json!({"type": "source.create", "source_id": "mon", "name": "Monitor",
                       "kind": {"type": "scene", "scene_id": "monitor"}}),
                json!({"type": "item.add", "scene_id": "program", "item_id": "mon",
                       "source_id": "mon"}),
                json!({"type": "source.create", "source_id": "red", "name": "Red",
                       "kind": {"type": "builtin", "kind": "color"}}),
                json!({"type": "item.add", "scene_id": "monitor", "item_id": "red",
                       "source_id": "red"}),
            ]
            .into_iter()
            .map(|edit| serde_json::from_value::<Edit>(edit).expect("an edit"))
            .collect::<Vec<_>>();
            graph.apply(&edits, None).expect("edits");
            graph
                .apply(&[resolution("monitor")], None)
                .expect("a resolution");
            graph
                .apply(&[resolution("program")], None)
                .expect("the program scene's too");
            super::plan(&graph, &BTreeMap::new())
        };
        let size = FrameSize::new(64, 128).ok();
        assert_eq!(pinned(&planned), size);
        let program = planned
            .passes
            .iter()
            .find(|pass| pass.depth == 0)
            .expect("the program's pass");
        assert_eq!(
            super::pinned(&planned, program),
            None,
            "the program keeps the canvas"
        );

        // Drawn with those pixels, a chain over the program reading it or not.
        chained.resolutions.insert(
            SceneId::new("monitor"),
            FrameSize::new(64, 128).expect("a size"),
        );
        chained.chain_steps = super::schedule_chains(&chained);
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let canvas = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let key = layer("monitor", 1);
        for small in [true, false] {
            let mut cache = ResourceCache::new();
            cache.draw_uploads_small(small);
            for _ in 0..2 {
                let out = frame_at(&mut compositor, &mut cache, &chained, None, canvas);
                assert_eq!(out.pixel(960 - 60, 540), Some(RED), "the monitor's left");
                assert_eq!(out.pixel(960 + 60, 540), Some(GREEN), "the monitor's right");
                let image = cache.get(&key).expect("a layer");
                assert_eq!(
                    (image.width(), image.height(), image.extent()),
                    (64, 128, (1920, 1080))
                );
            }
        }
    }

    /// A nested scene with a size of its own is the box of that size centred
    /// on the canvas: its layer stands for that box, with its pixels unless a resolution
    /// says otherwise, and what lies outside the box isn't shown. Without one, the same
    /// scene shows its whole canvas.
    #[test]
    fn a_nested_scene_with_a_size_shows_its_box() {
        use jstream_graph::Graph;
        use serde_json::json;
        let geometry = |cx: f32, cy: f32, w: f32, h: f32| json!({"center": [cx, cy], "size": [w, h], "fit_mode": "stretch"});
        let planned = |options: serde_json::Value| {
            let mut edits = vec![
                json!({"type": "scene.create", "scene_id": "program", "name": "Program"}),
                json!({"type": "scene.create", "scene_id": "monitor", "name": "Monitor"}),
                json!({"type": "source.create", "source_id": "green", "name": "Green",
                       "kind": {"type": "builtin", "kind": "image"}}),
                json!({"type": "source.create", "source_id": "red", "name": "Red",
                       "kind": {"type": "builtin", "kind": "image"}}),
                json!({"type": "item.add", "scene_id": "monitor", "item_id": "green",
                       "source_id": "green", "geometry": geometry(960.0, 540.0, 1920.0, 1080.0)}),
                // Red over the canvas's left quarter, outside a centred box half as wide.
                json!({"type": "item.add", "scene_id": "monitor", "item_id": "red",
                       "source_id": "red", "geometry": geometry(240.0, 540.0, 480.0, 1080.0)}),
                json!({"type": "source.create", "source_id": "mon", "name": "Monitor",
                       "kind": {"type": "scene", "scene_id": "monitor"}}),
                json!({"type": "item.add", "scene_id": "program", "item_id": "mon",
                       "source_id": "mon", "geometry": geometry(960.0, 540.0, 240.0, 270.0)}),
            ];
            if let serde_json::Value::Object(options) = options {
                let mut edit = options;
                edit.insert("type".into(), json!("scene.set_options"));
                edit.insert("scene_id".into(), json!("monitor"));
                edits.push(serde_json::Value::Object(edit));
            }
            let edits = edits
                .into_iter()
                .map(|edit| serde_json::from_value::<Edit>(edit).expect("an edit"))
                .collect::<Vec<_>>();
            let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
            graph.apply(&edits, None).expect("edits");
            let frames = BTreeMap::from([
                (
                    SourceId::new("green"),
                    Frame::new(1, 1, &GREEN, 1).expect("a pixel"),
                ),
                (
                    SourceId::new("red"),
                    Frame::new(1, 1, &RED, 1).expect("a pixel"),
                ),
            ]);
            super::plan(&graph, &frames)
        };
        let whole = planned(json!(null));
        let sized = planned(json!({"size": {"width": 960, "height": 1080}}));
        let scaled = planned(json!({"size": {"width": 960, "height": 1080},
                                    "resolution": {"width": 64, "height": 128}}));
        let key = layer("monitor", 1);
        let pass = sized
            .passes
            .iter()
            .find(|pass| pass.key == key)
            .expect("nested");
        assert_eq!(
            super::layout_of(&sized, pass, FrameSize::new(1920, 1080).expect("a size")),
            (FrameSize::new(960, 1080).expect("a size"), [480.0, 0.0])
        );
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let canvas = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        for (shot, left, texels) in [
            (&whole, RED, None),
            (&sized, GREEN, Some((960, 1080))),
            (&scaled, GREEN, Some((64, 128))),
        ] {
            let mut cache = ResourceCache::new();
            cache.draw_uploads_small(true);
            for _ in 0..2 {
                let out = frame_at(&mut compositor, &mut cache, shot, None, canvas);
                assert_eq!(
                    out.pixel(960 - 110, 540),
                    Some(left),
                    "the monitor's left edge"
                );
                assert_eq!(out.pixel(960 + 60, 540), Some(GREEN), "the monitor's right");
            }
            if let Some(texels) = texels {
                let image = cache.get(&key).expect("a layer");
                assert_eq!(
                    ((image.width(), image.height()), image.extent()),
                    (texels, (960, 1080))
                );
            }
        }
    }

    /// A nested 3D scene with a size or a resolution of its own is drawn with
    /// its own pixels, its view depth too, and shows the box of its size centred on the
    /// canvas as its camera sees it there: cards on the canvas outside the box aren't
    /// shown, whichever way the box is narrower than the canvas. A resolution of another
    /// shape than the box gives as many pixels in the box's shape. Without either, the
    /// same scene shows its whole canvas at the canvas's pixels.
    #[test]
    fn a_nested_3d_scene_is_drawn_at_its_own_size() {
        use jstream_graph::Graph;
        use serde_json::json;
        let geometry = |cx: f32, cy: f32, w: f32, h: f32| json!({"center": [cx, cy], "size": [w, h], "fit_mode": "stretch"});
        let planned = |options: serde_json::Value| {
            let camera = serde_json::to_value(jstream_protocol::SceneCamera::framing(
                jstream_protocol::Canvas::DEFAULT,
            ))
            .expect("a camera");
            let mut edits = vec![
                json!({"type": "scene.create", "scene_id": "program", "name": "Program"}),
                json!({"type": "scene.create", "scene_id": "monitor", "name": "Monitor"}),
                json!({"type": "scene.set_camera", "scene_id": "monitor", "camera": camera}),
                json!({"type": "source.create", "source_id": "green", "name": "Green",
                       "kind": {"type": "builtin", "kind": "image"}}),
                json!({"type": "source.create", "source_id": "red", "name": "Red",
                       "kind": {"type": "builtin", "kind": "image"}}),
                json!({"type": "item.add", "scene_id": "monitor", "item_id": "green",
                       "source_id": "green", "geometry": geometry(960.0, 540.0, 1920.0, 1080.0)}),
                // Red over the canvas's left quarter and its top quarter, outside a centred
                // box half as wide, or half as wide and half as high.
                json!({"type": "item.add", "scene_id": "monitor", "item_id": "left",
                       "source_id": "red", "geometry": geometry(240.0, 540.0, 480.0, 1080.0)}),
                json!({"type": "item.add", "scene_id": "monitor", "item_id": "top",
                       "source_id": "red", "geometry": geometry(960.0, 135.0, 1920.0, 270.0)}),
                // A filter that reads the view depth, far beyond everything: it changes no
                // pixel.
                json!({"type": "filter.add", "owner": {"type": "scene", "scene_id": "monitor"},
                       "chain": "video", "filter_id": "fog", "kind": "depth_fog",
                       "settings": {"mode": "linear", "color": "#ffffffff", "start_px": 90000.0,
                                    "end_px": 99000.0, "max": 1.0, "background": false}}),
                json!({"type": "source.create", "source_id": "mon", "name": "Monitor",
                       "kind": {"type": "scene", "scene_id": "monitor"}}),
                json!({"type": "item.add", "scene_id": "program", "item_id": "mon",
                       "source_id": "mon", "geometry": geometry(960.0, 540.0, 240.0, 270.0)}),
            ];
            if let serde_json::Value::Object(options) = options {
                let mut edit = options;
                edit.insert("type".into(), json!("scene.set_options"));
                edit.insert("scene_id".into(), json!("monitor"));
                edits.push(serde_json::Value::Object(edit));
            }
            let edits = edits
                .into_iter()
                .map(|edit| serde_json::from_value::<Edit>(edit).expect("an edit"))
                .collect::<Vec<_>>();
            let mut graph = Graph::new().with_kinds(crate::kinds::builtin());
            graph.apply(&edits, None).expect("edits");
            let frames = BTreeMap::from([
                (
                    SourceId::new("green"),
                    Frame::new(1, 1, &GREEN, 1).expect("a pixel"),
                ),
                (
                    SourceId::new("red"),
                    Frame::new(1, 1, &RED, 1).expect("a pixel"),
                ),
            ]);
            super::plan(&graph, &frames)
        };
        let size = |w: u32, h: u32| json!({"width": w, "height": h});
        let cases = [
            // Options, the monitor's left edge and top edge, its layer's pixels and extent.
            (json!(null), (RED, RED), ((1920, 1080), (1920, 1080))),
            (
                json!({"size": size(960, 1080)}),
                (GREEN, RED),
                ((960, 1080), (960, 1080)),
            ),
            (
                json!({"size": size(960, 540)}),
                (GREEN, GREEN),
                ((960, 540), (960, 540)),
            ),
            (
                json!({"size": size(960, 1080), "resolution": size(96, 108)}),
                (GREEN, RED),
                ((96, 108), (960, 1080)),
            ),
            // 64 × 128 is another shape: as many pixels, 8192, in the box's.
            (
                json!({"size": size(960, 1080), "resolution": size(64, 128)}),
                (GREEN, RED),
                ((85, 96), (960, 1080)),
            ),
            // A resolution alone keeps the canvas's box.
            (
                json!({"resolution": size(480, 270)}),
                (RED, RED),
                ((480, 270), (1920, 1080)),
            ),
        ];
        // Its filter draws it once into its composite, which the filter reads.
        let key = GpuKey::Composite(SceneId::new("monitor"));
        let depth = GpuKey::ViewDepth(SceneId::new("monitor"));
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let canvas = FrameSize::new(1920, 1080).expect("invariant: non-zero");
        let near = |got: Option<[u8; 4]>, want: [u8; 4]| {
            got.is_some_and(|got| got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 8))
        };
        for (options, (left, top), (texels, extent)) in cases {
            let shot = planned(options.clone());
            let mut cache = ResourceCache::new();
            for _ in 0..2 {
                let out = frame_at(&mut compositor, &mut cache, &shot, None, canvas);
                let at_left = out.pixel(960 - 110, 540);
                let at_top = out.pixel(960, 540 - 125);
                assert!(
                    near(at_left, left),
                    "{options}: the monitor's left edge {at_left:?}"
                );
                assert!(
                    near(at_top, top),
                    "{options}: the monitor's top edge {at_top:?}"
                );
                let middle = out.pixel(960, 540);
                assert!(near(middle, GREEN), "{options}: its middle {middle:?}");
            }
            let image = cache.get(&key).expect("a layer");
            assert_eq!(
                ((image.width(), image.height()), image.extent()),
                (texels, extent),
                "{options}: its layer"
            );
            let view = cache.get(&depth).expect("its view depth");
            assert_eq!(
                (view.width(), view.height()),
                texels,
                "{options}: its view depth"
            );
        }
    }

    /// Frame after frame of the same shot reuses every texture: the nested-scene layers
    /// and the uploads stay in the cache, and nothing is retired. A shot without nesting
    /// retires the layers, which come back once the GPU has finished with them.
    #[test]
    fn nested_scene_layers_are_reused_across_frames() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let nested = chain(2);
        let canvas = nested.canvas().expect("canvas");
        let _ = frame_at(&mut compositor, &mut cache, &nested, None, canvas);
        let layers = [layer("s1", 1), layer("s2", 2)];
        let textures: Vec<_> = layers
            .iter()
            .map(|key| cache.get(key).expect("a layer").texture().clone())
            .collect();
        let live = cache.live();
        for _ in 0..3 {
            let out = frame_at(&mut compositor, &mut cache, &nested, None, canvas);
            assert_eq!(out.pixel(960, 540), Some(GREEN));
        }
        for (key, texture) in layers.iter().zip(&textures) {
            assert!(
                cache.get(key).expect("still cached").texture() == texture,
                "{key:?} kept its texture"
            );
        }
        assert_eq!((cache.live(), cache.pending()), (live, 0));

        let flat = shot(vec![("program", vec![fill("red")])]);
        let out = frame_at(&mut compositor, &mut cache, &flat, None, canvas);
        assert_eq!(out.pixel(960, 540), Some(RED));
        assert!(cache.get(&layers[0]).is_none(), "no longer referenced");
        // The next frame's readback waits for the GPU, which passes the fence of the
        // frame that last used the layers.
        let _ = frame_at(&mut compositor, &mut cache, &flat, None, canvas);
        assert_eq!(cache.pending(), 0, "freed after the frame fence");
    }

    /// Mixes drawn on different ticks keep their layers: on a tick where only the
    /// program (drawn straight at the canvas size) is due, the half-rate mix claims the
    /// program layer it fits from, so nothing is retired or allocated tick after tick.
    #[test]
    fn a_mix_keeps_its_layers_between_the_ticks_it_draws_on() {
        let _gpu = crate::tests::one_gpu_test_at_a_time();
        let Some(mut compositor) = gpu() else { return };
        let mut cache = ResourceCache::new();
        let nested = chain(2);
        let canvas = nested.canvas().expect("canvas");
        let small = FrameSize::new(32, 18).expect("invariant: non-zero");
        use jstream_protocol::VideoMixId;
        let half = VideoMixId::new("half");
        let mut chains = Chains::default();
        let mut tick = |cache: &mut ResourceCache<GpuKey>, index: u32| {
            cache.begin_frame();
            compose(
                &mut compositor,
                (&mut *cache, &mut chains),
                (&nested, zero()),
                View::default(),
                &LiveParams::default(),
                &super::NoCaptures,
                super::DrawAt::read(canvas),
            )
            .expect("program");
            if index.is_multiple_of(2) {
                compose(
                    &mut compositor,
                    (&mut *cache, &mut chains),
                    (&nested, zero()),
                    View::mix(Some(&half)),
                    &LiveParams::default(),
                    &super::NoCaptures,
                    super::DrawAt::read(small),
                )
                .expect("half");
            } else {
                claim_layers(
                    &mut compositor,
                    (&mut *cache, &mut chains),
                    &nested,
                    View::mix(Some(&half)),
                    small,
                )
                .expect("claim");
            }
            drop(cache.end_frame(&compositor));
        };
        tick(&mut cache, 0);
        let program = cache
            .get(&GpuKey::Program)
            .expect("the mix's layer")
            .texture()
            .clone();
        let live = cache.live();
        for index in 1..6 {
            tick(&mut cache, index);
            assert_eq!((cache.live(), cache.pending()), (live, 0), "tick {index}");
            assert!(
                cache.get(&GpuKey::Program).expect("kept").texture() == &program,
                "tick {index} kept the program layer"
            );
        }
    }

    /// #1073: no adapter is `action_failed`, and on Linux names the driver to install.
    #[test]
    fn no_adapter_is_action_failed_and_names_the_driver() {
        let error = super::from_render(RenderError::NoAdapter {
            detail: "vulkan drivers/libraries could not be loaded".into(),
        });
        let ProtocolError::ActionFailed { reason } = &error else {
            panic!("{error:?}");
        };
        assert!(
            reason.starts_with("no wgpu adapter: vulkan drivers"),
            "{reason}"
        );
        assert_eq!(
            reason.contains("mesa-vulkan-drivers"),
            cfg!(target_os = "linux"),
            "{reason}"
        );
        assert!(is_no_adapter(&error));
        // Any other render failure is still the engine's.
        assert!(matches!(
            super::from_render(RenderError::Device {
                detail: "lost".into()
            }),
            ProtocolError::Internal { .. }
        ));
    }

    /// A failed adapter open is answered from the cache until its wait is over, and
    /// the wait doubles with each failure in a row, up to the cap.
    #[test]
    fn a_failed_open_is_cached_with_backoff() {
        let error = ProtocolError::Internal {
            reason: "no wgpu adapter".into(),
        };
        let start = Instant::now();
        let mut backoff = OpenBackoff::default();
        assert!(backoff.cached(start).is_none(), "nothing failed yet");
        backoff.failed(error.clone(), start);
        assert_eq!(backoff.cached(start), Some(error.clone()));
        assert_eq!(
            backoff.cached(start + FIRST_RETRY - Duration::from_millis(1)),
            Some(error.clone())
        );
        let retry = start + FIRST_RETRY;
        assert!(backoff.cached(retry).is_none(), "the wait is over");
        backoff.failed(error.clone(), retry);
        assert!(backoff.cached(retry + FIRST_RETRY).is_some(), "doubled");
        assert!(backoff.cached(retry + FIRST_RETRY * 2).is_none());
        let mut at = retry;
        for _ in 0..20 {
            at += MAX_RETRY;
            backoff.failed(error.clone(), at);
        }
        assert!(backoff.cached(at + MAX_RETRY).is_none(), "capped");
        backoff.opened();
        assert!(backoff.cached(at).is_none(), "an open clears it");
    }

    #[test]
    fn canvas_is_capped_on_its_longest_side() {
        assert_eq!(fit(1920, 1080), (1280, 720));
        assert_eq!(fit(1080, 1920), (720, 1280));
        assert_eq!(fit(640, 360), (640, 360));
        assert_eq!(fit(100, 2000), (64, 1280));
    }

    #[test]
    fn base64_round_trips_and_pads() {
        for bytes in [
            b"".as_slice(),
            b"a".as_slice(),
            b"ab".as_slice(),
            b"abc".as_slice(),
            b"abcd".as_slice(),
        ] {
            let text = base64(bytes);
            assert!(!text.contains('\n'), "{text}");
            assert_eq!(decode_base64(&text).expect("decodes"), bytes);
        }
        assert_eq!(base64(&[0xff]), "/w==");
    }

    #[test]
    fn png_round_trips_one_pixel() {
        let png = encode_png(1, 1, &[1, 2, 3, 4]).expect("encodes");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let (w, h, rgba) = decode_png(&png).expect("decodes");
        assert_eq!((w, h, rgba.as_slice()), (1, 1, [1, 2, 3, 4].as_slice()));
    }

    #[test]
    fn a_frame_must_be_non_empty_rgba() {
        assert_eq!(
            Frame::new(0, 1, &[], 1).unwrap_err(),
            SourceFrameError::Empty
        );
        assert_eq!(
            Frame::new(2, 2, &[0, 0, 0, 0], 1).unwrap_err(),
            SourceFrameError::Length {
                width: 2,
                height: 2,
                expected: 16,
                len: 4,
            }
        );
        let frame = Frame::new(1, 1, &[9, 8, 7, 6], 3).expect("one pixel");
        assert_eq!(frame.rgba(), &[9, 8, 7, 6]);
    }

    /// A snapshot or a frame sheet queued behind scenes to prime is served before
    /// them, and the primes still follow in their order.
    #[test]
    fn a_picture_queued_behind_primes_is_served_first() {
        use super::{Job, ReplyTx, Shot, Work, next_job};
        use std::collections::VecDeque;
        let at = MediaTime::zero(Timebase::MILLIS);
        let prime = |ms: i64| Job {
            work: Work::Prime {
                shot: Some(Box::new(Shot::default())),
                at: MediaTime::new(ms, Timebase::MILLIS),
                scene: None,
                then: None,
            },
            reply: ReplyTx { slot: None },
        };
        let sheet = || Job {
            work: Work::Sheet(Box::new(crate::frames::Sheet {
                samples: Vec::new(),
                start: at,
                answer: crate::frames::query_answer,
            })),
            reply: ReplyTx { slot: None },
        };
        let (queue, jobs) = std::sync::mpsc::channel();
        let mut primes = VecDeque::new();
        for job in [prime(1), prime(2), sheet()] {
            queue.send(job).expect("the queue is open");
        }
        let kind = |job: Option<Job>| match job.map(|job| job.work) {
            Some(Work::Prime { at, .. }) if at == MediaTime::new(1, Timebase::MILLIS) => {
                "prime 1".to_owned()
            }
            Some(Work::Prime { .. }) => "prime 2".into(),
            Some(Work::Sheet(_)) => "sheet".into(),
            Some(Work::Picture { .. }) => "picture".into(),
            None => "none".into(),
        };
        assert_eq!(kind(next_job(&jobs, &mut primes)), "sheet");
        assert_eq!(kind(next_job(&jobs, &mut primes)), "prime 1");
        // One that arrives while a prime is drawn goes ahead of the primes left.
        queue.send(sheet()).expect("the queue is open");
        assert_eq!(kind(next_job(&jobs, &mut primes)), "sheet");
        // A closed queue still leaves its primes to draw.
        drop(queue);
        assert_eq!(kind(next_job(&jobs, &mut primes)), "prime 2");
        assert_eq!(kind(next_job(&jobs, &mut primes)), "none");
    }

    /// Under the temporal pass a model in its own layer, which it
    /// doesn't smooth, is drawn with 4 samples at least; one in economy, and the
    /// switch's own count otherwise. (A floor's mirror draws with one.)
    #[test]
    fn the_temporal_pass_draws_what_it_leaves_with_4_samples_at_least() {
        use jstream_protocol::{PostAntialiasing, RenderFeatures};
        let at = |samples: u32, post: PostAntialiasing, economy: bool| {
            let features = RenderFeatures {
                model_antialiasing: samples,
                model_post_antialiasing: post,
                ..RenderFeatures::DEFAULT
            };
            super::model_samples(features, economy)
        };
        assert_eq!(at(1, PostAntialiasing::Temporal, false), 4);
        assert_eq!(at(8, PostAntialiasing::Temporal, false), 8);
        assert_eq!(at(1, PostAntialiasing::Temporal, true), 1);
        assert_eq!(at(1, PostAntialiasing::Fxaa, false), 1);
        assert_eq!(at(2, PostAntialiasing::Off, false), 2);
    }

    /// A prime of a scene an edit changed takes the place of one of the same scene still
    /// waiting, where it waited; one of another scene, or of none, queues behind.
    #[test]
    fn a_scenes_newer_prime_replaces_the_one_waiting() {
        use super::{Job, ReplyTx, Shot, Work, next_job};
        use std::collections::VecDeque;
        let prime = |ms: i64, scene: Option<&str>| Job {
            work: Work::Prime {
                shot: Some(Box::new(Shot::default())),
                at: MediaTime::new(ms, Timebase::MILLIS),
                scene: scene.map(SceneId::new),
                then: None,
            },
            reply: ReplyTx { slot: None },
        };
        let (queue, jobs) = std::sync::mpsc::channel();
        let mut primes = VecDeque::new();
        for job in [
            prime(1, Some("a")),
            prime(2, Some("b")),
            prime(3, None),
            prime(4, Some("a")),
            prime(5, None),
        ] {
            queue.send(job).expect("the queue is open");
        }
        drop(queue);
        let mut order = Vec::new();
        while let Some(job) = next_job(&jobs, &mut primes) {
            if let Work::Prime { at, .. } = job.work {
                order.push(at.ticks());
            }
        }
        assert_eq!(order, [4, 2, 3, 5]);
    }

    /// What waits on a prime runs on the snapshot thread even when it can't draw the
    /// prime: here no GPU context is shared, so the prime is skipped and the wait ends.
    #[test]
    fn what_waits_on_a_prime_runs_when_the_prime_is_skipped() {
        use super::{SharedGpu, Shot, SnapshotWorker};
        use std::sync::Arc;
        let worker = SnapshotWorker::new(Arc::new(SharedGpu::default()));
        let (done, waited) = std::sync::mpsc::channel();
        worker.prime_then(
            Shot::default(),
            MediaTime::zero(Timebase::MILLIS),
            Box::new(move || {
                let thread = std::thread::current().name().map(str::to_owned);
                let _ = done.send(thread);
            }),
        );
        let thread = waited
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("the wait ends");
        assert_eq!(thread.as_deref(), Some("jstream-snapshot"));
    }
}

#[cfg(test)]
mod scene_model_tests {
    use super::{ChainOwner, SceneModel, SceneModels};
    use jstream_protocol::{ItemId, SceneId, SourceId};

    fn table(models: &[(&str, bool)]) -> SceneModels {
        surfacing(models, false)
    }

    fn surfacing(models: &[(&str, bool)], surfaces: bool) -> SceneModels {
        SceneModels {
            models: models
                .iter()
                .map(|&(item, tracked)| {
                    (
                        ItemId::new(item),
                        SceneModel {
                            owner: ChainOwner::Item(SceneId::new("s"), ItemId::new(item)),
                            source: SourceId::new(item),
                            lit: false,
                            tracked,
                            surfaces,
                        },
                    )
                })
                .collect(),
        }
    }

    /// #1885: a model a running Move's track draws is drawn into its own layer, so the
    /// shared pass leaves it out. It still counts towards the two that make the scene
    /// share, so its neighbour is drawn the same while the Move runs.
    #[test]
    fn a_tracked_model_is_left_out_of_the_shared_pass_but_still_counts() {
        let models = table(&[("a", true), ("b", false)]);
        assert!(models.shares_focused(false), "two models can share");
        assert!(
            models.sharing(&ItemId::new("a")).is_none(),
            "a track draws a"
        );
        assert!(
            models.sharing(&ItemId::new("b")).is_some(),
            "the pass draws b"
        );
        assert!(
            !table(&[("b", false)]).shares_focused(false),
            "one model keeps its layer"
        );
    }

    /// A model alone in its scene shares only where its own layer would hold
    /// the whole canvas: it writes the scene's surface buffer, or the camera has depth
    /// of field. Otherwise it keeps a layer that may hold only the part it covers.
    #[test]
    fn a_lone_model_shares_where_its_own_layer_would_fill_the_canvas() {
        assert!(
            !table(&[]).shares_focused(true),
            "no model, nothing to share"
        );
        assert!(
            !table(&[("a", false)]).shares_focused(false),
            "a windowed layer"
        );
        assert!(
            table(&[("a", false)]).shares_focused(true),
            "depth of field"
        );
        assert!(
            surfacing(&[("a", false)], true).shares_focused(false),
            "it writes the surface buffer"
        );
    }
}

#[cfg(test)]
mod near_shadow_tests {
    use super::{near_light_camera, whole_map_distance};
    use jstream_protocol::{Canvas, Finite32, SceneCamera, Vec3};

    const CANVAS: Canvas = Canvas {
        width: 1920,
        height: 1080,
    };

    fn sun() -> jstream_render::SceneLight {
        jstream_render::SceneLight {
            kind: jstream_render::LightKind::Directional,
            position: [0.0; 3],
            aim: [0.3, 0.8, -0.5],
            color: jstream_render::Color::rgb(1.0, 1.0, 1.0),
            intensity: 2.0,
            range_px: 0.0,
            cone_deg: 45.0,
            softness: 0.35,
        }
    }

    fn camera(at: [f32; 3], target: [f32; 3]) -> SceneCamera {
        SceneCamera {
            position: Vec3::new(at[0], at[1], at[2]).expect("finite"),
            target: Vec3::new(target[0], target[1], target[2]).expect("finite"),
            fov_deg: Finite32::new(54.0).expect("finite"),
            roll_deg: Finite32::ZERO,
            depth_sort: false,
            focus_px: None,
            blur_px: Finite32::ZERO,
            autofocus: false,
            fixed_aperture: false,
        }
    }

    // A map's texel across, at its target, in scene pixels.
    fn texel(view: SceneCamera) -> f64 {
        let at = view.position;
        let to = view.target;
        let distance = f64::from(
            ((at.x.get() - to.x.get()).powi(2)
                + (at.y.get() - to.y.get()).powi(2)
                + (at.z.get() - to.z.get()).powi(2))
            .sqrt(),
        );
        2.0 * distance * (f64::from(view.fov_deg.get()).to_radians() * 0.5).tan()
            / f64::from(jstream_render::SHADOW_MAP_PX)
    }

    /// A camera close inside a large scene gets a near map several times
    /// sharper than the whole map, with shadows' edges kept as wide in the scene.
    #[test]
    fn a_camera_inside_a_large_scene_gets_a_much_sharper_near_map() {
        let radius = 2500.0;
        let bounds = Some(([960.0, 540.0, 0.0], radius));
        let close = camera([960.0, 300.0, -200.0], [960.0, 790.0, -600.0]);
        let (near, softness) =
            near_light_camera(&sun(), bounds, (close, CANVAS), 0.35).expect("a near map");
        let whole = 2.0 * whole_map_distance(radius) * 15f64.to_radians().tan()
            / f64::from(jstream_render::SHADOW_MAP_PX);
        assert!(texel(near) * 3.0 < whole, "{} against {whole}", texel(near));
        assert!(
            softness > 0.35,
            "its disc covers more of its texels: {softness}"
        );
    }

    /// The near map looks from the whole map's eye, so both maps cast a shadow from the
    /// same point and put it in the same place.
    #[test]
    fn the_near_map_casts_from_the_whole_maps_eye() {
        let bounds = Some(([960.0, 540.0, 0.0], 2500.0));
        let close = camera([960.0, 300.0, -200.0], [960.0, 790.0, -600.0]);
        let (near, _) =
            near_light_camera(&sun(), bounds, (close, CANVAS), 0.35).expect("a near map");
        let whole = super::light_camera(&sun(), bounds).expect("a whole map");
        let gap = (near.position.x.get() - whole.position.x.get()).abs()
            + (near.position.y.get() - whole.position.y.get()).abs()
            + (near.position.z.get() - whole.position.z.get()).abs();
        assert!(gap < 0.01, "{gap}");
    }

    /// A camera that moves less than a near map's texel keeps the same view, so its map
    /// is kept and its shadows don't crawl.
    #[test]
    fn a_tiny_camera_move_keeps_the_near_map() {
        let bounds = Some(([960.0, 540.0, 0.0], 2500.0));
        let at = |dx: f32| {
            near_light_camera(
                &sun(),
                bounds,
                (
                    camera([960.0 + dx, 300.0, -200.0], [960.0 + dx, 790.0, -600.0]),
                    CANVAS,
                ),
                0.35,
            )
            .expect("a near map")
            .0
        };
        let still = at(0.0);
        assert!(
            (1..20).any(|i| at(i as f32 * 0.01) == still),
            "some sub-texel moves keep the view"
        );
        assert_ne!(at(200.0), still, "a real move moves it");
    }

    /// No near map where it wouldn't help: a scene small enough that the slice is
    /// most of it, or a camera looking away from the casters from far outside them.
    #[test]
    fn no_near_map_where_it_would_not_be_sharper() {
        let small = Some(([960.0, 540.0, 0.0], 200.0));
        let close = camera([960.0, 300.0, -200.0], [960.0, 790.0, -600.0]);
        assert!(near_light_camera(&sun(), small, (close, CANVAS), 0.35).is_none());
        let large = Some(([960.0, 540.0, 0.0], 2500.0));
        let away = camera([960.0, 540.0, 20000.0], [960.0, 540.0, 30000.0]);
        assert!(near_light_camera(&sun(), large, (away, CANVAS), 0.35).is_none());
    }
}
