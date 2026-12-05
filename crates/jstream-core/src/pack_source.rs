//! What the live sources run for a shader source of an effect pack: a
//! stand-in whose picture is the program its chain draws first ([`crate::chain`]).
//!
//! `jstream-sources` has no pack kinds, so a source of kind `<pack>/<source>` runs a
//! [`StandIn`]: a transparent texel placed at the source's `width` by `height`. Its size
//! is what `source.size_changed` reports and what its items are laid out by. Only those
//! two settings build a new stand-in: the program takes the others live. A show makes a
//! new frame, so the plan sees one and the chain restarts the program
//! ([`crate::chain::Chain::of`]). While the pack isn't loaded, or is quarantined, no
//! program runs and the source draws nothing at its size.
//!
//! # Shader sources
//!
//! **Shader sources** (`pack_source.rs`, `chain.rs`, X2). A pack's `[[source]]` table is a
//! `source` kind, `<pack>/<source>`, loaded, described, quarantined and forgotten with its
//! pack like its effects (`PackSource`, `Update::sources`), so `kind.list` reports it and
//! `source.create` takes it. A source of such a kind runs a `StandIn` among the live
//! sources: a transparent texel placed at its `width` by `height`, which is the size
//! `source.size_changed` reports. Only those two settings build a new stand-in, and it is
//! never drawn at a density. Its picture is the kind's program, which `Chain::of` puts
//! first in the source's chain, made with the source's settings, so the others are live.
//! The scenes its `scene` parameters name fill the program's input slots: they are
//! scheduled before the chain like a `scene_mask`'s, and each layer is handed in once it is
//! remade, the old one retired into the cache (`ResourceCache::retire_image`), so the
//! program keeps its feedback. When the program mix shows the source again, or
//! `source.restart` names it, its stand-in makes a new frame, and a new frame restarts the
//! program (`time` and frame count from 0, feedback cleared). While its pack isn't loaded,
//! or the kind is quarantined, no program runs and the source draws nothing at its size.
//! The collection file loads before the packs, so a shader source loads with its kind
//! missing: it is kept as the file has it, with its recorded kind version, and follows the
//! kind's renames once the pack loads (above). A shader source that hears audio
//! (`audio = true`) hears the scope its `audio` and `audio_source` settings name, as a
//! `spectrum` does: the live sources find it on each sync (`FilterAssets::heard`), the
//! source it names is fed like a scope source's (`audio::retain_scopes`), and each frame
//! the chain runs, the program's `AudioMeter` (made with the program, or when it starts to
//! hear, never while a steady frame draws) measures it and hands the levels, bands and
//! waveform to the program (`VideoFilter::set_audio`). A shader source that reads the DAW
//! data image (`daw = true`, `daw.rs`) gets a `DawFeed` with its plan: a watch on each of
//! the 32 Mods (the `params` key's `values`, any sender, shared by every program that reads
//! them) and the bindable inputs' MIDI state. Its `DawReader` (made with the program, or
//! when its feed changes) reads them each frame the chain runs, with atomic loads and the
//! note log read into a list made with room for all of it, and hands a `ProgramDaw` to the
//! program (`VideoFilter::set_daw`). Items' `audio` motion modifiers hear their scopes the
//! same way, through the same sync (*Audio-reactive motion* in Purpose). Items' `data`
//! motion modifiers read the engine's `LiveData`, which the live sources' `FilterAssets`
//! carry to every plan (`FilterAssets::data`, handed over once as the engine starts), so a
//! snapshot records a watch on the field each one names (*Data-driven motion* in Contents:
//! motion). A `channel` modifier and an `amount` read a channel's `ChannelCell` from the
//! same `LiveData`, so the snapshot draws the levels the channels hold as it starts. Each
//! filter's layer key is made when the chain's shape changes, so a steady frame builds
//! none. A shot with a chain counts as changing with time (`Shot::changes_with_time`), so
//! the preview redraws it like a running transition. `video.snapshot` runs the chains on
//! its own compositor, so a stateful kind (a video delay) starts empty there. The built-in
//! video filter kinds are in `kind.list` and `filter.add` takes them on a video chain.
//!
//! A scene's video chain (a keyframe scene's being its parent's) runs the same way, keyed
//! by its owner (`ChainOwner`), over the scene's composite: when a filter of it runs, the
//! chain phase draws the scene once per frame into `GpuKey::Composite`, at depth 0 as the
//! program scene is, and runs the chain into `GpuKey::Filtered`. Every place that shows the
//! scene shows that output: a `scene` source's item, a `scene_mask` that reads it, and the
//! program or a video mix, which places it over the canvas. So it runs once per frame
//! however many mixes and places show it, and a disabled or empty chain leaves the scene
//! composited as before.
//!
//! A 3D scene whose chain holds a filter that reads depth (`Chain::reads_depth`, the render
//! crate's `video_filter_reads_depth`: `depth_fog`, `ambient_occlusion`, `volumetric_fog`,
//! `floor_reflection`, `depth_bloom` and the screen-space reflections the engine adds,
//! below) also gets its view depth: planning gives its composite's pass a
//! `GpuKey::ViewDepth` depth layer (`ResourceCache::depth_layer`: one channel, as every
//! view depth, model depth and shadow map the engine keeps is), and right after the
//! composite draws, `draw_view_depth` draws the cards' depth as that pass placed them, with
//! each model it shows at least half opaque, whether the pass places the model's layer
//! (`GpuKey::ItemBox`) or its effects' output (`GpuKey::Filtered`). On the program stage
//! and the preview a model's layer and its depth hold only the part of the canvas its box
//! is in, a step of 64, 96, 128 and so on each way, unless filters run over it, it draws a
//! surface, its camera has depth of field or its box can't be told (`model_window`,
//! `GpuModel::seen_box`). `claim_layers`, which runs after the models are drawn, keeps such
//! a layer and its depth at the size they have. Claimed at the box's size, they would be
//! replaced by blank layers of the whole canvas and the model would not show
//! (`a_small_model_draws_live_as_a_snapshot_does_from_every_side`). A model whose draw
//! fails or is skipped in a frame leaves no window on its layer or depth
//! (`a_model_that_fails_keeps_no_window_on_its_layer`). A scene with two or more models
//! that can share one depth draws those into the scene instead of into those layers; a
//! model alone keeps its window, unless its layer would hold the whole canvas anyway: it
//! writes the scene's surface buffer, or the camera has depth of field. Then it shares the
//! pass too (`SceneModels::shares`, `a_lone_model_shares_under_depth_of_field`). That draw
//! stays in linear light even when the canvas blends in sRGB. An sRGB pass decodes its
//! target when it finishes, and decoding the models' linear texels would darken the scene
//! under a bloom (`a_depth_bloom_does_not_darken_a_rectangle_over_shared_models`). A faded
//! or additive model in that draw writes no depth, and a model whose blend reads the
//! picture under it keeps its layer. A camera with depth of field doesn't stop the models
//! sharing: the pass draws them apart from the sky, blurs them once, and `render_models`
//! places that blurred layer flat over the scene layer before the cards
//! (`depth_of_field_blurs_shared_models_once`). Program's own layer is used for that draw
//! only when its scene shares. A model that shares does not carry `Item::depth`, so the
//! view depth is not a copy of its private depth image. When the view depth is the canvas's
//! size (one of another size has every model drawn into it instead),
//! `Compositor::blend_scene_depth` max-blends the scene depth into it, which holds the
//! opaque and masked primitives of every fully drawn model that shared, so
//! `draw_view_depth` does not draw those again: such a model with no blended material is
//! skipped, and one with some has only those drawn (`draw_model_blended_depth`), as its own
//! layer's view depth holds them at half alpha or more, so fog and the other filters see
//! such a fragment. A faded or additive model wrote no scene depth, so `draw_model_depth`
//! still draws it whole at half opacity or more
//! (`a_shared_models_view_depth_is_not_drawn_again`). The models a view depth, a shadow map
//! or the mirror's depth draws are gathered and drawn in one `draw_models_depth` call, one
//! pass and one submit for all of them; each carries a `DepthAlpha` by which depth it is
//! (`DepthKind`): the scene's own keeps a blended fragment at half alpha or more (`Half`);
//! a light's shadow map takes every casting model at any opacity and marks it `Hashed` with
//! its item's opacity, which keeps a fragment by a hash of its alpha times that opacity, so
//! glass and a faded model cast a partial shadow (`a_faded_model_casts_a_partial_shadow`),
//! and a caster's opacity is part of what the kept maps were drawn of (`Caster::Model`);
//! the mirror's depth takes every model at any opacity and marks it `Seen`, which keeps
//! every fragment that shows, so the floor finds faint glass and a faded model in the
//! mirror (`a_floor_mirrors_glass_and_a_faded_model`); a rigged model already gathered that
//! another item shows in another pose has what was gathered drawn first, since a batch
//! draws after every pose is written. Whether a scene shares is asked by every model's
//! draw, every layer's pose and the view depth, so the shot works out once which models of
//! each scene's pass can share (`SceneModels`, kept on the shot the first time a frame
//! asks, `a_shots_shared_models_are_planned_once_and_leave_the_governor_be`), and each of
//! those asks reads that one answer with the frame's camera. A model a running transition's
//! track draws through the track's camera keeps its own layer, so the pass leaves it out,
//! while it still counts towards the two that make the scene share
//! (`a_tracked_model_is_left_out_of_the_shared_pass_but_still_counts`). The private layer
//! and depth, which the item still names and nothing draws, are held at one texel each
//! (`stub_skipped_model`) rather than at the canvas's size, placed as the canvas with any
//! window they had dropped, and cleared to transparent once: the layer names an empty box
//! so a composite draws none of it. `claim_layers` keeps that size as it keeps a windowed
//! layer's, and the model's own draw makes both again at its size when it stops sharing
//! (`a_shared_model_holds_one_texel_of_layer_and_depth`). The pass runs whenever the scene
//! shares and any of those models has a pose this frame, even one alone: a model beside one
//! whose upload was refused is drawn by the pass, since its own layer was left undrawn for
//! it (`a_model_shows_beside_one_whose_upload_is_refused`). The box step draws the shadow
//! maps then, before a later chain replaces the pictures they read. After the shared pass
//! the composite names no content box, so a scene filter reads the whole picture
//! (`a_scene_filter_ignores_an_additive_plumes_undrawn_depth`). A model that keeps a layer,
//! seen through its scene's camera, is drawn behind the scene's other models that write the
//! scene depth (`nearer_models`: a shared one at full opacity with the `normal` blend, one
//! with its own layer that occludes, `normal`, at half opacity or more), posed as the pass
//! places them, through `Compositor::draw_model_and_depth_behind`; one a track draws is
//! not. It carries its `GpuKey::ModelDepth` there (`Item::depth`), and
//! `Compositor::render_view_depth` writes that layer into the view depth only at half
//! opacity or more, so that model's geometry, drawn once into its layer with its colour,
//! isn't drawn a second time for the scene's filters; a shadow map and a floor reflection,
//! which see it through another camera, draw it posed as its layer is (`depth_models`).
//! `Chains::drew_depth` keeps it with the camera's view and the scene's lights, as
//! `scene_lights` gives them (the lights copied only when they change), and `run_one`
//! hands it to the chain's depth-aware filters for that run only; anywhere else (a 2D
//! scene, a source, item or output chain) they get none and pass their input through. A
//! scene without such a filter draws and allocates no depth. A layer remade at another size
//! retires the old one into the cache, as a scene a filter reads does
//! (`depth_fog_on_a_scene_fogs_cards_and_models_by_their_distance`; the camera and lights
//! reaching black volumetric fog, `volumetric_fog_on_a_scene_is_lit_by_its_lights`). A
//! chain that also reads the shadow maps (`Chain::reads_shadows`, the render crate's
//! `video_filter_reads_shadows`: `volumetric_fog`) marks its pass (`Pass::reads_shadows`):
//! after the view depth, the pass draws the scene's maps with `draw_shadows` unless a
//! receiving model drew them this run, and `drew_depth` hands them to the fog in
//! `ViewDepth::shadows`, made again only when a map, its light or its camera changes
//! (`volumetric_fog_gets_the_shadow_maps_of_its_scene`). A chain with a `floor_reflection`
//! (`Chain::reflection_floor`, its first one's floor) gives its pass that floor
//! (`Pass::reflection`): after the view depth, `draw_reflection` draws the scene through
//! the camera mirrored in the floor (`mirrored_camera`: position and target mirrored,
//! rolled so its down is the mirrored down, `a_camera_mirrors_in_the_floor`) into a
//! `GpuKey::Reflection` layer. The models that share the scene pass are drawn through that
//! camera in one shared pass into it (`draw_mirrored_shared`,
//! `Compositor::draw_shared_models`, in linear light, with their items' opacity and blend),
//! placed as `pass_models` poses them whether or not they have a layer, and the cards are
//! composited over them tested against its depth (`Compositor::render_over`,
//! `a_floor_mirrors_shared_models_in_one_pass`); each other model it shows is drawn again
//! through that camera into its `GpuKey::ReflectedModel` in place of its layer. All are lit
//! as they are but unshadowed, and items without a camera are left out; then that picture's
//! view depth into the depth layer `GpuKey::ReflectionDepth` (`draw_view_depth` through the
//! mirrored camera). The shared models' depth is the one the mirrored shared pass left in
//! the scene depth, cut at the floor, folded in under the cards
//! (`Compositor::blend_scene_depth`) as the scene's own view depth folds it; only the
//! models that don't share, and the blended primitives of those that do, are drawn into it
//! one by one. The pass is cut at the floor, since the mirrored camera looks up at it from
//! below and the floor would hide everything on it: each model is drawn with
//! `ModelDraw::floor`, so nothing of it at or below the plane is drawn or written to the
//! depth, and a card whose four corners (`ItemGeometry::corners_in_scene`) are all within
//! half a pixel of the floor or below it is left out. Each model that keeps its layer costs
//! a canvas-sized mirrored layer (about 16 MB at 1080p) while a reflection is on; the
//! sharing models cost none. `drew_depth` hands both and the floor to the filter in
//! `ViewDepth::reflection` (`a_floor_reflection_gets_its_scene_mirrored_in_its_floor`,
//! `a_floor_card_reflects_what_stands_on_it`). The filter's mirror, read blurred, has its
//! models drawn with one sample and no post-process anti-aliasing, as a probe's faces are,
//! and the frame's settings are put back after; a glossy ground's, read sharp, keeps the
//! frame's settings and the canvas size. No mirror is drawn for a frame whose camera can't
//! see the floor (`floor_region`: no ray through a corner of the canvas, four pixels out,
//! heads towards the plane), and the filter then leaves the picture as it is. A filter's
//! mirror has its shared pass drawn only over the box around the floor's part of the canvas
//! (the canvas cut by the horizon line, widened by four pixels and the filter's reach,
//! `Chain::reflection`'s blur and a texel), turned about the principal point as the filter
//! reads it (at `2 cx - x`) and taken in the mirror's texels (`mirror_clip`,
//! `Compositor::set_model_clip`); the rest of it stays cleared
//! (`the_floor_is_seen_only_where_a_ray_reaches_it`). A ground's mirror, which its relief
//! moves, is drawn whole. A blurred floor (`blur_px` 2 or more, `Chain::reflection`'s
//! divisor) has its mirror, the mirror's depth and each mirrored model layer drawn on a
//! canvas half the size each way: seen through a camera, a smaller canvas draws the same
//! picture smaller, so the placed items keep their scene pixels
//! (`a_floor_reflection_gets_its_scene_mirrored_in_its_floor`,
//! `a_floor_card_reflects_what_stands_on_it`).
//!
//! In a transition the scene is one picture: one track over the canvas that pairs with
//! nothing, so Fade crossfades it, Move falls back to that, and a filtered nested scene is
//! never flattened into its items. A Move by item within a 3D scene's family is the
//! exception: it plans each side's items one by one (`Planner::moves_within_3d_family`,
//! `Planner::end_of`), so the views glide, and the chain waits for it to end. When such a
//! Move moves only the camera (every track a still pair, or an item that can't glide going
//! and coming back the same, or one whose effects cover the canvas going and coming back at
//! all, no effect blend, no camera riding a group: `Planner::moves_only_the_camera`), no
//! transition is planned: the program scene is planned at rest, chain and all, and its
//! camera carries a `CameraGlide` (`PassCamera::glide`, set through `Planner::glide`) that
//! `moved_camera` draws in place of the committed camera until the Move ends, so the chain
//! runs through the glide (`a_camera_only_move_in_a_3d_family_keeps_its_chain`). Only the
//! scene the Move goes to glides, which a mix of it shares: a mix of another scene of the
//! family keeps that scene's camera
//! (`a_camera_only_glide_moves_only_the_scene_it_goes_to`). An item of the scene itself
//! that only appears or goes in such a Move, where the scene places it (an item shown or
//! hidden on a 3D scene), doesn't stop the glide: `moves_only_the_camera` hands back its
//! track's effect and timing as a `ShowFade`, set through `Planner::appearing`, and
//! `Planner::fading` samples it on the item's layer in the program scene's own pass, as the
//! show scene's items fade, so the chain runs while it appears or goes
//! (`an_item_shown_on_a_3d_keyframe_is_drawn_through_its_camera`). An item's show or hide
//! that starts from the program scene as drawn (`Running::in_place`) lets its other items
//! differ at their ends, and in their effects' settings, by the live values that moved
//! since the cue (`items_hidden_one_after_another_on_a_3d_keyframe_keep_its_chain`), and an
//! item that can't glide go and come back as two halves that differ
//! (`items_shown_one_after_another_beside_an_item_that_cant_glide_keep_the_chain`). The
//! fades of the Move it cut short (`Running::carried`) go on in its own: one going the same
//! way keeps its course and one turned back picks up where it is (`ShowFade::after`), so a
//! card half gone neither jumps nor starts again
//! (`a_second_show_or_hide_carries_a_fade_on_from_where_it_is`). A switch to a view or a
//! keyframe placed carries them on too, and an item whose effects cover the canvas
//! (`Visual::covers_canvas`) swaps its halves at once in any Move within a family rather
//! than crossfading with itself, so it never shows what is behind it, even drawn track by
//! track (`no_overlap_of_cues_shows_through_what_covers_the_canvas`). A 3D scene's picture
//! was drawn through its own camera, so its track is drawn flat, through no camera
//! (`Visual::is_whole_scene`, `Transitioning::whole`): a Fade into or out of a filtered 3D
//! scene shows it as it is (`a_3d_scene_with_a_chain_fades_as_a_flat_picture`). A model's
//! layer that a track draws is posed where the track is and drawn through that track's
//! camera (`model_pose`), so a glide moves and turns it with the rest.
//!
//! A `scene` source's own video chain runs where it places its scene, after the scene's
//! own. Its chain (`ChainOwner::Placed`, shown as `SourceRef::Placed`) is keyed by the
//! source and the ID its scene is planned under there, so a keyframe that draws a group
//! through a view gets a chain over that view, and the group's parent one over the group.
//! It reads the scene drawn as a `scene_mask`'s scene is, at depth 1, or the scene's chain
//! output when it has one, and its output is placed like any source's frame, at the size
//! the chain draws for the canvas. It runs once per frame for each such ID, however many
//! places show it, and an item's effects on it read that output. In a transition the source
//! shows one picture, never flattened into its scene's items, and a switch that retargets
//! the transition keeps the ID each side was planned under.
//!
//! What a 3D scene looks like at one moment is worked out once a composition
//! (`snapshot/frame.rs`, `Chains::frame`, cleared as `compose_metered` starts): a pass's
//! moved camera (`moved_camera`, by its planned camera, base camera, time and when it was
//! first shown), a layer's pose before its camera and the frame's drawn depth
//! (`layer_pose`, by layer, time, canvas size, and its image's extent for a 3D group's
//! child only), a scene's lights before a camera sees them (`scene_lights`; a billboard
//! light still turns to face each view), an environment light's sky without its picture
//! (`environment_at`), and which rigged models were posed on the GPU (`pose`), and how a
//! driven item's modifiers change its model's materials (`model_drives`, by the item's
//! drives and the time; an item with none skips the lookup). A model's live textures aren't
//! kept: a later chain of the same composition may draw their pictures again. The vectors
//! each draw of a scene's models gathers its drives, textures, probes and shared models
//! into are kept on `Chains` (`frame::Scratch`), emptied rather than let go, so a frame
//! doesn't allocate them again. The scene pass, its models, its view depth, its shadow
//! maps, its floor mirror, its surface buffer and its probe faces read them in place of
//! working them out again; each is worked out the first time it is asked for, so what draws
//! first still draws first (`a_floor_mirrors_shared_models_in_one_pass` checks that at most
//! four layer poses are worked out, fewer than are asked for). A model upload replaced
//! mid-composition forgets which models were posed, so the new upload is posed again rather
//! than drawn at rest.
//!
//! An item's effects (in v1 under) run over its box, once per frame, as the scene that
//! draws the item draws it: a keyframe scene's items have chains of their own, at their
//! effective values, with the keyframe's own effects where it overrides them. The chain
//! phase draws the item into `GpuKey::ItemBox`, a layer the size of its planned box, in
//! canvas pixels. The effects' outset is the sum of what each draws past its input at its
//! settings (`jstream_render::video_filter_outset`: a drop shadow its offset plus its blur,
//! a glow or a bloom its radius, an outline outside its width, a border its outer stroke
//! after its gap), each rounded up to 16 px (`OUTSET_STEP`) and at most its kind's
//! `max_outset_px`; a pack effect that declares one takes it whole (see `jstream-render`). The
//! chain grows the layer by it where the first effect that draws past its input runs
//! (`Chain::pad_at`, that effect's `VideoFilter::set_pad`), so the effects before it frame
//! the box itself. While a Move blends an item's effects, each effect's outset is the
//! larger of the two looks' (`widen`, `Chain::outset_also`), so the layer holds both, and
//! an item whose motion drives its effects' settings (`driven.rs`) is padded for the least
//! and the most they reach (`Driven::extremes`), from its own settings and, during a Move,
//! from the look it leaves. A box longer with its outset than 8192 pixels on a side is
//! scaled down uniformly, leaving room for its side and the pad each rounded up
//! (`fit_scale`), and its layer is given the box's size in canvas pixels as its extent, so
//! its effects' pixel settings count in canvas pixels as the pad does and reach as far
//! across the canvas as on a smaller item
//! (`golden_a_big_items_shadow_reaches_as_far_as_a_small_items`). A pad grows the extent of
//! what its filter draws by as many extent pixels as its texels stand for
//! (`chain::placed_after`). The item is drawn cropped and fitted, centred, flat and
//! unrotated, with its fit and flips, and its live values applied. Then the chain runs into
//! `GpuKey::Filtered`. The item's layer in its scene shows that output, stretched over the
//! item's box grown by the outset in proportion, and turned and projected as the box is,
//! before its opacity and blend. So a live resize draws the same layer, scaled, until the
//! plan is made again. An item whose `effects_space` is `canvas` has a canvas-sized layer
//! instead, with no outset, scaled down the same way: the item is drawn into it where it is
//! placed, turned, flipped and tilted as it is (a live resize redraws it there), and the
//! layer covers the canvas flat. Its transition visual never glides, and within a family it
//! swaps at once rather than crossfading with itself. An item that shows a 3D model (its
//! source's frame carries the model, from `Source::model`, beside the transparent stand-in)
//! always has a canvas-sized layer, effects or not, but its transition visual does glide:
//! the layer shows the model drawn at its track's pose. The layer is drawn with
//! `Chains::model_percent` of the canvas's width and of its height in pixels, rounded up
//! (`Boxed::pixels`): 100 everywhere but on the program stage's render thread while its GPU
//! is short of time (see Runtime), which first, at full size, draws it with one sample a
//! pixel and hands its scene's view depth `Chains::economy` for the depth-aware filters. A
//! smaller layer, its `GpuKey::ModelDepth` and its `GpuKey::ModelSurface` layers are given
//! the canvas as their extent, so the model is placed on the canvas and the pass places the
//! layer over it (`golden_a_model_is_seen_through_the_scene_camera`); the scene's surface
//! buffer merges a smaller surface whatever its size
//! (`a_metal_floor_reflects_a_card_on_screen`). The chain phase draws the model into it
//! with `Compositor::draw_model`: posed by the item's geometry with its live values and
//! motion applied, seen through its scene's camera with the camera's live value, motion and
//! follow applied as the scene's pass resolves them, and lit as the source says. A
//! `scene`-lit model in a 3D scene is lit by its scene's lights: planning records, in
//! `Shot::lights`, each item of a scene that shows a `light` source (a frame with a
//! `ShownLight`, which `Frame::with_light` gives a light source's transparent pixel), in
//! stacking order, whether it copies the scene whole or plans it as a transition's end, so
//! a model stays lit through a switch (`a_scene_lit_model_stays_lit_through_a_transition`).
//! `scene_lights` takes each of them with its live values and motion applied, at the centre
//! of its box and shining out of its back (`ItemGeometry::light_pose_seen` through the
//! scene camera's view, so a billboard light turns with its box to face the camera and
//! shines away from it), at its intensity times its opacity, with its item's `source`
//! modifiers changing its colour, intensity, range, cone and softness that frame
//! (`sourced.rs`, `Shot::sourced`). A model's item's `source` modifiers change its
//! materials as that item draws it (`ModelDraw::materials`,
//! `source_modifiers_drive_a_lights_and_a_models_settings`). The renderer lights the model
//! with the first 8 point, spot and directional ones and every ambient one; a scene with
//! more is logged once (`Chains::lights_warned`). A light placed without a box has no
//! position and is left out. In a 2D scene a `scene`-lit model is studio-lit
//! (`a_scene_lit_model_is_lit_by_the_lights_its_scene_places`). An environment light isn't
//! one of those lights: `scene_environment` takes the scene's first one, in stacking order,
//! as the model's sky (`ModelDraw::environment`), at its intensity times its item's opacity
//! and oriented by its item's turn, tilt and rotation, after the layout a warp aimed ahead
//! keeps in its backdrop's `SkyState`, and a second one is logged once
//! (`Chains::environments_warned`). Planning puts the frame of the source its `image` names
//! in the shot when it places the light (`look_sky`), so it is uploaded though no item
//! shows it, and the sky reads that upload; a source the pipeline captures isn't drawn for
//! a sky alone. A reflection's models take the same sky
//! (`an_environment_light_lights_a_scene_lit_model_with_its_sky`). A model source's own
//! video filters run over that layer, not over its transparent stand-in: `Planner::shown`
//! plans no chain for a source whose frame carries a model, and `boxed` plans one per item
//! that shows it (`ChainOwner::Shown`, by source, scene and item) over the item's layer,
//! which the item's effects then read in place of the layer. Its output is what the pass
//! places when the item has no effects (`boxed_key`, `key`), `GpuKey::boxed_item` names the
//! item behind any of the three images, and `ChainOrder::chain` draws the layer before
//! whichever chain reads it. A profile counts it toward the item's effects, as its box is
//! (`golden_a_models_source_filters_run_over_its_layer`). A model's texture slots and
//! `reflection` name other sources, one picture a slot (`ModelMaps::textures`, in slot
//! order). Planning resolves each where it places the model (`look_maps`) as an item would
//! show it, its frame, its video chain or, for a `scene` source, its scene, into
//! `Shot::maps` by the model's source, though no item shows it; a capture it names joins
//! the shot's captures. `schedule_chains` draws a model's layer (`ChainStep::Box`) after
//! the chains and scene passes those read, and after the models without maps, which such a
//! scene may show. `draw_model` and a floor reflection's models take them through
//! `model_maps`: a texture whose picture isn't there reads transparent, and a reflection
//! whose picture isn't there leaves the environment. The graph refuses a map that reaches a
//! scene showing the model as it refuses any reference cycle
//! (`golden_a_model_shows_another_sources_picture_as_its_texture`,
//! `a_models_texture_reaching_its_own_scene_is_a_cycle`). A model in a scene with a camera
//! also gets a depth layer (`GpuKey::ModelDepth`): `draw_model` draws the model's view
//! depth into it with its layer (`Compositor::draw_model_and_depth`, which reads it from
//! the depth the layer's pass tested, so the model's geometry is drawn once for both; with
//! its surface too, when its scene reads one, and a model drawn so is drawn through the
//! scene's camera once a frame, `Chains::scene_model_draws` counting it in tests,
//! `a_metal_floor_reflects_a_card_on_screen`), and `layer_item` hands it to the scene pass
//! as the model's `Item::depth` while the model is at least half opaque, so a card that
//! stacks in front of the model but sits behind it is hidden where the model is nearer
//! (`golden_a_card_behind_a_model_is_hidden_where_the_model_is_nearer`). A floor
//! reflection's and a shadow's items carry none. A lit card: a box in a 3D scene whose
//! `ItemGeometry::surface` is `lit` and which shows its source's own frame, with its
//! effects in its box, is boxed (`Boxed::lit`) even without a chain. `draw_box` draws it
//! flat into a `GpuKey::UnlitBox` layer, then `light_card` shades that layer by the same
//! lights, shadow maps and sky a `scene`-lit model takes (`light_scene`, `shadow_maps`,
//! `scene_sky`) through `Compositor::light_card`, and the box is placed from the lit layer;
//! with no lights and no environment it is the flat picture
//! (`a_lit_card_is_shaded_by_its_scenes_lights`). A canvas-space effect chain, a group or a
//! `scene` source isn't lit yet, and a hidden back also leaves the card out of the shadow
//! maps. Shadows: `scene_lights` also lists the spot and directional lights whose source
//! has `shadows`, by index with their softness (`Chains::shadowed`). The first `scene`-lit
//! model of a run that receives shadows (`ShownModel::receives_shadows`) in a scene with
//! any draws that scene's maps (`draw_shadows`): for each of the first 2 such lights, a
//! `GpuKey::ShadowMap` depth layer of 2048² holding the view depth of the scene's pass
//! (found among the chains', the program's and the mixes' passes, `scene_pass`) seen from
//! the light, its cards through `render_view_depth` and its models through
//! `draw_view_depth`'s model loop, leaving out a model whose source doesn't cast
//! (`casts_shadows`) and a card with the `additive` or `screen` blend, which only adds
//! light (`casts_shadow`). A spot light looks from where it is along its aim, through its
//! cone and a tenth more; a directional light from far back along its aim, at the sphere
//! around what the pass places (`caster_bounds`, casting models included), through a 30°
//! view that holds it, which stands in for an orthographic view. When a scene's only
//! shadowed light is directional, it takes both maps: first a near map
//! (`near_light_camera`), along its aim at the sphere around the pass camera's view out to
//! a quarter of the casters' radius (`NEAR_SHARE`), from the whole map's own eye so both
//! maps put a shadow in the same place, its middle turned to whole map texels and its
//! distance to quarters of its radius so a small camera move keeps it, and its softness
//! widened to keep shadows' edges as wide in the scene; then its map of the whole scene. It
//! is left out where that sphere is over 0.6 of the casters' radius or misses them
//! (`a_camera_inside_a_large_scene_gets_a_much_sharper_near_map`,
//! `the_near_map_casts_from_the_whole_maps_eye`, `a_tiny_camera_move_keeps_the_near_map`,
//! `no_near_map_where_it_would_not_be_sharper`). Before drawing them it uploads every model
//! the pass shows (`ready_casting_models`), and a model is posed from its item
//! (`layer_pose`) without waiting for its layer, so a model drawn after the first, not yet
//! drawn by this compositor, or whose layer is its effects' output, casts in that frame too
//! (`the_first_frame_shadows_with_every_model`,
//! `the_first_frame_shadows_with_a_model_with_effects`). More than 2 such lights are logged
//! once (`Chains::shadows_warned`). `Chains` keeps the maps for that run (`shadows_of`),
//! and every receiving model of the scene draws with them. A map that can't be drawn leaves
//! its light unshadowed that frame, logged at debug (`a_card_shadows_a_scene_lit_wall`).
//! Reflection probes (`snapshot/probes.rs`): planning notes each item that places a
//! `reflection_probe` source as it notes a light (`Shot::probes`), and the scenes whose
//! `reflections` option is on (`Shot::reflective`, a keyframe scene's its parent's). Once
//! the chains have run, so every item's layer holds this frame's picture, `draw_probes`
//! captures one due probe of those scenes at a time while the `reflection_probes` switch is
//! on, the one that has waited longest since it last tried (`Chains::probe_tries`: one
//! never tried first, and a try counts whether or not it drew), so a probe due every frame
//! starves no other (`a_probe_due_every_frame_starves_no_other`). A capture draws one face
//! a frame (`Chains::probe_run`, which goes on while its probe is due with the same box,
//! face size and refresh, and starts again otherwise), so a refresh costs a sixth of a
//! capture each frame for six frames rather than all of it in one; each face is the scene's
//! pass drawn from the probe's box's centre (its item's centre in the scene's space,
//! `centre_of`) through six 90° cameras along ±x, ±y and ±z (`face_cameras`), into square
//! `GpuKey::ProbeFace` layers at the probe's `resolution` capped by `max_probe_resolution`
//! (`RenderFeatures::probe_face`). Every model it shows is drawn again through each face
//! camera, all of them in one shared pass into the face with one depth
//! (`Compositor::draw_shared_models`), so a nearer model hides a farther one, with its
//! item's opacity and blend, lit by the scene's lights as that face sees them and its
//! environment, unshadowed, with one sample, no post-process or temporal pass and no probe,
//! so a capture never reads itself. Each model is placed as its layer would be whether or
//! not the scene pass drew that layer (`pass_models`): a model that shares the scene pass
//! has none. The cards are then composited over the models through the face camera, tested
//! against that depth (`Compositor::render_over`), keeping their lit layers, and sorted
//! again for each face (`probe_faces_draw_every_model_in_one_pass`). The faces are kept
//! between the frames of a capture, and in the frame that draws the sixth
//! `Compositor::resample_probe` turns the six into the probe's `GpuKey::ProbeMap`, which
//! every frame keeps while the scene is drawn; until then surfaces read its previous
//! capture. A probe is due when it has no capture, its box or face size changed,
//! `refresh_frames` have passed since its last, or, set to capture once, `SETTLE_FRAMES`
//! (60) after its first, when what it sees has loaded; `Chains::probes` keeps what each was
//! captured with. A `scene`-lit model whose source has `reflections` on, and a lit card,
//! then reads the smallest box holding its centre among the captured probes of its scene
//! (`lookup`, as `ModelDraw::probe` and `CardDraw::probe`, projected through the box it was
//! captured from), so a probe shows from the frame after its first capture finishes
//! (`a_mirror_inside_a_probe_reflects_what_is_behind_the_camera`). With the switch or the
//! scene's option off nothing captures or reads a probe, and a capture the cache let go
//! captures again. The warm scenes' estimate counts a probe's capture in a warm scene whose
//! `reflections` is on while the switch is (`probe_bytes`, its panorama and faces in
//! half-float RGBA at its capped face size, `a_reflection_probe_counts_its_capture`).
//! Screen-space reflections: while the `screen_space_reflections` switch is on, a 3D scene
//! whose `reflections` is on starts its video chain with the `screen_space_reflections`
//! pass at `screen_space_steps` (`Chain::with_screen_reflections`, before the scene's own
//! filters, and the whole chain when it has none), so its composite draws a view depth.
//! Such a chain reads the scene's surface buffer too (`Chain::reads_surface`,
//! `Pass::surface`). When its models share the scene pass (two or more, or one alone that
//! reflects it) and it draws one sample (`Compositor::shared_pass_samples`), that pass
//! writes the scene's three `GpuKey::Surface` layers as it shades them
//! (`Compositor::draw_shared_models_over_with_surface`): each opaque item that reflects the
//! scene writes its surface where it is nearest, one that doesn't writes none there, and
//! the items it wrote are noted in `Chains::shared_surface` for the frame. `draw_surface`
//! then neither clears the buffer nor draws those again; a reflecting model the pass did
//! not write (faded or additive there, or one with its own layer) is merged or drawn after
//! `Compositor::seed_surface` sets the buffer's depth from what the pass wrote
//! (`shared_models_write_the_surface_buffer_and_reflect_a_card`). A pass drawn at more
//! samples writes none, and its reflecting models are drawn into the cleared buffer after
//! it like any other, their draws one batch (`Compositor::begin_model_surfaces`,
//! `draw_surface_models`), which costs less GPU than a multisampled buffer and its resolve.
//! Otherwise, each model item in such a scene that reflects it (`scene`-lit, its source's
//! `reflections` on) draws its surface with its layer, into three `GpuKey::ModelSurface`
//! layers of its layer's size (`Compositor::draw_model_with_surface`, noted in
//! `Chains::surfaced` for the frame), so it is shaded once. After the view depth,
//! `draw_surface` hands the pass those layers themselves when one model alone reflects the
//! scene and drew them this frame at the buffer's size, since a merge would only copy them.
//! Otherwise it clears the scene's three `GpuKey::Surface` layers and merges each
//! reflecting model the view depth holds into them (`Compositor::merge_model_surface`); a
//! model whose layer drew no surface this frame is drawn into them again through the
//! scene's camera with the scene's lights, sky and probe as its layer was lit, and with its
//! live texture and its materials' drives. A model that doesn't reflect writes no surface:
//! in front of one that does, it is nearer in the view depth, where the pass leaves the
//! picture as it is. Each reflecting model with a layer of its own costs three canvas-sized
//! half-float layers for its surface (about 48 MB at 1080p) while the pass runs; one in the
//! shared pass costs none. `Chains::drew_depth` hands the scene's layers to the pass as
//! `ViewDepth::surface` (`a_metal_floor_reflects_a_card_on_screen`, which checks the
//! surface was merged). Since the scene then has a chain, a transition shows it as one
//! picture.
//!
//! A shadow map is drawn again only when it would show something else.
//! `Chains::shadow_maps` keeps, for each scene, what its maps were last drawn of
//! (`KeptShadows`): every card a view depth draws, by what its picture covers
//! (`jstream_render::Outline`: which picture, its sizes and, unless the picture is opaque,
//! its texels' generation), placement, crop and opacity, and every casting model
//! `depth_models` lists, by its upload (`SeenModel`), where its item places it and its
//! pose; and for each map the light's view it was drawn through and what its layer held
//! after the draw. A map whose casters, light view and layer all match is left as it is, so
//! a scene whose lights and casters hold still pays for its shadow maps once, not once a
//! frame; a card showing a new frame with alpha, a moved item, a clip's next pose, a moved
//! light or a layer the cache made again draws it
//! (`a_shadow_map_is_drawn_again_only_when_what_casts_changes`). An opaque picture (a
//! capture, a CPU video frame) casts its whole rectangle whatever it shows, so a live card
//! showing one keeps the maps while it only shows new frames
//! (`a_live_opaque_card_keeps_the_shadow_maps`). A card whose picture is a filter chain's
//! output changes every time the filter runs, since the compositor counts each run as a
//! change of that layer, so its map is drawn every frame, of the picture the filter drew
//! the frame before, as it was before maps were kept: the maps are drawn before that card's
//! chain runs (`a_filtered_cards_shadow_follows_its_picture`). `Chains::begin` drops what
//! is kept for a scene whose shadows the last run didn't draw. `Chains` uploads each
//! source's model once per version and lets go of one no frame drew. The program stage's
//! render thread doesn't make the upload itself: its `Chains` (`upload_models_aside`) asks
//! the `jstream-models` thread for it (`model_uploads.rs`, over the compositor's
//! `ModelUploader`) and takes it when a later frame begins, never waiting. Until then the
//! item draws nothing, or the version it had, and both versions are held while the new one
//! uploads (`a_model_uploaded_aside_draws_once_its_upload_is_back`). A refused upload fails
//! its item as before and isn't asked for again until the model changes
//! (`a_refused_upload_is_not_asked_for_again_until_the_model_changes`). The thread skips a
//! model that a newer one of the same source already waits behind, and if it dies with
//! uploads owed they are refused, not awaited
//! (`a_superseded_job_is_skipped_and_a_dead_thread_refuses_what_it_owed`). The thread
//! starts with the first model and ends with the `Chains`. Every other compositor (the
//! snapshot thread's, a preview's) uploads where it draws. `Chains::keep_models` uploads
//! the models the warm scenes show the same way and keeps them while they are kept, though
//! no frame draws them (`a_kept_model_stays_uploaded_though_no_frame_draws_it`). A rigged
//! model is posed before it is drawn: `pose` writes its source's `ShownModel::pose` to the
//! upload with `Compositor::pose_model`, before its layer, its reflection and its view
//! depth or shadow-map draws, so all of them show the same pose. A frame's `model_key`
//! counts the pose, so a plan whose only change is the next pose of a clip is a new shot,
//! and the wake the source asks for (the next program frame while a clip moves) replans it
//! (`golden_a_posed_model_draws_where_its_pose_places_it`). The model's box is fitted to
//! its rest pose's bounds, so an animation moves within it and never rescales it.
//! `Look::Frame` holds its frame boxed, which keeps a look small now a frame carries a
//! pose. Without effects the layer is shown as drawn (`GpuKey::ItemBox`); with them it is
//! their input, as for canvas space, so they run over the canvas. The item is placed as
//! `Placement::Layer`, flat at the canvas's top-left, sorting in a 3D scene by the model's
//! pose. Unlike a canvas-space layer it glides in a transition: its track carries the
//! model's pose at each end, and the model is drawn where the track is
//! (`a_model_and_its_reflection_glide_through_a_move`). A model that can't be
//! uploaded blanks its item, logged once. Goldens in `chain.rs` draw an unlit plane in its
//! box, moved by its motion, with a `vignette` over its layer, and turned 60° through a
//! scene camera, where it covers the cells a flat item in the same pose covers. A layer
//! that can't be made or drawn (too large for the adapter) blanks only its item that frame,
//! logged once until a frame draws it, as a failed chain blanks only its owner. What the
//! item shows is read as the chain phase draws it: a source's frame or chain output, a
//! capture, or a nested scene through its own chain or drawn as a `scene_mask`'s scene is,
//! at depth 1, so the nesting count restarts below it. A legacy transform has the box its
//! quad covers, so over a capture, whose size isn't known when planning, its effects are
//! bypassed. A source's own chain still runs once, wherever it is placed. In a transition
//! an item with effects is its effects' layer over its grown box, uncropped, and two items
//! pair only when their effects are the same kinds in order with settings a Move can blend
//! (`transition::effects_pair`): equal, or plain values on both sides, not a scene, source
//! or file reference that differs. A pair whose settings differ carries the leaving side's
//! (`Visual::blend_from`); the shot keeps one `EffectBlend` per such chain, with the item's
//! timing and each filter's `int` parameters from its descriptor (`Chain::whole_params`),
//! and the render thread hands `Chains::begin` each frame's blend
//! (`jstream_render::transition::blend_settings`: numbers and colours linearly, every other
//! value switching halfway, the eased progress clamped to `[0, 1]`), which updates the
//! running filters in place. Settings an item's motion drives are added on top of that
//! blend, or of the plan's settings, in the same list (`Shot::drive`), and only on a frame
//! where they add something. Every filter also draws on the song (`FilterClock::beat`,
//! which a border's speed in beats follows, and its tempo, bar and transport, which every
//! shader reads): `Live::set_midi` hands the engine's MIDI inputs to the filter assets, a
//! plan hands them to its shot (`tempo::Tempo`), and each mix's frame reads the every-input
//! tempo (a MIDI clock, or a DAW's clock over JTunnel) once, at its media time and without
//! a lock (`Shot::song_at`, a `tempo::Song`), for every chain it runs, the master and
//! output stages included. A shot planned without them is at beat 0. Goldens in `chain.rs`
//! draw a hard-edged `vignette` and compare small text grids of the canvas, as the render
//! crate's geometry goldens do: on a cropped item, against the same vignette on its source,
//! whose corners the crop cuts away; on a scene, against one on each of its items; and on
//! an item turned 90°, whose ellipse stands with its box. Another draws a glow and a drop
//! shadow on an opaque item, which show past its box in the outset, and a vignette before a
//! glow, which still frames the box, and a rounded `border` whose outer stroke rings an
//! opaque item's box. Each `stats.tick` reports what they cost in its `chains`:
//! `Shot::chain_cost` walks the chain phase's steps (`schedule_chains`) and counts each
//! scene chain as its canvas-sized composite plus one layer and pass per filter, and each
//! item's effects as its box layer and pass plus one per effect, and one more where the
//! chain is padded, for the copy into the grown layer (`Chain::pad_layer`), with each
//! layer's texture bytes at the sizes `Chains` makes them (`Chain::layer_sizes`). A
//! filter's own scratch layers (a blur's) are not counted. It reads the plan the render hub
//! holds, on the control side, so the render thread does no extra work. Not counted: a
//! source's own chain, a scene a `scene_mask` or a `scene` source's chain reads, and the
//! canvas-sized layer a nested scene without a chain is drawn into for an item's effects
//! (it takes the place of the layer it would be drawn into anyway). The output stage
//! (below) runs only for an output's frame, so the engine hands `chain_cost` each running
//! output (`Outputs::running`) as its frames are drawn since its latest `output.start`
//! (`State::started_frames`): its session's mix and owner, the `MixKey` of its `EncodeKey`
//! (`shown_mix`, the program for a virtual camera, which is always drawn as the program). A
//! filter or mix set on a running output so waits for its next start, as the frame does. It
//! counts what `Shot::stage_of` gives each frame: each staged mix's canvas-sized
//! `GpuKey::Mixed` layer and composite pass and its master chain's layers and passes once,
//! however many outputs get the mix, as `Chains::stage` draws them, and the owner's own
//! chain over the master chain's output size. The pass fitting the result into each
//! output's frame is not counted, since every output frame draws one.

use std::sync::Arc;

use jstream_media::{
    ColorInfo, ColorRange, ColorSpace, FrameSize, MediaTime, PixelFormat, Plane, Timebase,
    VideoFrame, VideoFrameInfo,
};
use jstream_protocol::Settings;
use jstream_sources::{Source, SourceError};

/// The size a stand-in takes when its settings have none in range: the manifest's
/// default fills them when the source is made, so only a hand-edited collection lacks
/// them.
const FALLBACK: (u32, u32) = (1920, 1080);

/// Whether `kind`, a source kind, is an effect pack's, `<pack>/<id>`: no built-in or
/// plugin source kind has a slash. (CLAP kinds, `clap/<id>`, are audio filter kinds, never
/// asked about here.)
pub(crate) fn is_pack_kind(kind: &str) -> bool {
    kind.contains('/')
}

/// The settings a pack source's stand-in is built from: its `width` and `height`. The
/// live sources compare these, so a change to any other setting builds nothing.
pub(crate) fn stand_in_settings(settings: &Settings) -> Settings {
    settings
        .iter()
        .filter(|(id, _)| matches!(&**id, "width" | "height"))
        .map(|(id, value)| (id.to_owned(), value.clone()))
        .collect()
}

/// The `width` and `height` in `settings`, each from 16 to 4096
/// ([`jstream_effects::SOURCE_SIDE`]), or [`FALLBACK`]'s.
fn size(settings: &Settings) -> (u32, u32) {
    let side = |id: &str, fallback: u32| {
        settings
            .get(id)
            .and_then(serde_json::Value::as_u64)
            .and_then(|v| u32::try_from(v).ok())
            .filter(|v| jstream_effects::SOURCE_SIDE.contains(v))
            .unwrap_or(fallback)
    };
    (side("width", FALLBACK.0), side("height", FALLBACK.1))
}

/// A pack source's live stand-in ([`Source`]).
pub(crate) struct StandIn {
    extent: FrameSize,
    frame: Arc<VideoFrame>,
}

impl StandIn {
    /// A stand-in at the size `settings` give.
    pub(crate) fn new(settings: &Settings) -> Result<Self, SourceError> {
        let (width, height) = size(settings);
        Ok(Self {
            extent: FrameSize::new(width, height)?,
            frame: Arc::new(texel()?),
        })
    }
}

/// One transparent RGBA8 texel.
fn texel() -> Result<VideoFrame, SourceError> {
    Ok(VideoFrame::new(
        VideoFrameInfo {
            size: FrameSize::new(1, 1)?,
            format: PixelFormat::Rgba8,
            color: ColorInfo {
                space: ColorSpace::Bt709,
                range: ColorRange::Full,
            },
            pts: MediaTime::zero(Timebase::MILLIS),
        },
        vec![Plane::new(vec![0; 4], 4)],
    )?)
}

impl Source for StandIn {
    fn frame(&mut self, _: MediaTime) -> Result<Arc<VideoFrame>, SourceError> {
        Ok(Arc::clone(&self.frame))
    }

    fn next_change(&self, _: MediaTime) -> Option<MediaTime> {
        None
    }

    /// A new frame, so the plan that shows it again restarts the program.
    fn show(&mut self, _: MediaTime) {
        if let Ok(frame) = texel() {
            self.frame = Arc::new(frame);
        }
    }

    /// As [`show`](Self::show): the program starts again (`source.restart`).
    fn restart(&mut self, at: MediaTime) {
        self.show(at);
    }

    /// Never called: the live sources build a new stand-in for a new size, and the
    /// program takes the other settings.
    fn update(&mut self, settings: &Settings) -> Result<(), SourceError> {
        *self = Self::new(settings)?;
        Ok(())
    }

    /// Its frames are placed at the source's size, whatever the density.
    fn set_density(&mut self, _: f32) -> Option<FrameSize> {
        Some(self.extent)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn settings(pairs: &[(&str, serde_json::Value)]) -> Settings {
        pairs
            .iter()
            .map(|(id, value)| ((*id).to_owned(), value.clone()))
            .collect()
    }

    #[test]
    fn a_stand_in_is_placed_at_its_size_and_a_show_makes_a_new_frame() {
        let mut stand_in =
            StandIn::new(&settings(&[("width", json!(640)), ("height", json!(360))]))
                .expect("made");
        assert_eq!(
            stand_in.set_density(2.0),
            Some(FrameSize::new(640, 360).expect("size"))
        );
        let at = MediaTime::zero(Timebase::MILLIS);
        let first = stand_in.frame(at).expect("frame");
        assert_eq!(first.info().size, FrameSize::new(1, 1).expect("size"));
        assert!(Arc::ptr_eq(&first, &stand_in.frame(at).expect("frame")));
        stand_in.show(at);
        assert!(!Arc::ptr_eq(&first, &stand_in.frame(at).expect("frame")));
        // Out of range falls back.
        let mut odd = StandIn::new(&settings(&[("width", json!(8))])).expect("made");
        assert_eq!(
            odd.set_density(1.0),
            Some(FrameSize::new(1920, 1080).expect("size"))
        );
    }

    #[test]
    fn only_the_size_builds_a_stand_in() {
        let all = settings(&[
            ("width", json!(64)),
            ("height", json!(32)),
            ("speed", json!(2.0)),
        ]);
        assert_eq!(
            stand_in_settings(&all),
            settings(&[("width", json!(64)), ("height", json!(32))])
        );
        assert!(is_pack_kind("space/warp"));
        assert!(!is_pack_kind("color"));
    }
}
