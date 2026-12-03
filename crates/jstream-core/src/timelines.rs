//! The timelines playing:
//! studio state, like the program scene, which
//! `timeline.play`, `timeline.stop` and `timeline.seek` change and `studio.get` reports.
//!
//! A timeline's cues fire on the animation clock: the media clock the sources and the
//! render thread draw on, in nanoseconds here. Each playing timeline
//! keeps when it started, so a cue's time is fixed then, and how far its cues have been
//! fired, so each fires once a pass however the ticks fall. The schedule itself is
//! `jstream-anim`'s [`Timeline::due`]; the engine runs what it gives.
//!
//! # Timelines
//!
//! The engine plays timelines as studio state beside the program scene (`timelines.rs`):
//! `Timelines` keeps, for each one playing, when its pass 0 started on the animation clock
//! (the media clock the sources and the render thread draw on, in nanoseconds), how far its
//! cues have fired, its pass, and the client and request that started it. Nothing of it is
//! saved or undone. A timeline's labels are collection state the graph checks and saves;
//! playing ignores them. The tests show a label gathering two keyframe scenes, their
//! hotkeys and a timeline in one `label.members`, and their preset changed in one batch
//! that one undo takes back.
//! - **Schedule:** a stored `TimelineInfo` becomes `jstream-anim`'s `Timeline`
//!   (`schedule`), whose `due` gives each cue's exact fire time in a window, `seek` the
//!   state cues a seek runs, and `position` where it is. `Timelines::advance` takes the
//!   cues due up to now, marks them fired (a half-open window, so each fires once a pass)
//!   and reports a new pass (`looped`) or the end of a `once` timeline (`ended`, which
//!   stops it); `next_due` is the next cue or pass boundary.
//! - **Ticks:** the live ticker (`live_tick`, which also sends coalesced `live.changed`
//!   events) runs the running show's tick (Shows), then `timeline_tick`, so a sequence the
//!   show started is ticked with the others, then waits until the next timeline or show
//!   point is due, as well as until its gestures are. A tick runs every playing timeline's
//!   due cues in time order across timelines, in up to `MAX_ROUNDS` (16) rounds: a cue that
//!   plays a timeline starts it at the cue's time, so that timeline's first cues are due in
//!   the next round. A round sends each loop or end in time order with its cues, once the
//!   cues due at or before that pass boundary (`boundary`) have run, and drops it when one
//!   of them stopped that run or started the timeline again (`send_timeline_step`): a
//!   stopped timeline sends no `looped`, and a run restarted before its end sends no
//!   `ended` after the new run's `started`. A round collects every timeline's due fires
//!   before it runs them, and skips a fire when an earlier cue in that round stopped its
//!   timeline or started it again (`started_ns`); a timeline that only reached its own end
//!   still runs the cues that were due before the end. When all 16 rounds ran with cues due
//!   (timelines that start each other, or one that plays itself, at 0), the next tick waits
//!   at least `CAPPED_WAIT_NS` (a frame at 60 fps), so such a cycle fires at most 16 cues a
//!   frame instead of spinning the ticker. `timeline.play` and `timeline.seek` from a
//!   client run a tick before they return and start the ticker while a timeline plays
//!   (`start_ticker`), or, if it is already waiting, wake it to plan again: it waits on
//!   `Shared::ticker`, a condvar of the collection lock, and goes on waiting only while
//!   `ticker_rev`, which `start_ticker` counts up, is the count it planned with, so a
//!   timeline started while it waits for a later cue is not held back. It holds the engine
//!   at most `TICKER_HOLD` (250 ms) a wait, so a dropped engine is not kept for a far cue.
//!   So do `clock.hold`, `clock.step` and `clock.release`: the ticker waits in real time,
//!   so on a held clock a cue a step passed fires in that step's call, before the next
//!   snapshot.
//! - **A cue** runs through `State::action`, as the call would (with no audit or activity
//!   entry of its own, and nothing logged), credited to the client and request that started
//!   the timeline, with `cue_at` set to its exact time: `action_now` gives that time to
//!   `scene.switch`, `item.show`/`hide`/`toggle`, `item.trigger_motion` and
//!   `source.restart`, so the transition, appear effect, fire or file it starts begins at
//!   the cue's time, however late the tick. Its result is `timeline.cue_fired`'s `error`.
//! - **Seek:** `timeline.seek` validates `at_ms` (within a `once` timeline's length, before
//!   a loop's jump back), starts the clock `at_ms` earlier, and runs at once the state cues
//!   before `at_ms` that `Timeline::seek` keeps.
//! - **Removal:** after every batch, undo or redo, `changed` stops each timeline the
//!   collection no longer holds (`reconcile_timelines`), with `timeline.changed` `removed`.
//! - **Lanes**: when a timeline plays or is sought, `ChannelDriver::lanes_start` gives each
//!   of its lanes that is on its channel, from the channel's value then (a seek keeps the
//!   value this timeline's lane already started from, so scrubbing never jumps); each
//!   `jstream-values` tick moves every playing timeline's lanes to its position on the
//!   animation clock (`lanes_at`) before the channels tick, and an end sets each lane's
//!   last point. The values thread ticks every 16.7 ms while a lane drives a channel, and
//!   while a channel's value or a binding's setting is still moving. See *Channels* in
//!   Contents: motion.
//! - **Triggers and waits** (`sequences.rs`): `Sequences` keeps the timelines waiting on a
//!   `delay_ms`, which the values tick plays when due, credited to the engine, and the
//!   state of each `starts` and `stops` trigger. After the channels and value bindings each
//!   tick, `check` compares the program scene, the keyframe each scene is drawn through (a
//!   placement's, or a keyframe scene on program), each channel's value and switch, and the
//!   timeline events `timeline_play` and `send_timeline_step` noted (`starts`, `ends`,
//!   `loops`), and plays (at once, or after the trigger's delay) or stops each timeline
//!   whose trigger fired. The first check after the engine starts or a collection opens
//!   (`restart`) only looks, and a channel trigger's first check notes which side of its
//!   level the channel is on, so a rise fires only from a side a check saw. A channel
//!   trigger crosses back only past a 0.02 dead band and fires at most once every 50 ms; an
//!   edge that limit holds back fires once it is over, if the channel is still on that
//!   side. The values thread runs while any timeline has a trigger or a wait.
//!   `src/tests/sequences.rs` checks a lane gliding down from where its channel was, never
//!   rising and passing through several values, and holding its end, driven by the sequence
//!   (on a fake media clock stepped 50 ms at a time, so a slow runner still samples the
//!   glide's middle); a channel rising (from a value a tick saw) playing a timeline after
//!   its delay, listed in `waiting` meanwhile, falling stopping it, and a stop cancelling a
//!   delayed play; and a seek to 0 returning a lane to the value it started from.
//! - **`source.restart`** calls `LiveSources::restart` at `action_now` (the cue's time
//!   while a cue runs, otherwise the clock's now), which restarts the source's running
//!   instance (`Source::restart`): a `browser` page reloads, a `media` file seeks to 0 and
//!   an effect pack's stand-in starts its program again. A `timer`
//!   (`Source::counts_from_zero`) is started again by moving its time zero instead
//!   (`Entry::rezero`). A source with no running instance has nothing to restart.
//! - **`source.seek`** (not a cue, so `action_now` is the clock's now) is `not_found` for a
//!   source the collection doesn't hold, and otherwise calls `LiveSources::seek`, which
//!   plays the running instance on from the point (`Source::seek`: a `media` file restarts
//!   its timeline there; a kind with nothing to seek restarts; a `timer`'s time zero moves
//!   to `at_ms` before now, so it counts on from there) and marks it sought. A sought
//!   source isn't started again by the next plan that shows it (`Source::show`), nor cued
//!   at its start meanwhile, so a switch to its scene and the seek may come in either
//!   order. Its length, when it has one (`Source::duration`), is reported beside its size
//!   (`source.sizes`' `duration_ms`, `Engine::sync_sizes`).

use std::collections::BTreeMap;

use jstream_anim::{Cue, CueAction, Fire, Looping, Timeline};
use jstream_media::{MediaTime, Rounding, Timebase};
use jstream_protocol::{
    Action, ClientId, PlayingTimeline, RequestId, SceneId, TimelineId, TimelineInfo, TimelineLoop,
};

/// The most rounds of cues one tick runs. A cue that plays a timeline starts it at the
/// cue's own time, so its first cues are due in the same tick and run in the next round;
/// timelines that start each other at 0 would never stop, so a tick stops after this
/// many rounds and the rest wait for the next tick, at least [`CAPPED_WAIT_NS`] later.
pub(crate) const MAX_ROUNDS: usize = 16;

/// How long the next tick waits, at least, after a tick ran all [`MAX_ROUNDS`] rounds
/// with cues still due: one frame at 60 fps. A timeline that plays itself at 0 restarts
/// at that cue's time, so its cue is due again at once; this bounds it to
/// `MAX_ROUNDS` cues a frame instead of a busy loop.
pub(crate) const CAPPED_WAIT_NS: i64 = 16_666_667;

const NS_PER_MS: i64 = 1_000_000;

/// A cue's action, for the schedule: what a seek keeps the last of
/// ([`Action::cue_state`]).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct CueAct(pub(crate) Option<Action>);

impl CueAction for CueAct {
    type Key = String;
    fn state_key(&self) -> Option<String> {
        self.0.as_ref().and_then(Action::cue_state)
    }
}

/// A protocol timeline as `jstream-anim` schedules it.
pub(crate) fn schedule(info: &TimelineInfo) -> Timeline<CueAct> {
    Timeline {
        duration_ms: info.duration_ms,
        looping: match info.looping {
            TimelineLoop::Once => Looping::Once,
            TimelineLoop::Loop => Looping::Loop,
            TimelineLoop::Range { from_ms, to_ms } => Looping::Range { from_ms, to_ms },
        },
        cues: info
            .cues
            .iter()
            .map(|cue| Cue {
                at_ms: cue.at_ms,
                action: CueAct(cue.action()),
            })
            .collect(),
    }
}

/// A time on the media clock in nanoseconds.
pub(crate) fn ns(time: MediaTime) -> i64 {
    time.rescale(Timebase::NANOS, Rounding::Down)
        .map(MediaTime::ticks)
        .unwrap_or(i64::MAX)
}

/// A time in nanoseconds on the media clock.
pub(crate) fn media_time(ns: i64) -> MediaTime {
    MediaTime::new(ns, Timebase::NANOS)
}

/// One timeline playing.
#[derive(Clone, Debug)]
pub(crate) struct Playing {
    /// The scene that holds it.
    pub(crate) scene_id: SceneId,
    /// When its pass 0 started, on the animation clock, in nanoseconds. A seek to `t`
    /// starts it `t` earlier.
    pub(crate) started_ns: i64,
    /// Its cues before this time have fired.
    pub(crate) fired_to_ns: i64,
    /// The pass it was last seen on, so a loop reports each new pass once.
    pub(crate) pass: u64,
    /// The client whose call started it, which its cues' actions are credited to.
    pub(crate) client_id: ClientId,
    /// That call's request ID.
    pub(crate) request_id: RequestId,
}

/// What one tick found for a timeline besides its cues.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Step {
    /// It went on to pass `pass`, at `position_ms` into it.
    Looped { pass: u64, position_ms: u32 },
    /// It reached its end, after its last cue: a `once` timeline has only pass 0.
    Ended { position_ms: u32 },
}

/// The timelines playing, by ID.
#[derive(Debug, Default)]
pub(crate) struct Timelines {
    playing: BTreeMap<TimelineId, Playing>,
}

impl Timelines {
    /// Starts `id` from `from_ms` at `now_ns`, replacing any play of it: its cues from
    /// `from_ms` on fire from the next tick.
    pub(crate) fn play(
        &mut self,
        id: &TimelineId,
        scene_id: SceneId,
        from_ms: u32,
        now_ns: i64,
        client_id: ClientId,
        request_id: RequestId,
    ) {
        self.playing.insert(
            id.clone(),
            Playing {
                scene_id,
                started_ns: now_ns.saturating_sub(i64::from(from_ms) * NS_PER_MS),
                fired_to_ns: now_ns,
                pass: 0,
                client_id,
                request_id,
            },
        );
    }

    /// Stops `id`, returning how it was playing, or `None` if it wasn't.
    pub(crate) fn stop(&mut self, id: &TimelineId) -> Option<Playing> {
        self.playing.remove(id)
    }

    /// How `id` is playing, if it is.
    pub(crate) fn get(&self, id: &TimelineId) -> Option<&Playing> {
        self.playing.get(id)
    }

    /// The IDs playing.
    pub(crate) fn ids(&self) -> Vec<TimelineId> {
        self.playing.keys().cloned().collect()
    }

    /// Whether any timeline plays.
    pub(crate) fn is_empty(&self) -> bool {
        self.playing.is_empty()
    }

    /// The cues of `id` due up to `now_ns`, in the order they fire, and whether it
    /// looped or ended; marks them fired. Ending stops it. `None` if it isn't playing.
    pub(crate) fn advance(
        &mut self,
        id: &TimelineId,
        timeline: &Timeline<CueAct>,
        now_ns: i64,
    ) -> Option<(Vec<Fire>, Option<Step>)> {
        let playing = self.playing.get_mut(id)?;
        // `due` takes a half-open window, so a cue exactly at `now_ns` fires now.
        let to_ns = now_ns.saturating_add(1);
        let fires = if to_ns > playing.fired_to_ns {
            timeline.due(playing.started_ns, playing.fired_to_ns, to_ns)
        } else {
            Vec::new()
        };
        playing.fired_to_ns = playing.fired_to_ns.max(to_ns);
        let position = timeline.position(playing.started_ns, now_ns);
        let step = if position.ended {
            self.playing.remove(id);
            Some(Step::Ended {
                position_ms: timeline.duration_ms,
            })
        } else if position.pass > playing.pass {
            playing.pass = position.pass;
            Some(Step::Looped {
                pass: position.pass,
                position_ms: millis(position.ms),
            })
        } else {
            None
        };
        Some((fires, step))
    }

    /// When `id` next needs a tick, on the animation clock in nanoseconds: its next cue
    /// or the end of its pass, whichever is first. `None` if it isn't playing.
    pub(crate) fn next_due(&self, id: &TimelineId, timeline: &Timeline<CueAct>) -> Option<i64> {
        let playing = self.playing.get(id)?;
        let boundary = boundary(timeline, playing.started_ns, playing.pass);
        let cue = timeline
            .due(
                playing.started_ns,
                playing.fired_to_ns,
                boundary.saturating_add(1),
            )
            .first()
            .map(|fire| fire.at_ns);
        Some(cue.unwrap_or(boundary).min(boundary))
    }

    /// Each timeline playing and where it is at `now_ns`, ordered by ID. `timeline`
    /// finds each one's schedule; one it doesn't find is left out.
    pub(crate) fn report(
        &self,
        now_ns: i64,
        mut timeline: impl FnMut(&TimelineId) -> Option<Timeline<CueAct>>,
    ) -> Vec<PlayingTimeline> {
        self.playing
            .iter()
            .filter_map(|(id, playing)| {
                let position = timeline(id)?.position(playing.started_ns, now_ns);
                Some(PlayingTimeline {
                    timeline_id: id.clone(),
                    scene_id: playing.scene_id.clone(),
                    position_ms: millis(position.ms),
                    pass: position.pass,
                })
            })
            .collect()
    }
}

/// Milliseconds, as the wire carries a position.
pub(crate) fn millis(ms: f64) -> u32 {
    ms.clamp(0.0, f64::from(u32::MAX)) as u32
}

/// When pass `pass` of a timeline that started at `started_ns` ends: where a `Once`
/// timeline ends, or where a loop jumps back.
pub(crate) fn boundary(timeline: &Timeline<CueAct>, started_ns: i64, pass: u64) -> i64 {
    let ms = |ms: u32| i64::from(ms) * NS_PER_MS;
    let pass = i64::try_from(pass).unwrap_or(i64::MAX);
    let at = match timeline.looping {
        Looping::Once => ms(timeline.duration_ms),
        Looping::Loop => ms(timeline.duration_ms).saturating_mul(pass.saturating_add(1)),
        Looping::Range { from_ms, to_ms } => {
            ms(to_ms).saturating_add(ms(to_ms - from_ms).saturating_mul(pass))
        }
    };
    started_ns.saturating_add(at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_protocol::{ItemId, TimelineCue};

    fn info(duration_ms: u32, looping: TimelineLoop, at: &[u32]) -> TimelineInfo {
        TimelineInfo {
            folder: None,
            lanes: Vec::new(),
            starts: Vec::new(),
            stops: Vec::new(),
            labels: Vec::new(),
            timeline_id: TimelineId::new("t"),
            name: String::new(),
            duration_ms,
            looping,
            cues: at
                .iter()
                .map(|&at_ms| {
                    TimelineCue::new(
                        at_ms,
                        &Action::ItemToggle {
                            item_id: ItemId::new("i"),
                            scene_id: None,
                        },
                    )
                })
                .collect(),
        }
    }

    fn timelines(from_ms: u32, now_ns: i64) -> Timelines {
        let mut timelines = Timelines::default();
        timelines.play(
            &TimelineId::new("t"),
            SceneId::new("s"),
            from_ms,
            now_ns,
            ClientId::new("c"),
            RequestId::new("r"),
        );
        timelines
    }

    const MS: i64 = NS_PER_MS;

    /// A protocol timeline `problem` passes is one `jstream-anim` accepts, so the two
    /// checks agree.
    #[test]
    fn a_timeline_the_protocol_accepts_schedules() {
        let range = TimelineLoop::Range {
            from_ms: 200,
            to_ms: 800,
        };
        for t in [
            info(4000, TimelineLoop::Once, &[0, 1500, 4000]),
            info(1000, TimelineLoop::Loop, &[0, 999]),
            info(1000, range, &[0, 200, 799]),
        ] {
            assert_eq!(t.problem(), None);
            assert_eq!(schedule(&t).check(), Ok(()));
        }
    }

    #[test]
    fn each_cue_fires_once_and_a_once_timeline_ends() {
        let t = schedule(&info(1000, TimelineLoop::Once, &[0, 500, 1000]));
        let id = TimelineId::new("t");
        let mut playing = timelines(0, 10 * MS);
        let (fires, step) = playing.advance(&id, &t, 10 * MS).unwrap_or_default();
        assert_eq!(fires.iter().map(|f| f.cue).collect::<Vec<_>>(), [0]);
        assert_eq!(step, None);
        assert_eq!(playing.next_due(&id, &t), Some(510 * MS));
        let (fires, _) = playing.advance(&id, &t, 400 * MS).unwrap_or_default();
        assert!(fires.is_empty());
        let (fires, step) = playing.advance(&id, &t, 2000 * MS).unwrap_or_default();
        assert_eq!(fires.iter().map(|f| f.cue).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(step, Some(Step::Ended { position_ms: 1000 }));
        assert!(playing.is_empty());
    }

    #[test]
    fn a_loop_reports_each_pass_and_its_next_boundary() {
        let t = schedule(&info(1000, TimelineLoop::Loop, &[250]));
        let id = TimelineId::new("t");
        let mut playing = timelines(0, 0);
        assert_eq!(playing.next_due(&id, &t), Some(250 * MS));
        let _ = playing.advance(&id, &t, 300 * MS);
        assert_eq!(playing.next_due(&id, &t), Some(1000 * MS));
        let (fires, step) = playing.advance(&id, &t, 1300 * MS).unwrap_or_default();
        assert_eq!(
            fires.iter().map(|f| (f.cue, f.pass)).collect::<Vec<_>>(),
            [(0, 1)]
        );
        assert_eq!(
            step,
            Some(Step::Looped {
                pass: 1,
                position_ms: 300
            })
        );
    }

    #[test]
    fn a_seek_starts_the_clock_earlier_and_fires_from_there() {
        let t = schedule(&info(1000, TimelineLoop::Once, &[100, 600]));
        let id = TimelineId::new("t");
        let mut playing = timelines(500, 2000 * MS);
        let report = playing.report(2000 * MS, |_| Some(t.clone()));
        assert_eq!(report[0].position_ms, 500);
        let (fires, _) = playing.advance(&id, &t, 2100 * MS).unwrap_or_default();
        assert_eq!(fires.iter().map(|f| f.cue).collect::<Vec<_>>(), [1]);
    }
}
