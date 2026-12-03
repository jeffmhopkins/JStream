//! Outputs: their runtime state and the `output.start`/`output.stop` actions.
//!
//! **Placeholder path.** When the engine has no platform backends, starting an output
//! does no media work: [`Outputs::transition`] moves through the states the protocol
//! reports (`starting` → `active`, `stopping` → `stopped`) at once, as
//! `jstream-control`'s mock does. With backends, the engine uses [`Outputs::begin`] and
//! [`Outputs::settle`] so `active` or `failed` is reported only once the pipeline is up,
//! and `reconnecting` while its publish link is being re-established.
//!
//! The states here are runtime state, not collection state: nothing here changes `rev`.
//! The engine knows an output either because the collection has it (`output.create`)
//! or because the host declared it (`Engine::with_output`). After each applied batch,
//! [`Outputs::sync`] gives a created output a `stopped` state and forgets a deleted one;
//! the graph refuses to delete one that is running.
//!
//! # Outputs
//!
//! An output's configuration is collection state (`output.create`, `output.set_target`,
//! `output.set_path`, `output.delete`, kept by `jstream-graph`); a running output keeps the
//! target or file it started with, and a changed one applies from its next start; whether
//! it runs is runtime state, which never changes `rev`. After each applied batch the
//! runtime states follow the collection: a created output starts `stopped`, and a deleted
//! one is forgotten. The graph refuses to delete a running output or move one to another
//! bus (`invalid_argument`), so the batch passes it the running set. A host can also
//! declare an output with `Engine::with_output(id)`, outside the collection: it starts
//! `stopped`, has no target and stays known whatever the collection holds. A live host
//! reads a collection output's target with `output_kind` when its publish opener runs, as
//! `jstream-daemon` does on Windows (see `jstream-daemon`). A recording output
//! (`OutputKind::Record`) never calls the opener or takes a one-shot target. A folder
//! recording output (`folder`) names its file when its start opens, outside the engine's
//! locks (`src/recordings.rs` and `jstream_outputs::record::new_recording_in`): it makes
//! the folder, then takes the first free `JStream_<date>_<time>.mp4` there in the machine's
//! local time, with `_2`, `_3`, … when the name or its `.part` name is taken, and logs the
//! path at `info`. An empty folder is the engine's own, which the host names with
//! `with_recordings_folder`; an engine without one, or a folder that is not absolute on
//! this machine, fails the start with `action_failed` before the output goes `starting`,
//! and a folder that can't be made or written fails it after. The running pipeline keeps
//! the file it records to (`Running::recording`, by its finished name), so `output.status`
//! reports it as `recording_file` while the output runs and the `active`
//! `output.state_changed` names it too; a `record` output's status also carries the
//! engine's own folder, `recordings_folder`, when the host named one.
//!
//! **Why an output failed.** Every path that settles `failed` with a cause goes through
//! `fail_output`, which keeps the cause in `Outputs` (`Outputs::fail`, cut to
//! `MAX_OUTPUT_FAILURE_CHARS` with `…`) and puts it in the `failed`
//! `output.state_changed`'s `reason`: the pipeline's fatal error for a running output
//! (`publish_failed`: a publish error, a recording's write failure, a cast its device
//! ended), and the error a failed start returns as `action_failed` (`abandon_start`).
//! `output.status` repeats it while the output stays `failed`; any other state clears it. A
//! teardown that unwinds settles `failed` with no reason.
//!
//! **Stream keys.** `with_key_store` injects the OS credential store
//! (`jstream_platform::StreamKeyStore`). `output.set_key` checks that the output is in the
//! collection (`not_found`), then the key's shape (`invalid_argument`, field `key`: empty,
//! over 1024 bytes, or with whitespace, control or non-ASCII characters), then stores it
//! under the output ID with no engine lock held. `output.clear_key` removes it and succeeds
//! when there is none, even for an output no longer in the collection. With no store, or
//! when the store refuses, both fail with `action_failed`. A key is bound to its server:
//! under the collection lock, an applied batch, undo or redo marks every output it deleted
//! or whose `OutputKind::key_server` it changed in `State::stale_keys`; once the lock is
//! released the engine removes those keys from the store and unmarks each one removed.
//! `output.start` refuses a marked output with `action_failed`, so a start that begins
//! after the batch never reads the old key for the new server. A start that checked the key
//! just before the batch is covered by `Engine::output_kind`: until the start settles it
//! answers the kind the start checked (kept in its `Pending`), so a host's opener reads
//! that server, never the new one with the old key. For the same reason `output.set_key`
//! fails with `action_failed` while that output's start is opening: a key sent for the new
//! server then can't be read with the old one. A store that refuses leaves the output
//! marked (the batch still succeeds, and a warning is logged) until an `output.set_key` or
//! `output.clear_key` succeeds. The key is write-only (R-SEC-001): every reason is fixed
//! text, nothing logs the call's arguments, and no response, event or query carries it. The
//! crate-root test `secrets_are_redacted` sets a key and checks the reply, `state.get`,
//! `output.list`, `output.status`, the events, every span and event the engine traces, and
//! the audit entries.
//!
//! **Encoder profiles.** An output's `encoder_profile` (collection state, set with
//! `output.set_encoder`) picks the encoding its next start opens, or the protocol's
//! `EncoderProfile::DEFAULT` when it has none. A recording output with none takes the
//! encoding the last recording started with instead, which `with_last_recording_file` keeps
//! in the host's file: each recording that becomes active saves its encoding there when it
//! changed, and the engine reads it at startup. Running outputs share an encoder session
//! when they have the same key: the video mix (or none, for the program at the canvas size
//! and base rate), its resolution and rate, and the profile ID and its settings, all as
//! they were at start. An output with its own video chain (`Output::has_video_chain`: a
//! filter on it, even a disabled one) adds its ID to the key, so its session and its drawn
//! frame are its own and it shares with no one, which `output.status` reports as
//! `dedicated`. A chain added to a running output that started without one takes effect at
//! its next start; edits to a chain it started with apply live. So `encoder.update`,
//! `output.set_encoder`, a mix's new resolution or rate, or `output.set_video_mix` on a
//! running output changes nothing until it restarts, and an output started after the update
//! opens a session of its own rather than joining one with stale settings. `output.status`
//! reports, per running output, the profile, the other outputs on the same session, whether
//! its video encoder is a hardware one (read from `VideoSession::codec`, so a hardware
//! encoder that fell back to software at its first frame reports software) and whether the
//! session is `dedicated` to it, plus the video sessions and hardware sessions open; it
//! does not guess a hardware cap. Instead, while any running output holds a hardware video
//! session, a new video session opens with `require` in place of `prefer` (`avoid` stays
//! software), so a refusal can't fall back to software. That refusal fails the start with
//! `hardware_session_limit`, naming the outputs that hold hardware sessions and keeping the
//! encoder's message (0.44, `StartError`). This holds only for a codec the platform lists a
//! hardware encoder for, or when it can't list them: a held session can't be what refuses a
//! codec the machine has no hardware encoder for (HEVC or AV1 on many GPUs), so that
//! session opens with its own preference, `prefer` falls back, and a failure stays
//! `action_failed` with what the machine lacks. An output that is stopping, or failed and
//! is being joined, still holds its hardware session until that join ends (`Gate::drain`,
//! then `drained`), so a start in that window counts it and names it among the holders,
//! rather than falling back on a cap that is still full while another output keeps the
//! program stage up. The codec list is read only while a hardware session is held. An
//! output that joins an open session opens nothing, so it is never refused. With no
//! hardware session open, `prefer` still falls back to software when hardware refuses.
//! Before either answer stands, a new video session that wanted a hardware encoder and got
//! none, a refusal or a software one, takes back the hardware sessions preview streams
//! hold, if any do, and opens once more (Preview streams); `output.status` counts those
//! preview sessions with the outputs' until then. A new video session that `prefer` opens
//! in software, because the machine lists no hardware encoder for the codec or the listed
//! one refused the session at configure, logs a warning naming the output it opens for, the
//! encoder and why (`why_software` case 1), so the fallback is never silent;
//! `output.status` reports `hardware` false. A hardware encoder that takes the session and
//! then refuses its first frame no longer falls back either (its fallback is `prefer`'s
//! only), but that comes after `output.start` has answered: the output settles `failed`
//! with the encoder's reason, not this code. With no hardware session held, a `prefer`
//! hardware encoder that refuses its first frame falls back to software on the platform
//! (case 3). Each output on that session then logs a warning naming itself and both
//! encoders when its output thread gets its first video packet (`warn_fallback`, reading
//! `Subscription::codec`), beside the platform's warning with the refusal.
//!
//! **Video mixes.** The render thread keeps one frame per video mix the running sessions
//! are fed from, each at its session's size, and counts base ticks (1/30 s by default, 1/60
//! s when the collection opts into it). On a tick it composites only the mixes due on it
//! (every `fps_divisor`th tick, counted from the last one it drew, so a tick an overrun
//! skips delays a mix but can't starve it), all in one GPU frame, and pushes each due frame
//! to that mix's sessions; a tick with nothing due draws nothing. A mix's session is opened
//! at the mix's resolution with a frame period of `fps_divisor` base ticks, so its
//! timestamps and keyframe interval follow its rate. A running output follows its mix's
//! `input` live: the frame is drawn from the scene the render snapshot gives the mix on
//! that tick, so a changed input (or a `scene.switch`, for a `program` mix) shows from the
//! next frame. A mix deleted while an output still renders it (pointed elsewhere, then
//! deleted, while running) draws the program until the output restarts. The render thread
//! keeps every display and window that the program or any mix shows captured
//! (`Shot::captures`), not only those of the mixes due on a tick, so a mix's captures are
//! already running when it next draws.
//!
//! **Stream-key scopes.** An output's key is stored under `<scope>/<output_id>`
//! (`Engine::stream_key_name`, which hosts' publish openers read too), where the scope is
//! `projects::key_scope`, a hash of the collection file's path with its folder resolved
//! through links, kept on the engine's own lock and set whenever the file changes. Nothing
//! in the file names it. Without a collection file, keys stay under the bare output ID. The
//! collection loaded at startup keeps the keys stored before projects: once the engine has
//! both it and a key store, each bare key is copied to its scoped name, unless one is
//! there, and then removed; a store failure leaves that key where it was and is logged.

use jstream_graph::State;
use jstream_protocol::{
    EntityKind, MAX_OUTPUT_FAILURE_CHARS, OutputId, OutputState, ProtocolError,
};
use std::collections::{BTreeMap, BTreeSet};

/// Every output the engine knows, by ID, with its current state.
#[derive(Default)]
pub(crate) struct Outputs {
    states: BTreeMap<OutputId, OutputState>,
    /// The outputs the host declared with `Engine::with_output`. They stay known
    /// whatever the collection holds.
    declared: BTreeSet<OutputId>,
    /// Why each `failed` output failed, while it stays `failed` (`output.status`'s
    /// `reason`). Any other state clears it.
    reasons: BTreeMap<OutputId, String>,
}

impl Outputs {
    /// Declares `output_id` in the `stopped` state, or leaves an existing one as it is.
    pub(crate) fn add(&mut self, output_id: OutputId) {
        self.declared.insert(output_id.clone());
        self.states.entry(output_id).or_insert(OutputState::Stopped);
    }

    /// Follows the collection after a batch: an output it has gained starts `stopped`,
    /// and one it has lost is forgotten unless the host declared it. The graph refused
    /// to delete a running output, so only idle ones are forgotten.
    pub(crate) fn sync(&mut self, collection: &State) {
        for output in collection.outputs() {
            self.states
                .entry(output.id().clone())
                .or_insert(OutputState::Stopped);
        }
        let declared = &self.declared;
        self.states.retain(|id, state| {
            declared.contains(id)
                || collection.output(id).is_some()
                || !matches!(state, OutputState::Stopped | OutputState::Failed)
        });
        let states = &self.states;
        self.reasons.retain(|id, _| states.contains_key(id));
    }

    /// The outputs that are running: every state but `stopped` and `failed`. The graph
    /// refuses to delete these.
    pub(crate) fn running(&self) -> BTreeSet<OutputId> {
        self.states
            .iter()
            .filter(|(_, state)| !matches!(state, OutputState::Stopped | OutputState::Failed))
            .map(|(id, _)| id.clone())
            .collect()
    }

    /// The current state of `output_id`, or `not_found`.
    pub(crate) fn state(&self, output_id: &OutputId) -> Result<OutputState, ProtocolError> {
        self.states
            .get(output_id)
            .copied()
            .ok_or_else(|| not_found(output_id))
    }

    /// Starts (`start`) or stops an output and returns the states it went through, in
    /// order. The caller emits one `output.state_changed` event per step.
    ///
    /// Fails, changing nothing, with `not_found` for an unknown output, and with
    /// `action_failed` when starting an output that runs or stopping one that doesn't.
    /// `stopped` and `failed` count as not running; `starting`, `active`, `reconnecting`
    /// and `stopping` count as running.
    pub(crate) fn transition(
        &mut self,
        output_id: &OutputId,
        start: bool,
    ) -> Result<[OutputState; 2], ProtocolError> {
        let current = self.state(output_id)?;
        let idle = matches!(current, OutputState::Stopped | OutputState::Failed);
        let steps = match (start, idle) {
            (true, true) => [OutputState::Starting, OutputState::Active],
            (false, false) => [OutputState::Stopping, OutputState::Stopped],
            (true, false) => {
                return Err(ProtocolError::ActionFailed {
                    reason: format!("output `{output_id}` is already running"),
                });
            }
            (false, true) => {
                return Err(ProtocolError::ActionFailed {
                    reason: format!("output `{output_id}` is not running"),
                });
            }
        };
        if let Some(state) = self.states.get_mut(output_id) {
            *state = steps[1];
        }
        self.reasons.remove(output_id);
        Ok(steps)
    }

    /// Moves an idle output to `starting`, or a running one to `stopping`. The caller
    /// emits that one step, then [`settle`](Self::settle) once the pipeline has caught up.
    ///
    /// Fails, changing nothing, with the same errors as [`transition`](Self::transition).
    pub(crate) fn begin(
        &mut self,
        output_id: &OutputId,
        start: bool,
    ) -> Result<OutputState, ProtocolError> {
        let current = self.state(output_id)?;
        let idle = matches!(current, OutputState::Stopped | OutputState::Failed);
        let next = match (start, idle) {
            (true, true) => OutputState::Starting,
            (false, false) => OutputState::Stopping,
            (true, false) => {
                return Err(ProtocolError::ActionFailed {
                    reason: format!("output `{output_id}` is already running"),
                });
            }
            (false, true) => {
                return Err(ProtocolError::ActionFailed {
                    reason: format!("output `{output_id}` is not running"),
                });
            }
        };
        if let Some(state) = self.states.get_mut(output_id) {
            *state = next;
        }
        self.reasons.remove(output_id);
        Ok(next)
    }

    /// Records the state the pipeline actually reached (`active`, `reconnecting`,
    /// `failed` or `stopped`).
    pub(crate) fn settle(&mut self, output_id: &OutputId, state: OutputState) {
        if let Some(slot) = self.states.get_mut(output_id) {
            *slot = state;
        }
        self.reasons.remove(output_id);
    }

    /// Settles `failed`, keeping `reason` (cut to [`failure_reason`]'s length) for
    /// `output.status` until the output leaves `failed`. Returns the reason as kept, for
    /// the `output.state_changed` that reports it.
    pub(crate) fn fail(&mut self, output_id: &OutputId, reason: Option<&str>) -> Option<String> {
        self.settle(output_id, OutputState::Failed);
        let reason = reason.map(failure_reason)?;
        if self.states.contains_key(output_id) {
            self.reasons.insert(output_id.clone(), reason.clone());
        }
        Some(reason)
    }

    /// Why `output_id` failed, while it is `failed` and the engine gave a reason.
    pub(crate) fn reason(&self, output_id: &OutputId) -> Option<&str> {
        self.reasons.get(output_id).map(String::as_str)
    }
}

/// `reason` as an output's failure `reason` carries it: at most
/// [`MAX_OUTPUT_FAILURE_CHARS`] characters, a longer one cut short with `…` in the last.
pub(crate) fn failure_reason(reason: &str) -> String {
    if reason.chars().count() <= MAX_OUTPUT_FAILURE_CHARS {
        return reason.to_owned();
    }
    let mut cut: String = reason.chars().take(MAX_OUTPUT_FAILURE_CHARS - 1).collect();
    cut.push('…');
    cut
}

fn not_found(output_id: &OutputId) -> ProtocolError {
    ProtocolError::NotFound {
        entity: EntityKind::Output,
        id: output_id.as_str().to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{Outputs, failure_reason};
    use jstream_protocol::{MAX_OUTPUT_FAILURE_CHARS, OutputId, OutputState};

    /// A failed output keeps why until it leaves `failed`.
    #[test]
    fn a_failure_reason_lasts_while_the_output_stays_failed() {
        let mut outputs = Outputs::default();
        let id = OutputId::new("tv");
        outputs.add(id.clone());
        outputs.begin(&id, true).expect("starts");
        outputs.settle(&id, OutputState::Active);
        let kept = outputs.fail(&id, Some("the device closed the cast"));
        assert_eq!(kept.as_deref(), Some("the device closed the cast"));
        assert_eq!(outputs.state(&id).ok(), Some(OutputState::Failed));
        assert_eq!(outputs.reason(&id), Some("the device closed the cast"));
        outputs.begin(&id, true).expect("starts again");
        assert_eq!(outputs.reason(&id), None);
        assert_eq!(outputs.fail(&id, None), None);
        assert_eq!(outputs.reason(&id), None);
    }

    /// A long reason is cut to the protocol's bound, ending in `…`.
    #[test]
    fn a_long_reason_is_cut_short() {
        let long = "é".repeat(MAX_OUTPUT_FAILURE_CHARS + 10);
        let cut = failure_reason(&long);
        assert_eq!(cut.chars().count(), MAX_OUTPUT_FAILURE_CHARS);
        assert!(cut.ends_with('…'));
        let exact = "x".repeat(MAX_OUTPUT_FAILURE_CHARS);
        assert_eq!(failure_reason(&exact), exact);
    }
}
