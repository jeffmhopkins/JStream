//! Studio state: which scene is on program and which on preview (ADR-0030), and the
//! transition running on program (ADR-0029).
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
//! The studio also names the scenes kept warm beside the program (ADR-0117 §7): the
//! Preview scene, then the show's upcoming scene and the scenes `scene.warm` warmed
//! (ADR-0270), then the scenes kept warm by their `keep_warm` option, then those a
//! hotkey or a trigger switches to, then the scenes most recently on program, at most
//! the warm budget (`studio.set_warm`, [`DEFAULT_WARM_SCENES`] until it is set). The Preview scene is
//! warm even past the budget, so a budget of 0 keeps only it. A running transition's
//! destination is the program scene itself. The budget is an application setting: a
//! new collection's studio keeps it ([`Studio::fresh`]). So is its limit on the GPU bytes
//! the warm scenes hold (ADR-0150), which the engine applies once it has planned them.
//!
//! Beside program's transition, the studio keeps each item of the internal show scene
//! that is fading in or out on its own ([`ShowFade`]), until it ends: an overlay's fade is
//! drawn over program and runs apart from program's transition, so both can overlap.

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
    /// The scenes `scene.warm` warmed (ADR-0270), the longest warmed first, at most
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
    /// The limit on the warm scenes' estimated GPU memory in MiB, 0 for none
    /// (ADR-0150).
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
        // A warmed scene's request ends once it is on program (ADR-0270).
        self.requested.retain(|id| *id != scene_id);
        self.program = Some(scene_id);
        self.running = running;
    }

    /// The scenes kept warm beside the program, in priority order (ADR-0117 §7), as
    /// [`Self::warm_by`] names them.
    pub(crate) fn warm(&self, collection: &State) -> Vec<SceneId> {
        self.warm_by(collection)
            .into_iter()
            .map(|(id, _)| id)
            .collect()
    }

    /// The scenes kept warm beside the program, in priority order (ADR-0117 §7), each
    /// with why: the Preview scene, even past the budget; then the upcoming scene a show
    /// runs to next ([`Self::set_upcoming`]) and the scenes `scene.warm` warmed
    /// ([`Self::request`], ADR-0270), the longest warmed first, past the budget too;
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

    /// The scenes `scene.warm` warmed, which no budget leaves cold (ADR-0270).
    pub(crate) fn requested(&self) -> &[SceneId] {
        &self.requested
    }

    /// `scene.warm` (ADR-0270): keeps `scene_id` warm past the budget and the GPU limit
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

    /// `scene.cool` (ADR-0270): lets go of a scene [`Self::request`] warmed. `true` when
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
