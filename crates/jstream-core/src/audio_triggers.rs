//! Audio triggers as the engine runs them: a `binding.set` whose trigger is a level of the
//! sound crossing a level in dBFS runs its action, as a data trigger does
//! (`data_triggers.rs`).
//!
//! The `jstream-values` thread ticks it right after the data triggers. Each trigger reads
//! what it hears through the same audio reader a channel's `audio` input uses, over the
//! scopes the collection's audio readers keep ([`crate::audio::heard_by_motion`] names
//! the trigger's too), with a 10 ms attack and a 250 ms release.
//!
//! - **`rises` and `falls`** fire when their level is crossed, and release (run the
//!   action's [`Action::on_release`]) when it is crossed back.
//! - What it hears when the engine starts following it is where it starts from: it fires
//!   nothing.
//! - A trigger fires at most once every [`MIN_GAP`], so a level that flickers about its
//!   crossing doesn't run the action on every tick. A press held back by the gap runs
//!   once the gap is over if the level is still past its crossing.
//! - A press whose action has a release is held until the level is crossed back, or until
//!   its binding is changed or removed.

use std::collections::BTreeMap;
use std::time::Instant;

use jstream_graph::Graph;
use jstream_protocol::{
    AUDIO_TRIGGER_FLOOR_DB, Action, DataOn, Finite32, MotionCurve, MotionKind, Trigger,
};
use jstream_sources::LiveData;

use crate::channels::ReaderOf;
use crate::data_triggers::MIN_GAP;
use crate::reactive::HeardScopes;

/// How fast an audio trigger's level rises, in milliseconds.
const ATTACK_MS: u32 = 10;

/// How fast an audio trigger's level falls, in milliseconds.
const RELEASE_MS: u32 = 250;

/// The `audio` reader kind `trigger` hears through, when it is an audio trigger: its
/// level between [`AUDIO_TRIGGER_FLOOR_DB`] and 0 dBFS as 0 to 1, in a straight line.
pub(crate) fn audio_kind(trigger: &Trigger) -> Option<MotionKind> {
    let Trigger::Audio {
        audio,
        audio_source,
        measure,
        low_hz,
        high_hz,
        ..
    } = trigger
    else {
        return None;
    };
    let hz = |hz: Option<u16>| hz.and_then(|hz| Finite32::new(f32::from(hz)));
    Some(MotionKind::Audio {
        audio: audio.clone(),
        audio_source: audio_source.clone(),
        measure: *measure,
        low_hz: hz(*low_hz),
        high_hz: hz(*high_hz),
        floor_db: Finite32::new(AUDIO_TRIGGER_FLOOR_DB)?,
        ceiling_db: Finite32::new(0.0)?,
        attack_ms: ATTACK_MS,
        release_ms: RELEASE_MS,
        curve: MotionCurve::Linear,
        from: Finite32::new(0.0)?,
        to: Finite32::new(1.0)?,
    })
}

/// Whether a reading of `level`, `0..=1` from [`AUDIO_TRIGGER_FLOOR_DB`] to 0 dBFS, is
/// past `on`'s crossing: at its level or above for `rises`, below it for `falls`.
pub(crate) fn past(on: &DataOn, level: f32) -> bool {
    let share = |db: Finite32| (db.get() - AUDIO_TRIGGER_FLOOR_DB) / -AUDIO_TRIGGER_FLOOR_DB;
    match on {
        DataOn::Rises { level: db } => level >= share(*db),
        DataOn::Falls { level: db } => level < share(*db),
        _ => false,
    }
}

/// When a crossing fires and releases, between ticks.
#[derive(Debug, Default)]
pub(crate) struct Crossing {
    /// Whether the level was past the crossing at the last tick; `None` before the
    /// first.
    holds: Option<bool>,
    /// When it last fired.
    fired: Option<Instant>,
    /// A press [`MIN_GAP`] held back, run once the gap is over if it still holds.
    pending: bool,
    /// The action it ran and the release it holds, while pressed.
    held: Option<(Action, Action)>,
}

impl Crossing {
    /// Steps it to `is`, whether the level is past the crossing now, and pushes onto
    /// `run` what `action` should do: its press, or the release it holds.
    pub(crate) fn step(&mut self, is: bool, action: &Action, now: Instant, run: &mut Vec<Action>) {
        let Some(was) = self.holds.replace(is) else {
            // Where it starts from fires nothing.
            return;
        };
        if !is {
            self.pending = false;
            if was && let Some((_, release)) = self.held.take() {
                run.push(release);
            }
            return;
        }
        if was && !self.pending {
            return;
        }
        let open = self
            .fired
            .is_none_or(|at| now.duration_since(at) >= MIN_GAP);
        if !open {
            self.pending = true;
            return;
        }
        self.fired = Some(now);
        self.pending = false;
        run.push(action.clone());
        if let Some(release) = action.on_release() {
            self.held = Some((action.clone(), release));
        }
    }

    /// Lets go of its press if it holds one for an action other than `bound`, pushing
    /// the release onto `run`.
    fn let_go_unless(&mut self, bound: Option<&Action>, run: &mut Vec<Action>) {
        if let Some((action, release)) = &self.held
            && bound != Some(action)
        {
            run.push(release.clone());
            self.held = None;
        }
    }
}

/// One audio trigger as the runner follows it.
#[derive(Debug)]
struct Followed {
    kind: MotionKind,
    reader: ReaderOf,
    /// Its scope wasn't kept yet, so the reader is made again each tick until it is.
    unresolved: bool,
    /// When it was last sampled.
    sampled: Instant,
    crossing: Crossing,
}

/// The audio triggers between ticks.
#[derive(Debug, Default)]
pub(crate) struct AudioTriggers {
    followed: BTreeMap<Trigger, Followed>,
}

impl AudioTriggers {
    /// Samples each of `graph`'s audio triggers from the scopes in `heard` and returns
    /// the actions to run, presses and releases, in binding order.
    pub(crate) fn tick(
        &mut self,
        graph: &Graph,
        data: &LiveData,
        heard: &HeardScopes,
        now: Instant,
    ) -> Vec<Action> {
        let mut run = Vec::new();
        // A trigger no longer bound, or bound to another action, lets go of its press.
        self.followed.retain(|trigger, followed| {
            let bound = graph
                .state()
                .bindings()
                .find(|(t, _)| *t == trigger)
                .map(|(_, action)| action);
            followed.crossing.let_go_unless(bound, &mut run);
            bound.is_some()
        });
        for (trigger, action) in graph.state().bindings() {
            let Trigger::Audio { on, .. } = trigger else {
                continue;
            };
            if !self.followed.contains_key(trigger) {
                let Some(kind) = audio_kind(trigger) else {
                    continue;
                };
                let Some((reader, unresolved)) = crate::channels::reader(&kind, None, data, heard)
                else {
                    continue;
                };
                self.followed.insert(
                    trigger.clone(),
                    Followed {
                        kind,
                        reader,
                        unresolved,
                        sampled: now,
                        crossing: Crossing::default(),
                    },
                );
            }
            let Some(followed) = self.followed.get_mut(trigger) else {
                continue;
            };
            // A scope kept since, or replaced by the collection, makes the reader again.
            if (followed.unresolved || !followed.reader.hears_current(&followed.kind, heard))
                && let Some((reader, unresolved)) =
                    crate::channels::reader(&followed.kind, None, data, heard)
            {
                followed.reader = reader;
                followed.unresolved = unresolved;
            }
            let dt_s = now
                .saturating_duration_since(followed.sampled)
                .as_secs_f32();
            followed.sampled = now;
            followed.reader.sample(dt_s, now);
            let is = past(on, followed.reader.read());
            followed.crossing.step(is, action, now, &mut run);
        }
        run
    }
}

#[cfg(test)]
mod tests;
