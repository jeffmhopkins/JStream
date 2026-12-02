//! Studio state: which scene is on program and which on preview, and the
//! transition running on program.
//!
//! Program and preview are runtime state, beside the outputs' state, not collection
//! state: `scene.switch` and `studio.set_preview` change them without a new `rev`, and
//! undo never touches them. Each always names a scene the collection has, whenever the
//! collection has one. The collection's first scene goes on program and on preview when
//! it is created, and when a batch deletes either scene, it moves to the first scene
//! left in display order. Reordering scenes never moves them. Preview is studio mode's
//! next scene: it changes nothing an output shows unless the output's mix is the preview
//! mix.
//!
//! A switch puts its scene on program at once; when its preset runs a transition, the
//! studio keeps it as [`Running`] until it ends, and the program mix draws it.
//!
//! The studio also names the scenes kept warm beside the program: the
//! Preview scene, then the show's upcoming scene and the scenes `scene.warm` warmed,
//! then the scenes kept warm by their `keep_warm` option, then those a
//! hotkey or a trigger switches to, then the scenes most recently on program, at most
//! the warm budget (`studio.set_warm`, [`DEFAULT_WARM_SCENES`] until it is set). The Preview scene is
//! warm even past the budget, so a budget of 0 keeps only it. A running transition's
//! destination is the program scene itself. The budget is an application setting: a
//! new collection's studio keeps it ([`Studio::fresh`]). So is its limit on the GPU bytes
//! the warm scenes hold, which the engine applies once it has planned them.
//!
//! Beside program's transition, the studio keeps each item of the internal show scene
//! that is fading in or out on its own ([`ShowFade`]), until it ends: an overlay's fade is
//! drawn over program and runs apart from program's transition, so both can overlap.
//!
//! # Program scene
//!
//! The program scene is runtime state in `studio.rs`, under the collection lock beside the
//! outputs' state, not in the graph. `scene.switch` sets it (`not_found` for a scene the
//! collection doesn't have) and emits `studio.changed`, with no `rev` change; a switch to
//! the scene already on program emits nothing. After every applied batch, undo and redo the
//! engine reconciles it: the collection's first scene goes on program when it is created, a
//! deleted program scene gives way to the first scene left (or none), and a reorder never
//! moves it. A scene's `role` changes none of this: a group is a scene here, and can go on
//! program. The internal show scene is the exception (*Snapshots*, The show scene):
//! `scene.switch` and `studio.set_preview` refuse it with `invalid_argument`, the first
//! scene that goes on program or preview is the first other one, and marking the scene on
//! program or preview as the show scene moves them to it (`Engine::set_show_scene`, which
//! then emits `studio.changed`). A batch, undo or redo that moves program emits
//! `studio.changed` right after its `state.changed`, naming the same request. The mock
//! applies the same rules, and the differential script holds the two to each other. Program
//! is not saved in the collection file, so an engine that loads one (a restart) starts with
//! its first scene on program. The program mix, on the render thread and in
//! `video.snapshot`, draws the program scene, and a switch re-plans it.
//!
//! **Preview** follows the same rules: `studio.set_preview` sets it (`not_found` for a
//! missing scene; setting the scene already there emits nothing), the first scene goes on
//! preview when it is created, and a deleted preview scene gives way to the first scene
//! left. A switch never moves it, and nothing draws it until E2's preview mix does. The
//! studio also names the **warm scenes** (`Studio::warm`, which reads the collection): the
//! Preview scene, then the scenes whose `keep_warm` option is on, in display order, then
//! the scenes a hotkey's or a trigger binding's `scene.switch` names, then the scenes most
//! recently on program, never the program scene or the show scene, each once, at most the
//! warm budget in all. The Preview scene is warm even past the budget. Right after it comes
//! the upcoming scene, the one a show runs to next (`Studio::upcoming`, named with
//! `State::set_upcoming`, `not_found` for a scene the collection doesn't hold; `None` while
//! no show runs; the running show names the scene of the program clip after the one under
//! its play head, see Shows): unless it is on program or is the Preview scene, it is warm
//! past the budget and the GPU limit too, so a media file on it is held at its first frame
//! and the cut to it starts nothing. After it come the scenes `scene.warm` warmed
//! (`Studio::request`, the longest warmed first, at most `MAX_WARM_SCENES`, one more
//! letting go of the oldest), warm past the budget and the GPU limit too, until each goes
//! on program (`Studio::switch` ends its request), `scene.cool` lets it go (`Studio::cool`)
//! or it is deleted; `scene.warm` refuses a keyframe scene (`invalid_argument`) and changes
//! nothing for the program scene. `Studio::warm_by` names why each scene is warm
//! (`WarmBy`), for `studio.get`'s `warm`. A budget of 0 keeps only those. A deleted scene
//! stops being upcoming or warmed, and is forgotten. The budget is `studio.set_warm`'s (0
//! to `MAX_WARM_SCENES`, `DEFAULT_WARM_SCENES` until set, `invalid_argument` past it), an
//! application setting: it changes no `rev` and emits nothing, a newly opened collection's
//! studio keeps it (`Studio::fresh`), and `studio.get` reports it. The engine answers it
//! before taking the collection lock (`Engine::warm_call`): it sets the budget, republishes
//! the warm scenes, and, with the collection lock released, saves the number in the file
//! the host named with `Engine::with_warm_file` (`warm_file.rs`, `warm-scenes.json` in the
//! data folder for the desktop app and the daemon), which the next start reads back. A file
//! that can't be read or holds too many is logged and read as none. The call's `gpu_mib`
//! also sets the warm scenes' GPU-memory limit (`Studio::gpu_mib`, 0 for none, the
//! default), which a call without it keeps; the studio keeps it as it keeps the count,
//! `studio.get` reports it as `warm_gpu_mib`, and the file holds it beside the count (a
//! file without it has no limit). Their captures stay running (see *Preview streams*), and
//! their other sources never rest (`LiveSources::set_warm`), so a page they show stays
//! loaded and painting, and a `restart_on_show` media file waits at its start with its
//! first frame decoded.
//!
//! Whether each warm scene is **ready** is `warm_ready.rs`'s `WarmReady`, which
//! `State::sync_warm` feeds after every plan (from `sync_sizes`), after
//! `studio.set_preview`, `scene.warm` and `scene.cool`, and once more after a call's
//! `take_primes`. A scene is ready once every source it draws, as `WarmCaptures` planned
//! it, has settled (`LiveSources::build_of`: its latest build installed, started or failed)
//! and, while the snapshot thread shares the program stage's GPU context
//! (`SharedGpu::lends`), it has been drawn ahead there with what it draws now: a `Print` of
//! its sources' builds and of how often a batch touched it. A scene whose print moved on (a
//! source built again, a batch that `State::take_primes` would have primed it for, which it
//! leaves to the warm scene's own prime, or `scene.warm` on a warmed scene) asks for
//! another prime once its sources settle; `flush_warm` plans those under the collection
//! lock and queues them with it released (`SnapshotWorker::prime_scene_then`, a newer prime
//! of the same scene taking the place of one still queued), at the call, at a source's
//! install, at `replan_and_sync`, when the engine gets a GPU context and with the
//! collection's primes. Each prime's answer (`warm_primed`, on the snapshot thread) marks
//! its print primed if it is still the one queued, syncs again and flushes what that asks
//! for. Without a shared context a scene is ready once its sources have settled; a cold one
//! never is. A change to what `studio.get`'s `warm` reports sends `studio.warm_changed`.
//!
//! The **3D rendering switches** (`studio.set_rendering`) are an application setting too,
//! checked before the collection lock (`rendering_refusal`) and applied by
//! `Engine::apply_rendering`: a `screen_space_steps` that isn't one of
//! `SCREEN_SPACE_STEPS`, a `max_probe_resolution` that isn't one of `PROBE_RESOLUTIONS`, a
//! `model_resolution` that is neither 0 nor in `MODEL_RESOLUTION_RANGE` (50 to 100), a
//! `min_model_resolution` outside it, a `model_antialiasing` that isn't one of
//! `MODEL_ANTIALIASING`, a `model_post_antialiasing` this version doesn't know, a
//! `model_temporal_history` that isn't one of `TEMPORAL_HISTORY`, or a 3D model limit that
//! isn't one of its choices (`RenderFeaturesChange::model_limit_refusal`), is
//! `invalid_argument` and changes nothing; otherwise each switch the call names takes its
//! value (`RenderFeatures::with`), the live sources' `FilterAssets` take them
//! (`LiveSources::set_features`), and the 3D model limits (with `model_compress_textures`)
//! become the `ModelLimits` the sources' `Context` loads model files under
//! (`live::model_limits`), every `model` source built again when they changed, each frame's
//! compositor holds its uploads, mip chains and sky bakes compact as `compact_textures`
//! says (`Compositor::set_compact_textures`), and the engine re-plans when one changed and,
//! with the collection lock released, saves them in the file the host named with
//! `Engine::with_rendering_file` (`rendering_file.rs`, `rendering.json` in the data folder
//! for the desktop app and the daemon), which the next start reads back. A change then
//! primes every scene, with the file's lock released (*Priming*, under *Snapshots*). With a
//! GPU context to share, a valid change that alters the switches and finds a scene on
//! program is held first (`Engine::held_rendering`): the program scene is planned with the
//! new switches and primed (`SnapshotWorker::prime_then`), and the change is applied,
//! audited and answered on the snapshot thread once that prime is drawn or skipped, so the
//! output keeps drawing the old way meanwhile rather than freezing on a frame that
//! compiles. While one is held, a later change is compared with the switches the held ones
//! leave and queued behind them, primed if it changes them and otherwise queued to apply in
//! its turn (`SnapshotWorker::then_in_turn`), so the changes apply in the order they were
//! called (`a_rendering_change_held_for_its_prime_keeps_call_order`). A held change waits
//! for every prime queued before it, a previous change's other scenes among them, so one
//! made soon after another can take seconds to answer. Any other change is applied and
//! answered at once. A file that can't be read is logged and read as none, and a switch it
//! leaves out takes its default (on, but screen-space reflections off, and models drawn
//! with 4 samples). `studio.get` reports them as `rendering`. Every plan reads them (see
//! *Snapshots*).
//!
//! **Transitions**. A switch resolves its preset (`transition::resolve`: the preset it
//! names, else the new scene's `transition_in`, else the old scene's `transition_out`, else
//! the default). A `cut`, a zero duration, or a kind this engine can't run puts the scene
//! on program for the next frame. A `fade`, `move` or `stinger` puts it on program at once
//! too, and keeps a `Running` transition beside it in the studio: where it starts from, the
//! scene it goes to, its start on the media clock, and the resolved preset.
//! `studio.changed` names the preset and the transition's length. While it runs,
//! `snapshot::plan_program` plans the transition instead of the program scene:
//! `transition::plan` pairs the starting items with the program scene's (as the collection
//! holds them now, so an edit mid-transition shows), and the shot carries one `Track` per
//! item, which the render thread samples at each frame's time. The plan's wake time
//! includes the end, so the engine re-plans then, sees the transition has ended and lets it
//! go; from that frame the program scene is drawn alone. That plan still looked at the
//! scene it left, so the engine plans once more at once without the transition: the sources
//! only the old scene drew are then not reached, and a switch back shows them again
//! (`restart_on_show`) and they rest meanwhile, even when nothing else asks for a plan
//! before it. A switch while a transition runs samples it at the switch time
//! (`snapshot::on_screen`, the function the render thread draws with) and starts the new
//! one from those items, so nothing jumps. A transition that has ended though no plan has
//! let it go yet (the clock held) isn't sampled: `snapshot::still_on_screen` finds it
//! ended, and the switch, `set_keyframe` and `item.show` start from the program scene at
//! rest, as after the plan that lets it go. Any of them that cuts short a Move drawn as the
//! scene carries that Move's running fades (`Running::carried`, found by
//! `Engine::running_fades` through `snapshot::glide_fades`), and an `item.show` or
//! `item.hide` that starts from program at rest or so is marked `Running::in_place`. A
//! switch to the scene already on program, even mid-transition, does nothing. An edit that
//! moves program drops the transition. Beside it the studio keeps the show scene's items
//! fading in or out on their own (`Studio::fades`, one `ShowFade` per item: its start,
//! direction, effect and timing), which no switch touches. A new fade of an item replaces
//! the one it ran; one reversed partway with no delay on either side starts as far along as
//! the last had still to go (`ShowFade::after`), so it turns back without a jump. Each plan
//! first lets go of the fades that ended, or whose item left the show scene
//! (`Studio::end_fades`).
//!
//! A `stinger` pairs nothing: what is on screen shows until its `cut_ms` (at most the
//! duration) and the new scene from then on, with no effect (`transition::cut_under`). Its
//! `scene`'s items, planned as the scene places them, are drawn over both as
//! `Track::Through` (`transition::through`): each comes in by its own appear effect after
//! its delay plus `stagger_ms` × its index and is in by the cut, then goes by its disappear
//! effect after the cut by the same delay, and is gone at the end. The transition runs for
//! its whole duration. A preset with no scene cuts at the cut point; the scene it names
//! can't be deleted while it does (the graph lists the preset as a blocker, and
//! `delete.plan` sets its `scene` to `null`). The stinger scene's sources are shown when it
//! starts, so a `browser` source with `restart_on_show` plays from the beginning each time.
//!
//! Pairing and its inputs: each visible item that has a frame (or places a nested scene, or
//! a `display` or `window` source showing its capture) becomes a `Visual` at its stored
//! opacity, its placement converted to a geometry (a legacy placement through
//! `ItemGeometry::from_legacy` at its frame size; a reflection is not kept mid-transition).
//! `move` pairs by source as the protocol says, except between two members of one family (a
//! scene and its keyframe scenes, `State::family_of`, decided when the switch starts):
//! those show the same items, so it pairs each item with itself (`Running::by_item`), which
//! stays exact when a source is placed twice or an item is hidden on one side. For `move`,
//! a nested scene's items are flattened into its parent only when its item covers the
//! canvas exactly (an identity placement, no crop, not rotated) and is opaque, so a scene
//! shown at another size or faded moves as one image. Within a family, such a group carries
//! its children's own tracks, planned by item between its two sides with the group item's
//! timing, which the pass that draws its layer samples at the frame's time, and the layers
//! the two sides planned for it, with their chains and boxes, are dropped when no track
//! reads them; a switch mid-Move holds them where `on_screen` finds them. Stagger delays
//! only the incoming items. A switch into a keyframe scene gives `transition::plan` that
//! keyframe's overrides, and an item the keyframe times takes its delay and easing in place
//! of the item's own and its duration in place of the preset's, on either side of the
//! switch; a group's children still follow the group item's timing. A switch's `via` is
//! checked when it starts (`transition::check_via`) and kept on the `Running` only for a
//! Move within the family. The planner then plans each stop as a side of its own into a
//! scratch shot it drops (`Planner::pass_through`), so nothing only a stop shows is drawn,
//! and gives each pair its values in the stops that show it (`Track::Pair`'s `via`,
//! `Stops`); the sampler runs the pair along one curve through them. A group's children
//! inside its layer go straight between their ends. Audio does not follow a transition yet
//! (D29).
//!
//! Cameras: each pass of a scene carries the cameras its effective camera comes from (its
//! own or a keyframe variant's override, and a variant's parent's) as `Pass.camera`, and
//! live `scene.set_camera` values resolve through them as committed ones do
//! (`LiveParams::camera`): a live removal of a variant's override falls back to its
//! parent's camera, and a live removal of the parent's makes its variants 2D. The switch
//! records the camera on screen when it starts (`Running.from_camera`, which a switch
//! mid-Move takes from the running Move). A Move between two 3D scenes interpolates the
//! camera with the Move's own timing (`move_camera`: `lerp_camera` for a straight Move, or
//! along the curve through the cameras of a path's stops, `TrackCameras.via`, a 2D stop
//! through the framing camera, and around the target under a `camera_path` of `orbit`,
//! `Run::orbit`; its focus and blur too, a side with no focus taken as focused where the
//! other is with no blur) and draws both sides' tracks through it. A Move between a 3D side
//! and a 2D one moves too: `Planner::track_cameras` takes the canvas's framing camera for
//! the 2D end, which draws it as 2D does, unless `Planner::transition` finds an item on the
//! 2D side that the framing camera would draw differently (tilted, turned, pushed in depth
//! or a billboard, `framed_alike`), in which case it plans a Fade of the same duration, its
//! sides planned again unflattened as a Fade's are; the engine no longer fades such a
//! switch up front. A Fade keeps each side's own camera on its items. A keyframe of a 2D
//! scene may have a camera of its own (`PassCamera::committed` is the override, else the
//! parent's), and a live removal of a 3D parent's camera makes its keyframes 2D while it
//! lasts. A stinger's items are seen through their own scene's camera
//! (`TrackCameras.overlay`), none for a 2D stinger scene, in a `depth_run` of their own
//! (one past every run held from the screen, `TrackCameras.overlay_run`), so they sort
//! among themselves and stay over the scenes under them and over a stinger they cut short.
//! A switch that cuts a transition short takes what is on screen with the camera each item
//! was seen through and the depth run it sorted in (`Seen::Held`): it leaves through that
//! camera, a stinger's items still over what they covered (a whole scene's picture, drawn
//! flat, holds its scene's own camera, which drew it, so a Move from it starts there and
//! not at the framing camera of a 2D side), and only a screen seen through one camera (a
//! Move cut short) moves it toward the new scene's, for every track; one seen through
//! several (a Fade or stinger between cameras) makes the switch a Fade
//! (`transition::shared_camera`).

use std::collections::BTreeMap;

use jstream_graph::State;
use jstream_media::MediaTime;
use jstream_protocol::{
    Action, DEFAULT_WARM_SCENES, EntityKind, ItemId, MAX_WARM_SCENES, ProtocolError, SceneId,
    WarmBy,
};

use crate::transition::{Running, ShowFade};

/// The most scenes the studio remembers as recently on program: as many as the largest
/// budget can keep warm.
const RECENT: usize = MAX_WARM_SCENES as usize;

/// The studio state the engine keeps under its collection lock.
#[derive(Debug)]
pub(crate) struct Studio {
    program: Option<SceneId>,
    preview: Option<SceneId>,
    /// The scene a show runs to next, kept warm right after Preview so its media is
    /// cued at its start and the cut to it is seamless (alpha.13 ST6). Set by the show
    /// runner; `None` while no show runs.
    upcoming: Option<SceneId>,
    /// The scenes `scene.warm` warmed, the longest warmed first, at most
    /// [`RECENT`], never the program scene. Each is kept warm past the budget and the
    /// GPU limit, as `upcoming` is, until it goes on program or `scene.cool` lets it go.
    requested: Vec<SceneId>,
    running: Option<Running>,
    /// The show scene's items fading in or out on their own, by item, until each ends.
    fades: BTreeMap<ItemId, ShowFade>,
    /// The scenes on program before the current one, the most recent first, never the
    /// program scene, at most [`RECENT`].
    recent: Vec<SceneId>,
    /// How many scenes besides the program are kept warm, at most [`MAX_WARM_SCENES`].
    budget: usize,
    /// The limit on the warm scenes' estimated GPU memory in MiB, 0 for none.
    gpu_mib: u32,
}

impl Default for Studio {
    fn default() -> Self {
        Studio {
            program: None,
            preview: None,
            upcoming: None,
            requested: Vec::new(),
            running: None,
            fades: BTreeMap::new(),
            recent: Vec::new(),
            budget: DEFAULT_WARM_SCENES as usize,
            gpu_mib: 0,
        }
    }
}

impl Studio {
    /// The studio for a newly opened collection: nothing on program or preview yet, and
    /// this studio's warm budget, which belongs to the application.
    pub(crate) fn fresh(&self) -> Studio {
        Studio {
            budget: self.budget,
            gpu_mib: self.gpu_mib,
            ..Studio::default()
        }
    }

    /// How many scenes besides the program are kept warm.
    pub(crate) fn budget(&self) -> usize {
        self.budget
    }

    /// Sets the warm budget, which the caller checked is at most [`MAX_WARM_SCENES`].
    /// `true` when it changed.
    pub(crate) fn set_budget(&mut self, budget: usize) -> bool {
        let budget = budget.min(RECENT);
        let changed = self.budget != budget;
        self.budget = budget;
        changed
    }

    /// The limit on the warm scenes' estimated GPU memory in MiB, 0 for none.
    pub(crate) fn gpu_mib(&self) -> u32 {
        self.gpu_mib
    }

    /// The same limit in bytes, `None` for none.
    pub(crate) fn gpu_limit(&self) -> Option<u64> {
        (self.gpu_mib > 0).then(|| u64::from(self.gpu_mib) << 20)
    }

    /// Sets the GPU-byte limit, which the caller checked is at most
    /// [`MAX_WARM_GPU_MIB`](jstream_protocol::MAX_WARM_GPU_MIB). `true` when it changed.
    pub(crate) fn set_gpu_mib(&mut self, gpu_mib: u32) -> bool {
        let changed = self.gpu_mib != gpu_mib;
        self.gpu_mib = gpu_mib;
        changed
    }

    /// The scene on program, or `None` while the collection has no scene.
    pub(crate) fn program(&self) -> Option<&SceneId> {
        self.program.as_ref()
    }

    /// The scene on preview, or `None` while the collection has no scene.
    pub(crate) fn preview(&self) -> Option<&SceneId> {
        self.preview.as_ref()
    }

    /// The transition running toward the program scene, if one is.
    pub(crate) fn running(&self) -> Option<&Running> {
        self.running.as_ref()
    }

    /// The show scene's items fading in or out on their own.
    pub(crate) fn fades(&self) -> &BTreeMap<ItemId, ShowFade> {
        &self.fades
    }

    /// Starts `fade` on `item_id`, an item of the show scene, at `now`, in place of the
    /// one it ran ([`ShowFade::after`]); `None` shows or hides it at once, which ends a
    /// fade it ran.
    pub(crate) fn fade(&mut self, item_id: ItemId, fade: Option<ShowFade>, now: MediaTime) {
        match fade {
            Some(fade) => {
                let fade = fade.after(self.fades.get(&item_id), now);
                self.fades.insert(item_id, fade);
            }
            None => {
                self.fades.remove(&item_id);
            }
        }
    }

    /// Lets go of the fades that have ended by `now`, and of those whose item is no
    /// longer an item of `collection`'s show scene. `true` when one went.
    pub(crate) fn end_fades(&mut self, collection: &State, now: MediaTime) -> bool {
        let before = self.fades.len();
        let show = collection.show_scene();
        self.fades.retain(|item_id, fade| {
            !fade.ended(now)
                && collection
                    .item(item_id)
                    .is_some_and(|(scene, _)| Some(scene.id()) == show)
        });
        self.fades.len() != before
    }

    /// Puts `scene_id`, which the caller checked, on program, with `running` as the
    /// transition toward it, or none for a cut.
    pub(crate) fn switch(&mut self, scene_id: SceneId, running: Option<Running>) {
        if let Some(left) = self.program.take().filter(|left| *left != scene_id) {
            self.recent.retain(|id| *id != left);
            self.recent.insert(0, left);
        }
        self.recent.retain(|id| *id != scene_id);
        self.recent.truncate(RECENT);
        // A warmed scene's request ends once it is on program.
        self.requested.retain(|id| *id != scene_id);
        self.program = Some(scene_id);
        self.running = running;
    }

    /// The scenes kept warm beside the program, in priority order, as
    /// [`Self::warm_by`] names them.
    pub(crate) fn warm(&self, collection: &State) -> Vec<SceneId> {
        self.warm_by(collection)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// The scenes kept warm beside the program, in priority order, each
    /// with why: the Preview scene, even past the budget; then the upcoming scene a show
    /// runs to next ([`Self::set_upcoming`]) and the scenes `scene.warm` warmed
    /// ([`Self::request`]), the longest warmed first, past the budget too;
    /// then the scenes `collection` keeps warm (`keep_warm`), in display order; then the
    /// scenes its hotkeys and its trigger bindings switch to; then the scenes most
    /// recently on program. At most the budget in all, the scenes before the kept-warm
    /// ones counted, never the program scene, each once.
    pub(crate) fn warm_by(&self, collection: &State) -> Vec<(SceneId, WarmBy)> {
        let mut warm: Vec<(SceneId, WarmBy)> = Vec::with_capacity(self.budget.max(1));
        let program = self.program.as_ref();
        let has = |warm: &[(SceneId, WarmBy)], id: &SceneId| warm.iter().any(|(w, _)| w == id);
        if let Some(preview) = self.preview.as_ref().filter(|id| Some(*id) != program) {
            warm.push((preview.clone(), WarmBy::Preview));
        }
        if let Some(upcoming) = self
            .upcoming
            .as_ref()
            .filter(|id| Some(*id) != program && !has(&warm, id))
        {
            warm.push((upcoming.clone(), WarmBy::Upcoming));
        }
        for id in &self.requested {
            if Some(id) != program && collection.scene(id).is_some() && !has(&warm, id) {
                warm.push((id.clone(), WarmBy::Request));
            }
        }
        let pinned = collection
            .scenes()
            .iter()
            .filter(|scene| scene.options().keep_warm)
            .map(|scene| (scene.id(), WarmBy::KeepWarm));
        let bound = collection
            .hotkeys()
            .map(|(_, action)| action)
            .chain(collection.bindings().map(|(_, action)| action))
            .filter_map(|action| match action {
                Action::SceneSwitch { scene_id, .. } => Some(scene_id),
                _ => None,
            })
            .filter(|id| collection.scene(id).is_some())
            .map(|id| (id, WarmBy::Binding));
        let recent = self.recent.iter().map(|id| (id, WarmBy::Recent));
        for (id, by) in pinned.chain(bound).chain(recent) {
            if warm.len() >= self.budget {
                break;
            }
            if Some(id) != program && Some(id) != collection.show_scene() && !has(&warm, id) {
                warm.push((id.clone(), by));
            }
        }
        warm
    }

    /// The scenes `scene.warm` warmed, which no budget leaves cold.
    pub(crate) fn requested(&self) -> &[SceneId] {
        &self.requested
    }

    /// `scene.warm`: keeps `scene_id` warm past the budget and the GPU limit
    /// until it goes on program or [`Self::cool`] lets it go. Warming one more than
    /// [`RECENT`] lets go of the one warmed longest ago. `true` when the warmed scenes
    /// changed; the program scene, or one already warmed, changes nothing. `not_found`
    /// for a scene the collection doesn't hold, `invalid_argument` for the show scene
    /// and for a keyframe scene, which is warmed through its parent.
    pub(crate) fn request(
        &mut self,
        collection: &State,
        scene_id: &SceneId,
    ) -> Result<bool, ProtocolError> {
        exists(collection, scene_id)?;
        if collection
            .scene(scene_id)
            .is_some_and(|scene| scene.variant_of().is_some())
        {
            return Err(ProtocolError::invalid_argument(
                "scene_id",
                format!(
                    "scene `{scene_id}` is a keyframe scene, which is warmed through its parent"
                ),
            ));
        }
        if self.program.as_ref() == Some(scene_id) || self.requested.contains(scene_id) {
            return Ok(false);
        }
        if self.requested.len() >= RECENT {
            self.requested.remove(0);
        }
        self.requested.push(scene_id.clone());
        Ok(true)
    }

    /// `scene.cool`: lets go of a scene [`Self::request`] warmed. `true` when
    /// it had been; `not_found` for a scene the collection doesn't hold.
    pub(crate) fn cool(
        &mut self,
        collection: &State,
        scene_id: &SceneId,
    ) -> Result<bool, ProtocolError> {
        if collection.scene(scene_id).is_none() {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: scene_id.as_str().to_owned(),
            });
        }
        let before = self.requested.len();
        self.requested.retain(|id| id != scene_id);
        Ok(self.requested.len() != before)
    }

    /// The scene a show runs to next, kept warm past the budget beside Preview.
    pub(crate) fn upcoming(&self) -> Option<&SceneId> {
        self.upcoming.as_ref()
    }

    /// Names the scene a show runs to next, or `None` when no show runs: it stays warm
    /// past the budget and the GPU limit, as Preview does, so a media file on it is held
    /// at its first frame and the cut to it starts nothing. `true` when it changed, so
    /// the caller publishes the warm scenes again. A scene the collection doesn't hold
    /// is `not_found`.
    pub(crate) fn set_upcoming(
        &mut self,
        collection: &State,
        scene_id: Option<&SceneId>,
    ) -> Result<bool, ProtocolError> {
        if let Some(id) = scene_id {
            exists(collection, id)?;
        }
        if self.upcoming.as_ref() == scene_id {
            return Ok(false);
        }
        self.upcoming = scene_id.cloned();
        Ok(true)
    }

    /// Lets the running transition go once it has ended.
    pub(crate) fn finish(&mut self) {
        self.running = None;
    }

    /// Puts `scene_id` on preview. `Ok(true)` when preview changed, `Ok(false)` when the
    /// scene was already on preview, and `not_found` when the collection has no such
    /// scene.
    pub(crate) fn set_preview(
        &mut self,
        collection: &State,
        scene_id: &SceneId,
    ) -> Result<bool, ProtocolError> {
        exists(collection, scene_id)?;
        if self.preview.as_ref() == Some(scene_id) {
            return Ok(false);
        }
        self.preview = Some(scene_id.clone());
        Ok(true)
    }

    /// Follows the collection after it changed. A program or preview scene the
    /// collection no longer has gives way to its first scene, and an empty one takes the
    /// first scene once there is one. A transition toward a program scene that moved is
    /// dropped: the new one shows at once. A recent or warmed scene the collection no
    /// longer has is forgotten. `true` when program or preview changed.
    pub(crate) fn reconcile(&mut self, collection: &State) -> bool {
        self.recent.retain(|id| collection.scene(id).is_some());
        self.requested.retain(|id| collection.scene(id).is_some());
        if self
            .upcoming
            .as_ref()
            .is_some_and(|id| collection.scene(id).is_none())
        {
            self.upcoming = None;
        }
        let show = collection.show_scene();
        let first = collection
            .scenes()
            .iter()
            .map(|scene| scene.id())
            .find(|id| Some(*id) != show)
            .cloned();
        let mut changed = false;
        for slot in [&mut self.program, &mut self.preview] {
            let kept = slot
                .as_ref()
                .is_some_and(|id| collection.scene(id).is_some() && Some(id) != show);
            if !kept && *slot != first {
                *slot = first.clone();
                changed = true;
            }
        }
        if self
            .running
            .as_ref()
            .is_some_and(|running| Some(&running.to) != self.program.as_ref())
        {
            self.running = None;
        }
        changed
    }
}

/// `not_found` unless the collection has scene `scene_id`, and `invalid_argument` for
/// the internal show scene, which draws over program and so never goes on it or on
/// preview.
pub(crate) fn exists(collection: &State, scene_id: &SceneId) -> Result<(), ProtocolError> {
    match collection.scene(scene_id) {
        Some(_) if collection.show_scene() == Some(scene_id) => {
            Err(ProtocolError::invalid_argument(
                "scene_id",
                format!("scene `{scene_id}` is the internal show scene, which nothing may show"),
            ))
        }
        Some(_) => Ok(()),
        None => Err(ProtocolError::NotFound {
            entity: EntityKind::Scene,
            id: scene_id.as_str().to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::Studio;
    use jstream_graph::Graph;
    use jstream_protocol::{Edit, EntityKind, ProtocolError, SceneId};

    fn scene(id: &str) -> SceneId {
        SceneId::new(id)
    }

    fn apply(graph: &mut Graph, edits: Vec<Edit>) {
        graph.apply(&edits, None).expect("the edits apply");
    }

    fn create(id: &str) -> Edit {
        Edit::SceneCreate {
            scene_id: scene(id),
            name: id.to_uppercase(),
            role: None,
        }
    }

    #[test]
    fn the_first_scene_goes_on_program_and_reordering_keeps_it() {
        let mut graph = Graph::new();
        let mut studio = Studio::default();
        assert!(!studio.reconcile(graph.state()));
        assert_eq!(studio.program(), None);

        apply(&mut graph, vec![create("a"), create("b")]);
        assert!(studio.reconcile(graph.state()));
        assert_eq!(studio.program(), Some(&scene("a")));
        assert_eq!(studio.preview(), Some(&scene("a")));

        apply(
            &mut graph,
            vec![Edit::SceneReorder {
                scene_id: scene("b"),
                index: 0,
            }],
        );
        assert!(!studio.reconcile(graph.state()));
        assert_eq!(studio.program(), Some(&scene("a")));
    }

    #[test]
    fn preview_names_an_existing_scene_and_is_idempotent() {
        let mut graph = Graph::new();
        let mut studio = Studio::default();
        apply(&mut graph, vec![create("a"), create("b")]);
        studio.reconcile(graph.state());
        assert_eq!(studio.preview(), Some(&scene("a")));

        assert_eq!(studio.set_preview(graph.state(), &scene("b")), Ok(true));
        assert_eq!(studio.set_preview(graph.state(), &scene("b")), Ok(false));
        assert_eq!(studio.preview(), Some(&scene("b")));
        assert_eq!(
            studio.set_preview(graph.state(), &scene("ghost")),
            Err(ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: "ghost".into(),
            })
        );
        assert_eq!(studio.preview(), Some(&scene("b")));

        studio.switch(scene("b"), None);
        assert_eq!(studio.program(), Some(&scene("b")));
        assert_eq!(
            studio.preview(),
            Some(&scene("b")),
            "a switch keeps preview"
        );
    }

    #[test]
    fn deleting_the_program_scene_moves_program_to_the_first_scene() {
        let mut graph = Graph::new();
        let mut studio = Studio::default();
        apply(&mut graph, vec![create("a"), create("b"), create("c")]);
        studio.reconcile(graph.state());
        studio.switch(scene("c"), None);
        studio
            .set_preview(graph.state(), &scene("c"))
            .expect("c exists");

        apply(
            &mut graph,
            vec![Edit::SceneDelete {
                scene_id: scene("c"),
            }],
        );
        assert!(studio.reconcile(graph.state()));
        assert_eq!(studio.program(), Some(&scene("a")));

        apply(
            &mut graph,
            vec![
                Edit::SceneDelete {
                    scene_id: scene("a"),
                },
                Edit::SceneDelete {
                    scene_id: scene("b"),
                },
            ],
        );
        assert!(studio.reconcile(graph.state()));
        assert_eq!(studio.program(), None);
    }

    #[test]
    fn warm_scenes_are_preview_then_the_most_recent_without_the_program() {
        let mut graph = Graph::new();
        let mut studio = Studio::default();
        apply(
            &mut graph,
            ["a", "b", "c", "d", "e"].into_iter().map(create).collect(),
        );
        studio.reconcile(graph.state());
        assert_eq!(
            studio.warm(graph.state()),
            Vec::<SceneId>::new(),
            "preview is the program"
        );

        studio.switch(scene("b"), None);
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("a")],
            "a is preview and was shown"
        );
        studio.switch(scene("c"), None);
        studio.switch(scene("b"), None);
        assert_eq!(studio.warm(graph.state()), vec![scene("a"), scene("c")]);
        studio.switch(scene("b"), None);
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("a"), scene("c")],
            "switching to the program again changes nothing"
        );

        studio
            .set_preview(graph.state(), &scene("e"))
            .expect("e exists");
        studio.switch(scene("d"), None);
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("e"), scene("b"), scene("c")],
            "preview first, then the most recent, capped"
        );

        apply(
            &mut graph,
            vec![Edit::SceneDelete {
                scene_id: scene("b"),
            }],
        );
        studio.reconcile(graph.state());
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("e"), scene("c"), scene("a")],
            "a deleted scene is forgotten"
        );
    }

    #[test]
    fn the_budget_bounds_the_recent_scenes_but_never_drops_preview() {
        let mut graph = Graph::new();
        let mut studio = Studio::default();
        apply(
            &mut graph,
            ["a", "b", "c", "d", "e", "f"]
                .into_iter()
                .map(create)
                .collect(),
        );
        studio.reconcile(graph.state());
        for id in ["b", "c", "d", "e", "f"] {
            studio.switch(scene(id), None);
        }
        studio
            .set_preview(graph.state(), &scene("a"))
            .expect("a exists");
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("a"), scene("e"), scene("d")],
            "the default budget is 3"
        );

        assert!(studio.set_budget(0));
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("a")],
            "preview stays warm at 0"
        );
        assert!(!studio.set_budget(0), "the same budget changes nothing");

        assert!(studio.set_budget(5));
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("a"), scene("e"), scene("d"), scene("c"), scene("b")],
            "a larger budget brings back scenes shown before it was set"
        );

        let fresh = studio.fresh();
        assert_eq!(fresh.budget(), 5, "a new collection keeps the budget");
        assert_eq!(fresh.program(), None);
        assert!(fresh.warm(graph.state()).is_empty());
    }

    #[test]
    fn kept_warm_and_bound_scenes_rank_after_preview_and_before_the_recent_ones() {
        use jstream_protocol::{Action, Chord, SceneOptions};
        let mut graph = Graph::new();
        apply(
            &mut graph,
            ["a", "b", "c", "d", "e"].into_iter().map(create).collect(),
        );
        let mut studio = Studio::default();
        studio.reconcile(graph.state());
        studio.switch(scene("b"), None);
        studio.switch(scene("a"), None);
        studio
            .set_preview(graph.state(), &scene("c"))
            .expect("c exists");
        assert_eq!(studio.warm(graph.state()), vec![scene("c"), scene("b")]);

        apply(
            &mut graph,
            vec![
                Edit::SceneSetOptions {
                    scene_id: scene("e"),
                    options: SceneOptions {
                        keep_warm: true,
                        ..SceneOptions::default()
                    },
                },
                Edit::HotkeySet {
                    chord: Chord::new("F1"),
                    action: Action::SceneSwitch {
                        scene_id: scene("d"),
                        preset_id: None,
                        via: Vec::new(),
                    },
                },
            ],
        );
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("c"), scene("e"), scene("d")],
            "preview, kept warm, bound; the recent b is past the budget of 3"
        );
        studio.set_budget(8);
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("c"), scene("e"), scene("d"), scene("b")]
        );
        studio.switch(scene("e"), None);
        assert_eq!(
            studio.warm(graph.state()),
            vec![scene("c"), scene("d"), scene("a"), scene("b")],
            "a kept-warm scene on program is the program's"
        );
    }
}
