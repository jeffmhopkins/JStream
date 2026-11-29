//! Whether each warm scene is ready (ADR-0270): every source it draws has settled, and,
//! with a GPU context the snapshot thread shares with the program stage, it has been
//! drawn ahead there with what it draws now, so a switch to it waits for no shader.
//!
//! The engine tells [`WarmReady`] the warm scenes after each plan ([`WarmReady::sync`]).
//! A scene is drawn ahead once its sources have settled, and again whenever its
//! [`Print`] moves on: a source it draws is built again (its settings changed), or a
//! batch touched the scene ([`WarmReady::touch`]). The primes it asks for are queued by
//! the engine once its lock is let go ([`WarmReady::take_pending`]), and each answers
//! with [`WarmReady::primed`].

use std::collections::BTreeMap;

use jstream_protocol::{SceneId, SourceId, WarmBy, WarmScene};

/// What a warm scene was drawn ahead with: the builds of the sources it draws, and how
/// often a batch touched it while it was warm. A prime of an older print doesn't make
/// the scene ready.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Print {
    touched: u64,
    builds: Vec<(SourceId, u64)>,
}

/// One warm scene as the engine sees it after a plan.
pub(crate) struct Seen<'a> {
    pub(crate) scene_id: &'a SceneId,
    pub(crate) by: WarmBy,
    /// Whether the GPU-byte limit leaves it cold (ADR-0150).
    pub(crate) cold: bool,
    /// The sources it draws, nested scenes' included.
    pub(crate) sources: &'a [SourceId],
}

#[derive(Default)]
struct Readiness {
    /// How often a batch touched the scene since it became warm.
    touched: u64,
    /// The print of the prime queued last.
    queued: Option<Print>,
    /// The print of the prime drawn last.
    primed: Option<Print>,
}

/// The warm scenes' readiness, and what `studio.warm_changed` last reported.
#[derive(Default)]
pub(crate) struct WarmReady {
    scenes: BTreeMap<SceneId, Readiness>,
    report: Vec<WarmScene>,
    /// Primes asked for and not yet queued, the newest per scene.
    pending: Vec<(SceneId, Print)>,
}

impl WarmReady {
    /// Follows the warm scenes after a plan. `build_of` names a source's latest build
    /// and whether it has settled ([`crate::live::LiveSources::build_of`]); `primes` is
    /// whether the snapshot thread can draw ahead for the program stage. Without it a
    /// scene is ready once its sources have settled: there is nothing to make ahead. A
    /// cold scene is never ready and is drawn ahead again once it is warm. Returns the
    /// new report when it changed, for `studio.warm_changed`.
    pub(crate) fn sync<'a>(
        &mut self,
        warm: impl IntoIterator<Item = Seen<'a>>,
        build_of: impl Fn(&SourceId) -> Option<(u64, bool)>,
        primes: bool,
    ) -> Option<Vec<WarmScene>> {
        let mut report = Vec::new();
        let mut kept = BTreeMap::new();
        for seen in warm {
            let mut readiness = self.scenes.remove(seen.scene_id).unwrap_or_default();
            let ready = !seen.cold && {
                let settled = seen
                    .sources
                    .iter()
                    .all(|id| build_of(id).is_none_or(|(_, settled)| settled));
                if primes {
                    let print = Print {
                        touched: readiness.touched,
                        builds: seen
                            .sources
                            .iter()
                            .filter_map(|id| Some((id.clone(), build_of(id)?.0)))
                            .collect(),
                    };
                    if settled && readiness.queued.as_ref() != Some(&print) {
                        self.pending.retain(|(id, _)| id != seen.scene_id);
                        self.pending.push((seen.scene_id.clone(), print.clone()));
                        readiness.queued = Some(print.clone());
                    }
                    settled && readiness.primed.as_ref() == Some(&print)
                } else {
                    settled
                }
            };
            if !seen.cold {
                kept.insert(seen.scene_id.clone(), readiness);
            }
            report.push(WarmScene {
                scene_id: seen.scene_id.clone(),
                by: seen.by,
                ready,
                cold: seen.cold,
            });
        }
        // A scene that left the warm scenes is drawn ahead again when it comes back.
        self.scenes = kept;
        self.pending.retain(|(id, _)| self.scenes.contains_key(id));
        (report != self.report).then(|| {
            self.report.clone_from(&report);
            report
        })
    }

    /// Whether `scene_id` is warm and not cold, so its primes are this tracker's.
    pub(crate) fn tracks(&self, scene_id: &SceneId) -> bool {
        self.scenes.contains_key(scene_id)
    }

    /// A batch changed `scene_id` or what it draws: a warm scene is drawn ahead again at
    /// the next [`Self::sync`].
    pub(crate) fn touch(&mut self, scene_id: &SceneId) {
        if let Some(readiness) = self.scenes.get_mut(scene_id) {
            readiness.touched += 1;
        }
    }

    /// The primes to queue, each with the print it draws.
    pub(crate) fn take_pending(&mut self) -> Vec<(SceneId, Print)> {
        std::mem::take(&mut self.pending)
    }

    /// The snapshot thread drew (or let go of) `scene_id`'s prime of `print`. Only the
    /// prime queued last counts: one a newer prime replaced is let go of with its print.
    /// The caller syncs again to report it.
    pub(crate) fn primed(&mut self, scene_id: &SceneId, print: Print) {
        if let Some(readiness) = self.scenes.get_mut(scene_id)
            && readiness.queued.as_ref() == Some(&print)
        {
            readiness.primed = Some(print);
        }
    }

    /// The warm scenes as last reported, for `studio.get`.
    pub(crate) fn report(&self) -> &[WarmScene] {
        &self.report
    }
}

#[cfg(test)]
mod tests {
    use super::{Seen, WarmReady};
    use jstream_protocol::{SceneId, SourceId, WarmBy};
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    fn seen<'a>(scene_id: &'a SceneId, sources: &'a [SourceId]) -> Seen<'a> {
        Seen {
            scene_id,
            by: WarmBy::Request,
            cold: false,
            sources,
        }
    }

    /// A scene is ready once its sources have settled and its prime of what they are now
    /// has been drawn; a rebuilt source or a touch makes it wait for another.
    #[test]
    fn a_warm_scene_is_ready_once_its_sources_settle_and_its_prime_is_drawn() {
        let scene = SceneId::new("s");
        let sources = [SourceId::new("model")];
        let builds = RefCell::new(BTreeMap::from([(sources[0].clone(), (1u64, false))]));
        let build_of = |id: &SourceId| builds.borrow().get(id).copied();
        let mut ready = WarmReady::default();

        let report = ready
            .sync([seen(&scene, &sources)], build_of, true)
            .expect("the first report");
        assert!(!report[0].ready, "its model is still loading");
        assert!(
            ready.take_pending().is_empty(),
            "nothing is drawn ahead yet"
        );

        builds.borrow_mut().insert(sources[0].clone(), (1, true));
        assert_eq!(ready.sync([seen(&scene, &sources)], build_of, true), None);
        let pending = ready.take_pending();
        assert_eq!(pending.len(), 1, "settled, it is drawn ahead");
        assert!(!ready.report()[0].ready);

        let (_, print) = pending.into_iter().next().expect("one prime");
        ready.primed(&scene, print);
        let report = ready
            .sync([seen(&scene, &sources)], build_of, true)
            .expect("ready now");
        assert!(report[0].ready);
        assert!(ready.take_pending().is_empty(), "drawn once");

        // Its settings change: a new build, which waits, then another prime.
        builds.borrow_mut().insert(sources[0].clone(), (2, false));
        let report = ready
            .sync([seen(&scene, &sources)], build_of, true)
            .expect("not ready");
        assert!(!report[0].ready);
        builds.borrow_mut().insert(sources[0].clone(), (2, true));
        ready.sync([seen(&scene, &sources)], build_of, true);
        let stale = ready.take_pending().pop().expect("drawn ahead again").1;

        // A touch before that prime is drawn asks for one more; the older one's answer
        // doesn't make it ready.
        ready.touch(&scene);
        ready.sync([seen(&scene, &sources)], build_of, true);
        let fresh = ready.take_pending().pop().expect("drawn ahead once more").1;
        ready.primed(&scene, stale);
        ready.sync([seen(&scene, &sources)], build_of, true);
        assert!(!ready.report()[0].ready, "the older prime doesn't count");
        ready.primed(&scene, fresh);
        ready.sync([seen(&scene, &sources)], build_of, true);
        assert!(ready.report()[0].ready);
    }

    /// Without a context to draw ahead on, settled sources are enough; a cold scene is
    /// never ready and asks for no prime.
    #[test]
    fn without_primes_settled_is_ready_and_a_cold_scene_never_is() {
        let scene = SceneId::new("s");
        let sources = [SourceId::new("page")];
        let build_of = |_: &SourceId| Some((1, true));
        let mut ready = WarmReady::default();
        let report = ready
            .sync([seen(&scene, &sources)], build_of, false)
            .expect("a report");
        assert!(report[0].ready);

        let cold = Seen {
            cold: true,
            ..seen(&scene, &sources)
        };
        let report = ready.sync([cold], build_of, true).expect("cold now");
        assert!(!report[0].ready && report[0].cold);
        assert!(ready.take_pending().is_empty());
        assert!(!ready.tracks(&scene));
    }

    /// A scene that leaves the warm scenes forgets its prime, and is drawn ahead again
    /// when it comes back; a source with no live instance waits for nothing.
    #[test]
    fn a_scene_that_leaves_and_comes_back_is_drawn_ahead_again() {
        let scene = SceneId::new("s");
        let sources = [SourceId::new("stored_frame")];
        let build_of = |_: &SourceId| None;
        let mut ready = WarmReady::default();
        ready.sync([seen(&scene, &sources)], build_of, true);
        let (_, print) = ready.take_pending().pop().expect("a prime");
        ready.primed(&scene, print);
        ready.sync([seen(&scene, &sources)], build_of, true);
        assert!(ready.report()[0].ready);

        assert_eq!(
            ready.sync(std::iter::empty(), build_of, true),
            Some(Vec::new())
        );
        ready.sync([seen(&scene, &sources)], build_of, true);
        assert!(!ready.report()[0].ready);
        assert_eq!(ready.take_pending().len(), 1);
    }
}
