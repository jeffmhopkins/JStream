//! The show running: studio state, like the program scene, which the
//! `show.*` actions change, the live ticker advances and `studio.get` reports.
//!
//! The schedule is `jstream-anim`'s [`Runner`]: a pure state machine over a [`Plan`]
//! built from the collection's [`ShowInfo`] on every call, so an edit to a running show
//! takes effect at once. This file turns its [`Effect`]s into the calls a key, a pad or
//! MCP would make (`scene.switch`, `scene.set_keyframe`, `timeline.play`, a cue's
//! action), each at the exact time it fell due, and into `show.changed` events.
//!
//! # Shows
//!
//! The engine runs one show at a time as studio state beside the program scene
//! (`engine/shows.rs`): `show.play` builds `jstream-anim`'s show `Plan` from the
//! collection's `ShowInfo` (overlay tracks flattened by start, a `timeline.play` cue as a
//! sequence clip as long as its sequence, every other cue an event) and starts a `Runner`
//! from the start or as a jump to a bookmark would land. The plan is built again on every
//! call and tick, and when an edit (`show.set`) changes it the runner re-plans onto it at
//! the same show time (`Runner::replan`), so a clip changed or removed under the play head
//! takes effect at once. The live ticker advances it before the timelines (`show_tick`), as
//! do `clock.step` and `clock.release`, so a sequence clip's cues fire on time. A show call
//! ends by ticking the show and the timelines and waking the ticker (`show_settle`), so
//! after a jump it plans from the landing, not the point it was waiting for. `show.play` at
//! a bookmark lands as a jump there would, with its arrive transition; `show.play` with no
//! bookmark of the show the runner holds by hand (`show.pause`, `Runner::pause`) plays it
//! on from where it holds instead of from the start. `show.pause` holds a playing show's
//! play head where it is, stops the sequences it started and keeps program as it is;
//! `show.continue` plays on from there too. Program, its media included, runs on through
//! the pause. Each `Effect` runs as of its own time (`cue_at`) as the call a key or pad
//! would make: `scene.switch` with the clip's preset; for a keyframe marker, a
//! `scene.switch` of program to that keyframe scene (or back to its family's own scene for
//! none), with the marker's preset, when the keyframe is of the scene on program (a placed
//! keyframe, `scene.set_keyframe`, only changes how other scenes draw a scene, never
//! program itself), else `scene.set_keyframe` on the program scene; `timeline.play` or
//! `timeline.seek` and `timeline.stop`, or the cue's own action (a `show.*` action in a cue
//! is skipped, so a cue can't re-enter the runner). A clip whose scene draws a `media` file
//! is timed: a jump into it, or within it, seeks every such file the scene's family draws
//! to that spot (`source.seek`'s `LiveSources::seek`, as of the effect's time), and so does
//! an overlay put up partway through its clip. After each tick the scene of the program
//! clip after the one under the play head is the upcoming scene (`State::set_upcoming`, see
//! *Program scene*), or at a loop's last clip, unless the runner is leaving it
//! (`Runner::leaving`), the clip at the loop's start, which the wrap runs to; so its file
//! is held at its first frame and the cut to it starts nothing; it clears when the show
//! stops. `show.continue` is ignored while a scene switch's transition plays. A
//! `scene.switch` that the show didn't make takes the running show off script. `show.stop`,
//! deleting the show and opening a collection stop it, taking its overlays down and
//! stopping its sequences (a deleted show by the plan it ran, `Run::plan`). A show that
//! starts on the scene already on program restarts every `timer` source that scene draws
//! (`source.restart`), as the cut to it would have. `studio.get`'s `show` reports it, and
//! `show.changed` says what it did. `show.play` with `rehearse` runs the show on preview
//! instead (`rehearse` in the report): its program clips, and keyframe markers of the scene
//! on preview, go to preview as `studio.set_preview` would, its pauses, jumps, loops and
//! end report as usual, and nothing else runs, so program, the overlays, the sequences, the
//! cues, the channels and the mixer are left alone; it names no upcoming scene, restarts no
//! timer, and a hand switch of program doesn't take it off script.
//!
//! An overlay clip, and `overlay.show`, `overlay.hide` and `overlay.toggle` with or without
//! a show running, put a scene over program through the internal show scene (Program
//! scene): the first time a scene is an overlay, the engine makes the show scene if the
//! collection has none ("Show overlays"), a `scene` source of the overlay scene unless one
//! exists (`Overlay: <name>`), and a hidden item of it in the show scene, as one engine
//! change that is no client's undo step, and saves the collection (if the show scene can't
//! be marked, the change is still logged and announced, and no item is returned). Showing
//! or hiding it then goes through `State::set_show_scene_item_shown`, so it fades over
//! program on its own, apart from any scene switch: a clip's `fade_in_ms` or `fade_out_ms`
//! is a plain fade of that length, and 0 uses the item's own show or hide transition.
//! `studio.get`'s `overlays` lists the scenes shown over program. A batch can't delete the
//! show scene (`not_found`, as for a scene it can't see). The overlay scene sources are
//! still listed with the collection's sources, and an overlay's place among the others
//! follows the order the items were made, not later track order. An audio clip
//! (`engine/show_audio.rs`) brings its source up for its span. A source whose audio follows
//! `when_shown` (a webcam's microphone, a nested scene) or that is a `media` file gets an
//! item of the show scene at opacity 0 (`show-audio-<n>`, made as an overlay's is), shown
//! while a clip of it is up: the show scene is drawn over program, so the source is shown
//! on the Program mix and heard, and the plan reaches it, so a file plays from its start as
//! it comes up. A clip brought up part way in, or again across a jump or a loop wrap, seeks
//! it to its place (`LiveSources::seek`). An `always` source gets no item. While a show
//! runs, every source on its audio tracks is the show's: its fader follows the clip up
//! (`AudioClip::gain_db_at`: up to the clip's level over its fade in, down over its fade
//! out, linear in amplitude), sits at −100 dB while no clip of it is up, and falls over
//! about 0.3 s when a jump, a wrap or a stop cuts a clip off, then the item hides. The
//! levels are live values the collection is drawn and heard with (`refresh_shown`), under a
//! live drag's and the value bindings', so the collection's own fader is never written; the
//! live ticker moves them a frame at a time while a fade runs, and wakes at the next fade
//! out. A source whose fader is set while the show drives it is left to that until its next
//! clip comes up. When the show stops, its faders go back to the collection's over the same
//! short fade, once the clips it had up have faded. A clip that ends while another clip of
//! the same source (on another track) is up leaves it up. A rehearsal moves no fader.
//! `src/tests/shows.rs` checks playing through, pausing before a pausing bookmark's point
//! and continuing, a cue firing, a non-pausing bookmark playing through, the end, going to
//! bookmarks by ID and number, Back, early Continue, arming, a hand switch going off
//! script, stopping, deleting, refused calls, a sequence clip's cue firing within the
//! `clock.step` that starts it, a jump waking the live ticker in real time, `show.pause`
//! holding show time until `show.continue` or `show.play` plays on, keyframe markers moving
//! program to a keyframe scene and back, an edit of the running show cutting program to the
//! clip now under the play head, an overlay clip up for its span and taken down when an
//! edit removes it or the show is deleted, the overlay actions with no show, the show scene
//! refusing a delete and being heard, the next program clip named upcoming (the loop's
//! first at its last clip), a rehearsal on preview leaving program, its cues and off script
//! alone, a webcam's audio clip held at the floor before it, heard and rising, level,
//! falling and down again over its clip, a hand on its fader taking over until the show
//! stops, a jump fading a cut-off clip down over the short fade, the stopped show handing a
//! source at the floor back to its own fader over that fade, and a source kept up by its
//! clip on a second track when the first ends. `src/tests/sources.rs` checks that a show's
//! jump into a timed clip, and within it, seeks its file
//! (`a_show_jump_into_a_timed_clip_seeks_its_file`). `src/tests/timelines.rs` checks that a
//! timeline played while the ticker waits for a later cue fires on time.

use std::task::Waker;

use jstream_anim::show::{
    AudioClip, Bookmark, Effect, EndOfShow, KeyframeMark, Landing, Leave, LoopRegion, OverlayClip,
    Plan, ProgramClip, Runner, SequenceClip, ShowEvent, ShowKeys, Status, Step,
};
use jstream_graph::Graph;
use jstream_protocol::{
    Action, ClientId, Edit, EntityKind, Event, ItemId, LoopLeave, ProtocolError, RequestId,
    RunningShow, SceneId, Settings, ShowChange, ShowEnd, ShowId, ShowInfo, ShowState, SourceId,
    SourceKind, TimelineId, TransitionPresetId,
};

use super::State;
use crate::timelines::CueAct;

/// The engine's types, for the runner.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Keys;

impl ShowKeys for Keys {
    type Scene = SceneId;
    type Timeline = TimelineId;
    type Bookmark = String;
    type Loop = String;
    type Track = String;
    type Source = SourceId;
    type Preset = TransitionPresetId;
    type Action = CueAct;
}

/// The show running.
#[derive(Debug)]
pub(super) struct Run {
    /// Which show.
    pub(super) show_id: ShowId,
    /// Its play head.
    pub(super) runner: Runner<TimelineId>,
    /// The client and request that started it, which its effects are credited to.
    pub(super) by: (ClientId, RequestId),
    /// The plan as of the last call, so an edit of the running show can be carried over
    /// (`Runner::replan`).
    pub(super) plan: Plan<Keys>,
    /// Whether it rehearses on preview: its clips and keyframes
    /// go to preview, and program, the overlays, the sequences, the cues, the channels
    /// and the mixer are left alone.
    pub(super) rehearse: bool,
}

/// The plan of `info`, as the runner reads it: the overlay tracks' clips flattened by
/// start, a `timeline.play` cue as a sequence clip as long as its sequence, and every
/// other cue as an event.
pub(super) fn plan(info: &ShowInfo, graph: &Graph) -> Plan<Keys> {
    let program = info
        .program
        .iter()
        .map(|clip| ProgramClip {
            scene: clip.scene_id.clone(),
            length_ms: clip.length_ms,
            transition: clip.preset_id.clone(),
            timed: !media_sources(graph.state(), &clip.scene_id).is_empty(),
        })
        .collect();
    // A muted track plays as if it were empty.
    let mut overlays: Vec<OverlayClip<Keys>> = info
        .overlays
        .iter()
        .filter(|track| !track.muted)
        .flat_map(|track| {
            track.clips.iter().map(|clip| OverlayClip {
                track: track.track_id.clone(),
                scene: clip.scene_id.clone(),
                start_ms: clip.start_ms,
                length_ms: clip.length_ms,
                fade_in_ms: clip.fade_in_ms,
                fade_out_ms: clip.fade_out_ms,
                timed: !media_sources(graph.state(), &clip.scene_id).is_empty(),
            })
        })
        .collect();
    overlays.sort_by_key(|clip| clip.start_ms);
    let mut audio: Vec<AudioClip<Keys>> = info
        .audio
        .iter()
        .filter(|track| !track.muted)
        .flat_map(|track| {
            track.clips.iter().map(|clip| AudioClip {
                track: track.track_id.clone(),
                source: clip.source_id.clone(),
                start_ms: clip.start_ms,
                length_ms: clip.length_ms,
                fade_in_ms: clip.fade_in_ms,
                fade_out_ms: clip.fade_out_ms,
                gain_db: clip.gain_db.get(),
            })
        })
        .collect();
    audio.sort_by_key(|clip| clip.start_ms);
    let keyframes = info
        .keyframes
        .iter()
        .map(|marker| KeyframeMark {
            at_ms: marker.at_ms,
            keyframe: marker.keyframe_id.clone(),
            preset: marker.preset_id.clone(),
        })
        .collect();
    let mut sequences = Vec::new();
    let mut events = Vec::new();
    for cue in info
        .sequences
        .iter()
        .filter(|track| !track.muted)
        .flat_map(|track| track.cues.iter())
    {
        let action = cue.action();
        if let Some(Action::TimelinePlay { timeline_id, .. }) = &action {
            let length_ms = graph
                .state()
                .timeline(timeline_id)
                .map_or(1, |(_, timeline)| timeline.duration_ms.max(1));
            sequences.push(SequenceClip {
                timeline: timeline_id.clone(),
                start_ms: cue.at_ms,
                length_ms,
            });
        } else {
            events.push(ShowEvent {
                at_ms: cue.at_ms,
                action: CueAct(action),
            });
        }
    }
    sequences.sort_by_key(|clip| clip.start_ms);
    events.sort_by_key(|event| event.at_ms);
    let bookmarks = info
        .bookmarks
        .iter()
        .map(|b| Bookmark {
            id: b.bookmark_id.clone(),
            at_ms: b.at_ms,
            pausing: b.pausing,
            arrive: b.preset_id.clone(),
            limit_ms: b.continue_after_ms,
        })
        .collect();
    let loops = info
        .loops
        .iter()
        .map(|l| LoopRegion {
            id: l.loop_id.clone(),
            from_ms: l.start_ms,
            to_ms: l.end_ms,
            leave: match l.leave {
                LoopLeave::FinishPass => Leave::FinishPass,
                _ => Leave::AtOnce,
            },
            wrap: l.preset_id.clone(),
        })
        .collect();
    let end = match &info.end {
        ShowEnd::Loop => EndOfShow::Loop,
        ShowEnd::GoTo { bookmark_id } => EndOfShow::GoTo(bookmark_id.clone()),
        _ => EndOfShow::Stop,
    };
    Plan {
        program,
        overlays,
        audio,
        keyframes,
        sequences,
        events,
        bookmarks,
        loops,
        end,
        default_transition: info.preset_id.clone(),
    }
}

/// The `media` sources `scene` draws (its family's tree), which a jump into a clip of
/// it seeks (`source.seek`): what makes a clip timed.
fn media_sources(state: &jstream_graph::State, scene: &SceneId) -> Vec<SourceId> {
    sources_of_kind(state, scene, "media")
}

/// The sources of built-in `kind` that `scene`'s family draws, each once.
fn sources_of_kind(state: &jstream_graph::State, scene: &SceneId, kind: &str) -> Vec<SourceId> {
    let sources: std::collections::BTreeSet<SourceId> = state
        .tree_items(state.family_of(scene))
        .into_iter()
        .filter_map(|item| state.item(item).map(|(_, item)| item.source_id().clone()))
        .filter(|source| {
            state
                .source(source)
                .is_some_and(|s| matches!(s.kind(), SourceKind::Builtin { kind: k } if k == kind))
        })
        .collect();
    sources.into_iter().collect()
}

impl State {
    /// The running show's plan, or `None` with no show running or its show gone.
    pub(super) fn show_plan(&self) -> Option<Plan<Keys>> {
        let run = self.show.as_ref()?;
        let info = self.graph.show(&run.show_id)?;
        Some(plan(info, &self.graph))
    }

    /// The animation clock now, in nanoseconds.
    pub(super) fn show_now(&self) -> i64 {
        crate::timelines::ns(self.action_now())
    }

    /// Runs a `show.*` action. `None` for any other action.
    pub(super) fn show_action(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        action: &Action,
        wake: &mut Vec<Waker>,
    ) -> Option<Result<(), ProtocolError>> {
        if let Some((field, reason)) = action.show_problem() {
            return Some(Err(ProtocolError::invalid_argument(field, reason)));
        }
        let done = match action {
            Action::ShowPlay {
                show_id,
                bookmark_id,
                rehearse,
            } => self.show_play(
                (client_id, request_id),
                show_id,
                bookmark_id.as_deref(),
                *rehearse,
                wake,
            ),
            Action::ShowStop => {
                self.show_stop(ShowChange::Stopped, wake);
                Ok(())
            }
            Action::ShowPause => {
                self.show_step(wake, |runner, plan, now| runner.pause(plan, now));
                Ok(())
            }
            Action::ShowContinue => {
                if !self.in_transition() {
                    self.show_step(wake, |runner, plan, now| runner.continue_(plan, now));
                }
                Ok(())
            }
            Action::ShowBack => {
                self.show_step(wake, |runner, plan, now| runner.back(plan, now));
                Ok(())
            }
            Action::ShowSkip => {
                self.show_step(wake, |runner, plan, now| runner.skip(plan, now));
                Ok(())
            }
            Action::ShowGoTo {
                show_id,
                bookmark_id,
            } => {
                if self.graph.show(show_id).is_none() {
                    return Some(Err(ProtocolError::NotFound {
                        entity: EntityKind::Show,
                        id: show_id.to_string(),
                    }));
                }
                if self
                    .show
                    .as_ref()
                    .is_some_and(|run| run.show_id == *show_id)
                {
                    let id = bookmark_id.clone();
                    self.show_step(wake, move |runner, plan, now| match plan.bookmark(&id) {
                        Some(b) => runner.go_to(plan, b, now),
                        None => Vec::new(),
                    });
                }
                Ok(())
            }
            Action::ShowGoToNumber { number } => {
                let n = usize::from(*number).saturating_sub(1);
                self.show_step(wake, move |runner, plan, now| {
                    if n < plan.bookmarks.len() {
                        runner.go_to(plan, n, now)
                    } else {
                        Vec::new()
                    }
                });
                Ok(())
            }
            Action::ShowSeek { at_ms } => {
                let at = *at_ms;
                self.show_step(wake, move |runner, plan, now| {
                    runner.jump(plan, at, Landing::PlayOn, now)
                });
                Ok(())
            }
            Action::OverlayShow { scene_id } => self.overlay_action(scene_id, Some(true), wake),
            Action::OverlayHide { scene_id } => self.overlay_action(scene_id, Some(false), wake),
            Action::OverlayToggle { scene_id } => self.overlay_action(scene_id, None, wake),
            Action::ShowArm { at_ms } => {
                if let Some(run) = self.show.as_mut() {
                    run.runner.arm(*at_ms);
                }
                Ok(())
            }
            _ => return None,
        };
        Some(done)
    }

    /// Whether a scene switch's transition is still playing, so Continue is ignored.
    fn in_transition(&self) -> bool {
        let now = self.live.now();
        self.studio
            .running()
            .is_some_and(|running| running.elapsed_ms(now) < running.run.duration_ms as f32)
    }

    /// `show.play`: stops the show running, if another, and starts `show_id` at its
    /// start or at `bookmark_id`.
    fn show_play(
        &mut self,
        (client_id, request_id): (&ClientId, &RequestId),
        show_id: &ShowId,
        bookmark_id: Option<&str>,
        rehearse: bool,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        // Play on the show paused by hand plays it on from where it holds.
        if bookmark_id.is_none()
            && self.show.as_ref().is_some_and(|run| {
                &run.show_id == show_id && run.rehearse == rehearse && run.runner.held()
            })
        {
            self.show_step(wake, |runner, plan, now| runner.unpause(plan, now));
            return Ok(());
        }
        let info = self
            .graph
            .show(show_id)
            .ok_or_else(|| ProtocolError::NotFound {
                entity: EntityKind::Show,
                id: show_id.to_string(),
            })?
            .clone();
        let plan = plan(&info, &self.graph);
        let bookmark =
            match bookmark_id {
                None => None,
                Some(id) => Some(plan.bookmarks.iter().position(|b| b.id == id).ok_or_else(
                    || {
                        ProtocolError::invalid_argument(
                            "bookmark_id",
                            "must name one of the show's bookmarks",
                        )
                    },
                )?),
            };
        if self.show.is_some() {
            self.show_stop(ShowChange::Stopped, wake);
        }
        let before = self.studio.program().cloned();
        // Every overlay's item, made ahead and in track order (bottom track first), so a
        // clip never waits on a batch and the tracks stack as the show lays them out.
        let scenes: Vec<SceneId> = info
            .overlays
            .iter()
            .flat_map(|track| track.clips.iter().map(|clip| clip.scene_id.clone()))
            .collect();
        for scene in scenes.into_iter().filter(|_| !rehearse) {
            self.overlay_item(&scene, wake);
        }
        let now = self.show_now();
        let mut runner = Runner::new();
        let steps = match bookmark {
            Some(i) => runner.start_at_bookmark(&plan, i, now),
            None => runner.start(&plan, 0, Landing::PlayOn, now),
        };
        self.show = Some(Run {
            show_id: show_id.clone(),
            runner,
            by: (client_id.clone(), request_id.clone()),
            plan: plan.clone(),
            rehearse,
        });
        self.emit_show(ShowChange::Started, None, None, wake);
        self.run_show_steps(&plan, steps, wake);
        // A show that starts on the scene already on program starts its timers again, as
        // the cut to it would have. A rehearsal leaves program alone.
        if let Some(program) = before.filter(|p| !rehearse && self.studio.program() == Some(p)) {
            self.restart_timers(&program);
        }
        self.show_settle(wake);
        Ok(())
    }

    /// Stops the running show, if any: the sequences it started stop and its overlays
    /// go, program keeps its scene. Emits `show.changed` with `change`.
    pub(super) fn show_stop(&mut self, change: ShowChange, wake: &mut Vec<Waker>) {
        // A deleted show has no plan in the collection any more: stop it by the plan it
        // ran, so its overlays and sequences still go.
        let Some(plan) = self
            .show_plan()
            .or_else(|| self.show.as_ref().map(|run| run.plan.clone()))
        else {
            return;
        };
        let now = self.show_now();
        let steps = match self.show.as_mut() {
            Some(run) => run.runner.stop(&plan, now),
            None => return,
        };
        self.run_show_steps(&plan, steps, wake);
        if let Some(run) = self.show.take() {
            self.emit_stopped(&run, change, wake);
        }
        let _ = self.set_upcoming(None);
        // The faders its audio tracks held go back, once the clips it had up fade down.
        self.show_audio_tick(wake);
        self.start_ticker();
    }

    fn emit_stopped(&mut self, run: &Run, change: ShowChange, wake: &mut Vec<Waker>) {
        let at_ms = run.runner.position_ms(self.show_now());
        self.subscribers.emit(
            &Event::ShowChanged {
                show_id: run.show_id.clone(),
                change,
                running: false,
                at_ms,
                bookmark_id: None,
                loop_id: None,
            },
            wake,
        );
    }

    /// Runs `call` on the running show's runner, then its effects, and sets the ticker.
    /// Does nothing with no show running.
    fn show_step(
        &mut self,
        wake: &mut Vec<Waker>,
        call: impl FnOnce(&mut Runner<TimelineId>, &Plan<Keys>, i64) -> Vec<Step<Keys>>,
    ) {
        let Some(plan) = self.show_plan() else {
            return;
        };
        let now = self.show_now();
        let steps = match self.show.as_mut() {
            Some(run) => call(&mut run.runner, &plan, now),
            None => return,
        };
        self.run_show_steps(&plan, steps, wake);
        self.show_settle(wake);
    }

    /// Restarts every `timer` source `scene` draws (its countdowns among them), at the
    /// action's time (`LiveSources::restart`).
    fn restart_timers(&mut self, scene: &SceneId) {
        let timers = sources_of_kind(self.graph.state(), scene, "timer");
        let at = self.action_now();
        for source in timers {
            self.live.restart(&source, at);
        }
    }

    /// After a show call: runs what fell due, ticks the timelines (a sequence the show
    /// started ran as of its step's time, which skips its own tick), and wakes the live
    /// ticker so it plans from the show's new next point.
    fn show_settle(&mut self, wake: &mut Vec<Waker>) {
        self.show_tick(wake);
        if self.cue_at.is_none() {
            self.timeline_tick(wake);
        }
        self.start_ticker();
    }

    /// Advances the running show to now and runs what fell due. Returns when it next
    /// needs a tick, on the animation clock.
    pub(super) fn show_tick(&mut self, wake: &mut Vec<Waker>) -> Option<jstream_media::MediaTime> {
        let plan = self.show_plan()?;
        let now = crate::timelines::ns(self.live.now());
        let steps = self.show.as_mut()?.runner.tick(&plan, now);
        self.run_show_steps(&plan, steps, wake);
        self.show_upcoming(&plan);
        let run = self.show.as_ref()?;
        if matches!(run.runner.status(), Status::Ended | Status::Stopped) {
            return None;
        }
        run.runner.next_due(&plan).map(crate::timelines::media_time)
    }

    /// Names the scene of the program clip after the one under the play head as the
    /// upcoming scene, kept warm with its media held at the first frame, so the cut to
    /// it starts nothing (`State::set_upcoming`). None while no show
    /// runs, after the last clip, or in a rehearsal.
    fn show_upcoming(&mut self, plan: &Plan<Keys>) {
        let now = self.show_now();
        let next = self.show.as_ref().and_then(|run| {
            if run.rehearse || matches!(run.runner.status(), Status::Ended | Status::Stopped) {
                return None;
            }
            let at = run.runner.position_ms(now);
            let clip_at = |t: u32| {
                (0..plan.program.len())
                    .find(|&i| t < plan.program_start(i + 1))
                    .unwrap_or(plan.program.len())
            };
            let current = clip_at(at);
            // At a loop's last clip, the wrap runs to the clip at the loop's start.
            let wraps = run.runner.looping().and_then(|(region, _)| {
                let region = plan.loops.get(region)?;
                let ends_in_clip = region.to_ms <= plan.program_start(current + 1);
                (!run.runner.leaving() && ends_in_clip).then(|| clip_at(region.from_ms))
            });
            plan.program
                .get(wraps.unwrap_or(current + 1))
                .map(|clip| clip.scene.clone())
        });
        let next = next.filter(|scene| self.graph.state().scene(scene).is_some());
        if self.studio.upcoming() != next.as_ref() {
            let _ = self.set_upcoming(next.as_ref());
        }
    }

    /// Whether the running show needs the live ticker.
    pub(super) fn show_ticking(&self) -> bool {
        self.show.as_ref().is_some_and(|run| {
            matches!(run.runner.status(), Status::Playing | Status::Paused { .. })
        })
    }

    /// A scene went on program by hand while a show runs: the show goes off script.
    pub(super) fn show_hand_switch(&mut self, wake: &mut Vec<Waker>) {
        if self.show_switching {
            return;
        }
        let now = self.show_now();
        let Some(run) = self.show.as_mut() else {
            return;
        };
        // A rehearsal runs on preview, so what goes on program doesn't concern it.
        if run.rehearse || !matches!(run.runner.status(), Status::Playing | Status::Paused { .. }) {
            return;
        }
        run.runner.off_script(now);
        self.emit_show(ShowChange::OffScript, None, None, wake);
    }

    /// Runs the runner's steps, each as of its own time on the animation clock.
    fn run_show_steps(&mut self, plan: &Plan<Keys>, steps: Vec<Step<Keys>>, wake: &mut Vec<Waker>) {
        let Some(by) = self.show.as_ref().map(|run| run.by.clone()) else {
            return;
        };
        for step in steps {
            let outer = self
                .cue_at
                .replace(crate::timelines::media_time(step.at_ns));
            self.run_show_effect(plan, step.effect, &by, wake);
            self.cue_at = outer;
        }
    }

    fn run_show_effect(
        &mut self,
        plan: &Plan<Keys>,
        effect: Effect<Keys>,
        by: &(ClientId, RequestId),
        wake: &mut Vec<Waker>,
    ) {
        let (client_id, request_id) = (&by.0, &by.1);
        if self.show.as_ref().is_some_and(|run| run.rehearse) {
            self.rehearse_effect(plan, effect, by, wake);
            return;
        }
        // A clip naming something the collection no longer holds does nothing.
        match effect {
            Effect::Program {
                scene,
                transition,
                offset_ms,
                ..
            } => {
                self.show_switching = true;
                let _ = self.switch(
                    client_id,
                    request_id,
                    scene.clone(),
                    transition.as_ref(),
                    Vec::new(),
                    wake,
                );
                self.show_switching = false;
                // A jump into a timed clip seeks its media to that spot (decision 9).
                if offset_ms > 0 {
                    self.seek_media(&scene, offset_ms);
                }
            }
            Effect::Seek {
                scene, offset_ms, ..
            } => self.seek_media(&scene, offset_ms),
            Effect::Keyframe {
                keyframe, preset, ..
            } => {
                let Some(program) = self.studio.program().cloned() else {
                    return;
                };
                let state = self.graph.state();
                if state.scene(&program).is_none() {
                    return;
                }
                let family = state.family_of(&program).clone();
                let target = keyframe.clone().unwrap_or_else(|| family.clone());
                let ours = state
                    .scene(&target)
                    .is_some_and(|_| *state.family_of(&target) == family);
                if ours {
                    // A keyframe of the scene on program: program itself moves to it, as a
                    // switch within the family (a placed keyframe only changes how other
                    // scenes draw it).
                    if target != program {
                        self.show_switching = true;
                        let _ = self.switch(
                            client_id,
                            request_id,
                            target,
                            preset.as_ref(),
                            Vec::new(),
                            wake,
                        );
                        self.show_switching = false;
                    }
                } else {
                    let _ =
                        self.set_keyframe(client_id, request_id, program, keyframe, preset, wake);
                }
            }
            Effect::OverlayOn {
                scene,
                fade_ms,
                offset_ms,
                ..
            } => {
                if let Some(item_id) = self.overlay_item(&scene, wake) {
                    self.set_overlay_shown(&item_id, true, fade_ms, wake);
                }
                if offset_ms > 0 {
                    self.seek_media(&scene, offset_ms);
                }
            }
            Effect::OverlayOff { scene, fade_ms, .. } => {
                if let Some(item_id) = self.find_overlay_item(&scene) {
                    self.set_overlay_shown(&item_id, false, fade_ms, wake);
                }
            }
            Effect::AudioOn {
                source, offset_ms, ..
            } => self.show_audio_on(&source, offset_ms, wake),
            Effect::AudioOff {
                source, fade_ms, ..
            } => self.show_audio_off(&source, fade_ms, wake),
            Effect::SequencePlay {
                timeline,
                offset_ms,
                ..
            } => {
                let from = (offset_ms > 0).then_some(offset_ms);
                let _ = self.timeline_play(client_id, request_id, &timeline, from, wake);
            }
            Effect::SequenceStop { timeline, .. } => {
                let _ = self.timeline_stop(&timeline, wake);
            }
            Effect::Action { action, .. } => {
                // A cue that drives a show would re-enter the runner; a show's own cues
                // never do.
                if let Some(action) = action.0
                    && !action.name().starts_with("show.")
                {
                    let _ = self.action(client_id, request_id, action, wake);
                }
            }
            Effect::Paused { .. }
            | Effect::Resumed { .. }
            | Effect::Jumped { .. }
            | Effect::Looped { .. }
            | Effect::Ended => self.run_show_report(plan, effect, wake),
        }
    }

    /// Emits what a pause, resume, jump, loop or end of the running show reports
    /// (`show.changed`).
    fn run_show_report(&mut self, plan: &Plan<Keys>, effect: Effect<Keys>, wake: &mut Vec<Waker>) {
        match effect {
            Effect::Paused { bookmark, .. } => {
                let id = bookmark
                    .and_then(|b| plan.bookmarks.get(b))
                    .map(|b| b.id.clone());
                self.emit_show(ShowChange::Paused, id, None, wake);
            }
            Effect::Resumed { .. } => self.emit_show(ShowChange::Continued, None, None, wake),
            Effect::Jumped { to_ms, .. } => {
                let id = plan
                    .bookmarks
                    .iter()
                    .find(|b| b.at_ms == to_ms)
                    .map(|b| b.id.clone());
                self.emit_show(ShowChange::Jumped, id, None, wake);
            }
            Effect::Looped { region, .. } => {
                let id = plan.loops.get(region).map(|l| l.id.clone());
                self.emit_show(ShowChange::Looped, None, id, wake);
            }
            Effect::Ended => self.emit_show(ShowChange::Ended, None, None, wake),
            _ => {}
        }
    }

    /// Runs one effect of a rehearsal: a program clip, or a
    /// keyframe of the scene on preview, goes to preview; the show's own reports go out
    /// as when it runs; everything else (overlays, sequences, cues and media seeks,
    /// which would reach program, the channels or the mixer) is left out.
    fn rehearse_effect(
        &mut self,
        plan: &Plan<Keys>,
        effect: Effect<Keys>,
        by: &(ClientId, RequestId),
        wake: &mut Vec<Waker>,
    ) {
        let (client_id, request_id) = (&by.0, &by.1);
        match effect {
            Effect::Program { scene, .. } => {
                self.rehearse_preview(client_id, request_id, &scene, wake)
            }
            Effect::Keyframe { keyframe, .. } => {
                let state = self.graph.state();
                let Some(preview) = self
                    .studio
                    .preview()
                    .filter(|scene| state.scene(scene).is_some())
                    .cloned()
                else {
                    return;
                };
                let family = state.family_of(&preview).clone();
                let target = keyframe.unwrap_or_else(|| family.clone());
                if state
                    .scene(&target)
                    .is_some_and(|_| *state.family_of(&target) == family)
                {
                    self.rehearse_preview(client_id, request_id, &target, wake);
                }
            }
            Effect::Paused { .. }
            | Effect::Resumed { .. }
            | Effect::Jumped { .. }
            | Effect::Looped { .. }
            | Effect::Ended => self.run_show_report(plan, effect, wake),
            Effect::Seek { .. }
            | Effect::OverlayOn { .. }
            | Effect::AudioOn { .. }
            | Effect::AudioOff { .. }
            | Effect::OverlayOff { .. }
            | Effect::SequencePlay { .. }
            | Effect::SequenceStop { .. }
            | Effect::Action { .. } => {}
        }
    }

    /// Puts `scene` on preview for a rehearsal, as `studio.set_preview` would.
    fn rehearse_preview(
        &mut self,
        client_id: &ClientId,
        request_id: &RequestId,
        scene: &SceneId,
        wake: &mut Vec<Waker>,
    ) {
        if matches!(self.studio.set_preview(self.graph.state(), scene), Ok(true)) {
            self.publish_warm();
            self.emit_studio(client_id, request_id, None, wake);
            self.feed_pages();
        }
    }

    /// Seeks every `media` source `scene` draws to `offset_ms` into it, as of the
    /// effect's time (`source.seek`).
    fn seek_media(&mut self, scene: &SceneId, offset_ms: u32) {
        let to =
            jstream_media::MediaTime::new(i64::from(offset_ms), jstream_media::Timebase::MILLIS);
        let at = self.action_now();
        for source in media_sources(self.graph.state(), scene) {
            self.live.seek(&source, at, to);
        }
    }

    /// The item in the show scene that draws `scene` as an overlay, if there is one: a
    /// nested-scene item whose `scene` source shows it.
    fn find_overlay_item(&self, scene: &SceneId) -> Option<ItemId> {
        let state = self.graph.state();
        let show = state.scene(state.show_scene()?)?;
        show.items()
            .iter()
            .filter(|item| !Self::is_audio_item(item.id()))
            .find(|item| {
                state.source(item.source_id()).is_some_and(|source| {
                    matches!(source.kind(), SourceKind::Scene { scene_id } if scene_id == scene)
                })
            })
            .map(|item| item.id().clone())
    }

    /// The item in the show scene that draws `scene` as an overlay,
    /// made if there is none: the engine makes the show scene the first time it
    /// needs it, then a `scene` source for `scene` and a hidden item placing it, as one
    /// batch of its own (`engine` in the history, never an undo step). `None` for a
    /// scene the collection doesn't hold, or one that can't be nested in the show scene.
    fn overlay_item(&mut self, scene: &SceneId, wake: &mut Vec<Waker>) -> Option<ItemId> {
        if let Some(item) = self.find_overlay_item(scene) {
            return Some(item);
        }
        let state = self.graph.state();
        state.scene(scene)?;
        let free = |prefix: &str, taken: &dyn Fn(&str) -> bool| {
            (1u32..)
                .map(|n| format!("{prefix}-{n}"))
                .find(|id| !taken(id))
                .unwrap_or_default()
        };
        let mut edits = Vec::new();
        let show_scene = self.show_scene_for_items(&mut edits);
        let source_id = state
            .sources()
            .find(|source| {
                matches!(source.kind(), SourceKind::Scene { scene_id } if scene_id == scene)
            })
            .map(|source| source.id().clone());
        let source_id = match source_id {
            Some(id) => id,
            None => {
                let id = SourceId::new(free("show-overlay", &|id| {
                    state.source(&SourceId::new(id)).is_some()
                }));
                edits.push(Edit::SourceCreate {
                    source_id: id.clone(),
                    name: format!("Overlay: {}", state.scene(scene).map_or("", |s| s.name())),
                    kind: SourceKind::Scene {
                        scene_id: scene.clone(),
                    },
                    settings: Settings::default(),
                    duplicated_from: None,
                });
                id
            }
        };
        let item_id = ItemId::new(free("show-overlay", &|id| {
            state.item(&ItemId::new(id)).is_some()
        }));
        edits.push(Edit::ItemAdd {
            scene_id: show_scene.clone(),
            item_id: item_id.clone(),
            source_id,
            transform: None,
            geometry: None,
            opacity: None,
            blend: None,
        });
        edits.push(Edit::ItemSetVisible {
            item_id: item_id.clone(),
            scene_id: None,
            visible: false,
        });
        self.apply_show_scene_edits(show_scene, &edits, wake)
            .then_some(item_id)
    }

    /// The show scene's ID, adding the edit that makes it to `edits` if there is none
    /// yet: the engine makes it the first time it needs it.
    pub(super) fn show_scene_for_items(&self, edits: &mut Vec<Edit>) -> SceneId {
        let state = self.graph.state();
        if let Some(id) = state.show_scene() {
            return id.clone();
        }
        let id = SceneId::new(
            (1u32..)
                .map(|n| format!("show-scene-{n}"))
                .find(|id| state.scene(&SceneId::new(id)).is_none())
                .unwrap_or_default(),
        );
        edits.push(Edit::SceneCreate {
            scene_id: id.clone(),
            name: "Show overlays".into(),
            role: None,
        });
        id
    }

    /// Applies `edits` to the show scene and its items as one batch of the engine's own
    /// (`engine` in the history, never an undo step), marking `show_scene` as the show
    /// scene if they made it. Returns whether they applied and the show scene is
    /// marked; edits that applied are logged and announced even when marking fails.
    pub(super) fn apply_show_scene_edits(
        &mut self,
        show_scene: SceneId,
        edits: &[Edit],
        wake: &mut Vec<Waker>,
    ) -> bool {
        let running = self.outputs.running();
        let applied = match self.graph.apply_with_running(edits, None, &running) {
            Ok(applied) => applied,
            Err(error) => {
                tracing::debug!(code = error.code(), "the show scene could not be set up");
                return false;
            }
        };
        let made_scene = self.graph.state().show_scene().is_none();
        // The edits applied either way, so they are logged and announced either way.
        let marked = !made_scene || self.graph.set_show_scene(Some(show_scene));
        self.history.record_engine(applied.rev, applied.touched);
        let engine = ClientId::new(crate::history::ENGINE_CLIENT);
        self.changed(
            &engine,
            &RequestId::new("show"),
            edits,
            applied.rev,
            None,
            wake,
        );
        self.save_pending = true;
        marked
    }

    /// The scenes up as overlays now, bottom first, as `studio.get` reports them.
    pub(super) fn overlay_report(&self) -> Vec<SceneId> {
        let state = self.graph.state();
        let Some(show_id) = state.show_scene() else {
            return Vec::new();
        };
        let Some(show) = state.scene(show_id) else {
            return Vec::new();
        };
        show.items()
            .iter()
            .filter(|item| state.visible_in(item.id(), Some(show_id)) == Some(true))
            .filter_map(|item| match state.source(item.source_id())?.kind() {
                SourceKind::Scene { scene_id } => Some(scene_id.clone()),
                _ => None,
            })
            .collect()
    }

    /// `overlay.show`, `overlay.hide` and `overlay.toggle` (`visible` `None`): puts
    /// `scene_id` over program, or takes it down, through its item's own show or hide
    /// transition, with or without a show running. Fails with `not_found` for a scene
    /// the collection doesn't hold, and `invalid_argument` for the show scene itself or
    /// one that can't be nested.
    fn overlay_action(
        &mut self,
        scene_id: &SceneId,
        visible: Option<bool>,
        wake: &mut Vec<Waker>,
    ) -> Result<(), ProtocolError> {
        if self.graph.state().scene(scene_id).is_none() {
            return Err(ProtocolError::NotFound {
                entity: EntityKind::Scene,
                id: scene_id.to_string(),
            });
        }
        let item_id = match visible {
            // Hiding an overlay that was never made changes nothing.
            Some(false) => match self.find_overlay_item(scene_id) {
                Some(item) => item,
                None => return Ok(()),
            },
            _ => self.overlay_item(scene_id, wake).ok_or_else(|| {
                ProtocolError::invalid_argument(
                    "scene_id",
                    "can't be drawn as an overlay: the show scene, or a scene that would contain it",
                )
            })?,
        };
        let visible = visible.unwrap_or_else(|| {
            let state = self.graph.state();
            state.visible_in(&item_id, state.show_scene()) != Some(true)
        });
        self.set_show_scene_item_shown(&item_id, visible, None, wake)
    }

    /// Shows or hides an overlay's item of the show scene, over program. A clip's fade of
    /// 0 uses the overlay's own show or hide transition; any other length is a plain fade
    /// of that many milliseconds.
    fn set_overlay_shown(
        &mut self,
        item_id: &ItemId,
        visible: bool,
        fade_ms: u32,
        wake: &mut Vec<Waker>,
    ) {
        let fade = (fade_ms > 0).then_some(fade_ms);
        let _ = self.set_show_scene_item_shown(item_id, visible, fade, wake);
    }

    /// Emits `show.changed` for the running show.
    fn emit_show(
        &mut self,
        change: ShowChange,
        bookmark_id: Option<String>,
        loop_id: Option<String>,
        wake: &mut Vec<Waker>,
    ) {
        let now = self.show_now();
        let Some(run) = self.show.as_ref() else {
            return;
        };
        let event = Event::ShowChanged {
            show_id: run.show_id.clone(),
            change,
            running: !matches!(run.runner.status(), Status::Ended | Status::Stopped),
            at_ms: run.runner.position_ms(now),
            bookmark_id,
            loop_id,
        };
        self.subscribers.emit(&event, wake);
    }

    /// The running show, as `studio.get` reports it.
    pub(super) fn show_report(&self) -> Option<Box<RunningShow>> {
        let run = self.show.as_ref()?;
        let plan = self.show_plan()?;
        let now = crate::timelines::ns(self.live.now());
        let at_ms = run.runner.position_ms(now);
        let waited = |since_ns: i64| {
            u32::try_from(now.saturating_sub(since_ns).max(0) / 1_000_000).unwrap_or(u32::MAX)
        };
        let (state, bookmark_id, waited_ms) = match run.runner.status() {
            Status::Playing => (ShowState::Playing, None, None),
            Status::Paused { bookmark, since_ns } => (
                ShowState::Paused,
                bookmark
                    .and_then(|b| plan.bookmarks.get(b))
                    .map(|b| b.id.clone()),
                Some(waited(since_ns)),
            ),
            Status::OffScript { since_ns } => (ShowState::OffScript, None, Some(waited(since_ns))),
            Status::Ended | Status::Stopped => return None,
        };
        let off_script = (state == ShowState::OffScript)
            .then(|| self.studio.program().cloned())
            .flatten();
        let (loop_id, pass) = run
            .runner
            .looping()
            .and_then(|(region, pass)| {
                let l = plan.loops.get(region)?;
                Some((
                    Some(l.id.clone()),
                    Some(u32::try_from(pass).unwrap_or(u32::MAX)),
                ))
            })
            .unwrap_or((None, None));
        Some(Box::new(RunningShow {
            show_id: run.show_id.clone(),
            at_ms,
            state,
            bookmark_id,
            waited_ms,
            off_script,
            loop_id,
            pass,
            armed_ms: run.runner.armed_ms(),
            rehearse: run.rehearse,
        }))
    }

    /// After a batch, undo or redo: a running show whose show was deleted stops.
    pub(super) fn reconcile_show(&mut self, wake: &mut Vec<Waker>) {
        let gone = self
            .show
            .as_ref()
            .is_some_and(|run| self.graph.show(&run.show_id).is_none());
        if gone {
            self.show_stop(ShowChange::Stopped, wake);
            return;
        }
        // An edit of the running show: carry what it has up over to the new plan.
        let Some(new) = self.show_plan() else {
            return;
        };
        let now = self.show_now();
        let steps = match self.show.as_mut() {
            Some(run) if run.plan != new => {
                let old = std::mem::replace(&mut run.plan, new.clone());
                run.runner.replan(&old, &new, now)
            }
            _ => return,
        };
        self.run_show_steps(&new, steps, wake);
        self.show_settle(wake);
    }
}

#[cfg(test)]
impl super::Engine {
    /// The show scene, if the engine has made one.
    pub(crate) fn show_scene_id(&self) -> Option<SceneId> {
        crate::lock(&self.shared.state)
            .graph
            .state()
            .show_scene()
            .cloned()
    }
}
