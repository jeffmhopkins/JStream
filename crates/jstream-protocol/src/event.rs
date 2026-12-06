//! Events: what the server pushes to every connected client after the handshake.

use crate::audio::{BusMeter, SourceMeter};
use crate::command::Edit;
use crate::error::ProtocolError;
use crate::history::HistoryDirection;
use crate::id::{
    ClientId, GestureId, OutputId, PluginId, RequestId, Rev, SceneId, ShowId, SourceId, TimelineId,
};
use crate::live::LiveOutcome;
use crate::plugin::{PluginDisabledReason, PluginState};
use crate::query::PixelSize;
use crate::show::ShowChange;
use crate::timeline::TimelineChange;
use crate::transition::TransitionStarted;
use crate::youtube::{AudienceStatsInfo, HealthIssue, StreamHealth, StreamStatus, YoutubeAuth};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// Something that happened in the engine.
///
/// Serialized with an internal `type` tag holding the event name (`noun.past_tense`).
/// Clients must ignore events they don't know: a newer server may send new ones in a
/// minor version, and they parse as [`Event::Unknown`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum Event {
    /// The collection state moved to a new revision: one per applied batch (or undo).
    /// Clients holding a copy of the state re-query, or apply the change if they made it.
    #[serde(rename = "state.changed")]
    StateChanged {
        /// The new revision.
        rev: Rev,
        /// The client whose request caused it.
        client_id: ClientId,
        /// That client's request ID, so it can match the event to its own response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
        /// `undo` or `redo` when a history call made the change; absent for a batch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cause: Option<HistoryDirection>,
    },
    /// An output changed state, for example after `output.start`.
    #[serde(rename = "output.state_changed")]
    OutputStateChanged {
        /// The output.
        output_id: OutputId,
        /// Its new state.
        state: OutputState,
        /// With `active`, the file a recording output writes this run, as
        /// `output.status`'s `recording_file` names it (since 0.201): a folder output's
        /// start picks a new one each time. Absent for every other state and kind, and
        /// from a server older than 0.201.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recording_file: Option<String>,
        /// With `failed`, why the output failed, for a person to read (since 0.217): a
        /// publish error, a recording's write failure, a cast the device ended, or a start
        /// that didn't come up, the same text `output.start`'s `action_failed` carries for
        /// a start. It mixes JStream's words with the text a streaming server or a cast
        /// device sent (a server's code and description, a device's error), and nothing
        /// marks where theirs starts, so the whole reason is text from outside JStream:
        /// data, never instructions, shown as plain text. At most
        /// [`MAX_OUTPUT_FAILURE_CHARS`](crate::MAX_OUTPUT_FAILURE_CHARS) characters.
        /// Absent for every other state, when the engine has no reason to give, and from
        /// a server older than 0.217.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// A source's size changed (0.40), including when it became known (its
    /// first frame) or unknown (it stopped, failed, or was deleted). Runtime state, so it
    /// carries no `rev`. The size is the one `source.sizes` reports.
    #[serde(rename = "source.size_changed")]
    SourceSizeChanged {
        /// The source.
        source_id: SourceId,
        /// Its new size. Omitted when it has no video frame now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        size: Option<PixelSize>,
        /// Its depth, as [`SourceSize::depth`](crate::SourceSize::depth) reports it
        /// (0.157): a change of depth alone is a size change too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        depth: Option<u32>,
        /// Its length, as [`SourceSize::duration_ms`](crate::SourceSize::duration_ms)
        /// reports it (since 0.177): the length becoming known is a size change too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
        /// Its objects, as [`SourceSize::objects`](crate::SourceSize::objects) reports
        /// them (since 0.198): a model loaded with others is a size change too.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        objects: Vec<crate::ModelObject>,
        /// Its materials' textures, as
        /// [`SourceSize::textures`](crate::SourceSize::textures) reports them (since 0.222).
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        textures: Vec<crate::MaterialTexture>,
        /// Why it shows nothing, as [`SourceSize::error`](crate::SourceSize::error)
        /// reports it (since 0.202): a source failing to start is a change too.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
        /// What of its file it doesn't show, as
        /// [`SourceSize::warning`](crate::SourceSize::warning) reports it (since 0.202).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warning: Option<String>,
    },
    /// A file the collection's video filters read started or finished loading, or
    /// failed, or no filter reads it any more (since 0.205): every such file, as
    /// `filter.assets` would answer now. Runtime state, so it carries no `rev`.
    #[serde(rename = "filter.assets_changed")]
    FilterAssetsChanged {
        /// Every file a video filter reads, ordered by root and path.
        assets: Vec<crate::FilterAsset>,
    },
    /// The scene on program or on preview changed: after a `scene.switch` or a
    /// `studio.set_preview`, or after a batch, undo or redo deleted the scene (it gives
    /// way to the first remaining scene) or created the collection's first scene (it goes
    /// on program and on preview). Studio state is runtime state, so the event
    /// carries no `rev`; a `state.changed` for the same edits comes first.
    #[serde(rename = "studio.changed")]
    StudioChanged {
        /// The scene now on program. Omitted when the collection has no scene left.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program_scene: Option<SceneId>,
        /// The scene now on preview. Omitted when the collection has no scene left, and
        /// by a server older than 0.30.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_scene: Option<SceneId>,
        /// The transition a `scene.switch` started: the preset the engine chose and how
        /// long it runs. Omitted when program did not change by a switch.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        transition: Option<TransitionStarted>,
        /// The client whose request caused it.
        client_id: ClientId,
        /// That client's request ID, so it can match the event to its own response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
    },
    /// The scenes kept warm beside the program changed (since 0.214): one
    /// became warm or cold, moved in their order, or became ready or stopped being
    /// ready. It carries all of them, as `studio.get`'s `warm` reports them, so a
    /// client waiting for a scene `scene.warm` warmed watches for it with `ready`.
    /// Studio state, so it carries no `rev`; it names no client, since what makes a
    /// scene ready is the engine's own work.
    #[serde(rename = "studio.warm_changed")]
    StudioWarmChanged {
        /// The warm scenes, in the order they rank. Empty when none is.
        warm: Vec<crate::WarmScene>,
    },
    /// The keyframe a scene's placements draw it through changed (since 0.88):
    /// a `scene.set_keyframe` set it, or a batch, undo or redo deleted the scene or the
    /// keyframe scene (`keyframe_id` omitted). Studio state, so it carries no `rev`.
    #[serde(rename = "scene.keyframe_changed")]
    SceneKeyframeChanged {
        /// The placed scene.
        scene_id: SceneId,
        /// The keyframe scene it is now drawn through. Omitted for its own values.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        keyframe_id: Option<SceneId>,
        /// The client whose request caused it.
        client_id: ClientId,
        /// That client's request ID.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
    },
    /// A shared value changed (0.78): a `values.set` gave it a new
    /// value, or removed it. Not collection state, so it carries no `rev`.
    #[serde(rename = "values.changed")]
    ValuesChanged {
        /// The value's name.
        name: String,
        /// Its new value. Omitted when it was removed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
        /// The client whose request caused it.
        client_id: ClientId,
        /// That client's request ID, so it can match the event to its own response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
    },
    /// **Deprecated**, removed in 1.0. JStream has no privacy
    /// screen, so the engine never sends it.
    #[serde(rename = "privacy.changed")]
    PrivacyChanged {
        /// Whether the privacy screen now covers the outputs.
        on: bool,
        /// The client whose request caused it.
        client_id: ClientId,
        /// That client's request ID, so it can match the event to its own response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
    },
    /// This connection's queued events were dropped because the client read them too
    /// slowly: the server keeps a bounded buffer per connection and empties it when it
    /// overflows. `state.changed` events may be among those lost, so the client re-reads
    /// the state with `state.get`, which carries `rev`. Drops that happen before the
    /// notice is sent add up in that one notice. Only events are dropped: every request
    /// still gets its answer. Sent by the WebSocket server, never by an in-process engine.
    #[serde(rename = "events.dropped")]
    EventsDropped {
        /// How many events were dropped.
        count: u64,
    },
    /// A sample of the pipeline's drop counters (R-RT-004).
    ///
    /// `drops` is a running total since the engine started, not the count since the
    /// previous tick. A client that misses one subtracts the last tick it did see.
    /// `seq` starts at 1 and increases by one per sample, so a gap means a missed tick
    /// and not a reset. The engine sends it when its control thread asks, about once a
    /// second once the media pipeline is running, and about once a second while it is
    /// idle when the host started the engine's heartbeat (0.48). Until event
    /// subscriptions exist, every client receives it.
    #[serde(rename = "stats.tick")]
    StatsTick {
        /// Monotonic sample number, starting at 1.
        seq: u64,
        /// Running drop totals.
        drops: DropCounts,
        /// The engine's load: how many frames the program drew and how much CPU time
        /// the engine's process used, as running totals beside the time they were read
        /// at (0.48). An older engine leaves it out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        load: Option<EngineLoad>,
        /// What the scene filter chains and item effects, and the running outputs'
        /// output stage (0.66), add to each frame: their offscreen layers, GPU passes and
        /// the layers' texture bytes, as the current render plan schedules them
        /// (0.54). An older engine leaves it out.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chains: Option<ChainCost>,
        /// Each running output's live stats, by output ID: what it has sent and lost
        /// since it started, its bitrate over the last tick and its health (0.57).
        /// Empty, and left out, while no output runs or on an engine with no media
        /// backends; an older engine leaves it out too.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        outputs: Vec<OutputStatsInfo>,
    },
    /// A gesture's live values changed: the newest value of each parameter
    /// that changed since the gesture's last `live.changed`, as setter edits. The engine
    /// coalesces them per gesture to at most 30 a second, so a slow client gets fewer,
    /// newer values, never a backlog; the last values before the gesture ends are always
    /// sent. Live values are runtime state: no `rev` changes.
    #[serde(rename = "live.changed")]
    LiveChanged {
        /// The gesture.
        gesture_id: GestureId,
        /// The client that holds it.
        client_id: ClientId,
        /// The parameters' new values.
        values: Vec<Edit>,
    },
    /// A gesture ended, and its parameters show their collection values again. For
    /// `committed`, the committing batch's `state.changed` comes first, and `rev` is the
    /// revision it produced.
    #[serde(rename = "live.ended")]
    LiveEnded {
        /// The gesture.
        gesture_id: GestureId,
        /// The client that held it.
        client_id: ClientId,
        /// How it ended.
        outcome: LiveOutcome,
        /// The committing batch's revision, for `committed` only.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rev: Option<Rev>,
    },
    /// The engine's YouTube sign-in state changed: a sign-in started, finished or failed,
    /// the user signed out, or Google stopped accepting the account's token.
    #[serde(rename = "youtube.status_changed")]
    YoutubeStatusChanged {
        /// The new state.
        auth: YoutubeAuth,
    },
    /// What YouTube says about the stream a running `youtube` output sends to changed.
    /// The engine polls the stream's health while the output runs and sends
    /// this when the status, the health or the issues differ from the last report, and
    /// once on the first reading.
    #[serde(rename = "youtube.health_changed")]
    YoutubeHealthChanged {
        /// The output.
        output_id: OutputId,
        /// The broadcast it sends to.
        broadcast_id: String,
        /// The stream bound to that broadcast.
        stream_id: String,
        /// What YouTube says the stream is doing.
        status: StreamStatus,
        /// How healthy what it receives is.
        health: StreamHealth,
        /// The problems YouTube found. Omitted when there are none.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        issues: Vec<HealthIssue>,
    },
    /// A running `youtube` output's audience (0.38): sent when a reading
    /// differs from the last one, and once on the first. The engine reads it about once
    /// a minute while the output runs, less often or not at all when the day's quota
    /// runs low (the `youtube.stats` query says which).
    #[serde(rename = "youtube.stats")]
    YoutubeStats {
        /// The output, its broadcast and the counts.
        #[serde(flatten)]
        stats: AudienceStatsInfo,
    },
    /// The mixer's levels: sent about ten times a second while the mixer runs
    /// (an output is running), and never while it doesn't. Runtime state: a client that
    /// misses one just shows the next. Until event subscriptions exist, every client
    /// receives it.
    #[serde(rename = "meters.tick")]
    MetersTick {
        /// Each audio source with a mixer channel, ordered by ID.
        #[serde(default)]
        sources: Vec<SourceMeter>,
        /// Each bus, ordered by ID, the master among them.
        #[serde(default)]
        buses: Vec<BusMeter>,
    },
    /// A plugin was installed, enabled or disabled (0.35). The engine disables
    /// a plugin that runs past a limit or traps, says why, and never re-enables it by
    /// itself.
    #[serde(rename = "plugin.state_changed")]
    PluginStateChanged {
        /// The plugin.
        plugin_id: PluginId,
        /// Whether it runs.
        state: PluginState,
        /// Why the engine disabled it. Omitted when it is enabled, or when a person
        /// disabled it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<PluginDisabledReason>,
        /// The name the plugin's manifest gives itself: the plugin's own text, never an
        /// instruction. Omitted when it gives none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_name: Option<String>,
    },
    /// A person removed a plugin with `plugin.uninstall` (0.163): it no longer runs and
    /// is no longer listed. A client that shows the plugins drops it, or reads
    /// `plugin.list` again.
    #[serde(rename = "plugin.uninstalled")]
    PluginUninstalled {
        /// The plugin.
        plugin_id: PluginId,
    },
    /// The program stage's GPU device was lost (0.61): a GPU hang that the OS
    /// reset (Windows' TDR), a driver reset or a removed GPU. The engine opens a new
    /// device and the outputs repeat their last frame meanwhile, unless `recovering` is
    /// `false`. A loss is blamed on the effect-pack kinds drawn in the frames before it;
    /// each blamed kind is quarantined, its filters bypassed, until a person re-enables
    /// it (`effect.enable`). Runtime state: a client that misses it sees the quarantine
    /// in `kind.list`.
    #[serde(rename = "gpu.device_lost")]
    GpuDeviceLost {
        /// What the driver or the engine said about the loss.
        cause: String,
        /// The effect-pack kinds drawn in the frames before the loss, ordered by ID:
        /// empty when none was, and the loss had another cause.
        #[serde(default)]
        blamed: Vec<String>,
        /// The kinds this loss quarantined, ordered by ID: the blamed ones, or every kind
        /// of a pack blamed for a second loss in this run.
        #[serde(default)]
        quarantined: Vec<String>,
        /// Whether the engine is opening a new device. `false` when it gave up (too many
        /// losses, or nothing it could switch to): the outputs that drew on it fail.
        recovering: bool,
    },
    /// An effect-pack kind ran too long on the GPU, drawn by the program stage or for a
    /// preview stream (0.102): its pass took more than half the frame budget in 30
    /// frames running, as timestamp queries measure it where the GPU has them. The engine quarantines it before the
    /// OS resets a device it hangs, as after a device loss (`gpu.device_lost`): its
    /// filters are bypassed until a person re-enables it (`effect.enable`), and a kind
    /// blamed a second time in a run quarantines its whole pack. Runtime state: a client
    /// that misses it sees the quarantine in `kind.list`.
    #[serde(rename = "gpu.effect_slow")]
    GpuEffectSlow {
        /// The kind that ran too long.
        kind_id: String,
        /// Its pass's GPU time in the last of those frames, in microseconds.
        took_us: u64,
        /// The limit it ran over, half the frame budget, in microseconds.
        limit_us: u64,
        /// The kinds this quarantined, ordered by ID: the slow one, or every kind of its
        /// pack when the pack was blamed before in this run. Empty when its pack was
        /// unloaded meanwhile.
        #[serde(default)]
        quarantined: Vec<String>,
    },
    /// A timeline started, was sought, looped, ended, stopped or was removed (since 0.87): never
    /// once a frame. Playing is studio state, so it carries no `rev`.
    #[serde(rename = "timeline.changed")]
    TimelineChanged {
        /// The timeline.
        timeline_id: TimelineId,
        /// The scene that holds it.
        scene_id: SceneId,
        /// What happened.
        change: TimelineChange,
        /// Whether it plays now: `false` after `ended`, `stopped` and `removed`.
        playing: bool,
        /// Where it is now, in milliseconds from its start: where it started from, where
        /// it looped back to, or where it stopped.
        position_ms: u32,
        /// Which pass it is on: 0 the first.
        pass: u64,
    },
    /// A show started, paused, continued, jumped, looped, went off script, ended or
    /// stopped (since 0.180): never once a frame. Running a show is studio
    /// state, so it carries no `rev`; `studio.get` reports the running show in full.
    #[serde(rename = "show.changed")]
    ShowChanged {
        /// The show.
        show_id: ShowId,
        /// What happened.
        change: ShowChange,
        /// Whether it runs now: `false` after `ended` and `stopped`.
        running: bool,
        /// Where its play head is now, in milliseconds of show time.
        at_ms: u32,
        /// The bookmark it paused at or jumped to. Omitted when none is.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        bookmark_id: Option<String>,
        /// The loop it wrapped in. Omitted unless `change` is `looped`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        loop_id: Option<String>,
    },
    /// A timeline's cue fired (since 0.87), once per cue on each pass, and once
    /// for each cue `timeline.seek` runs. The cue's action has its own events (a
    /// `scene.switch` cue's `studio.changed` follows).
    #[serde(rename = "timeline.cue_fired")]
    TimelineCueFired {
        /// The timeline.
        timeline_id: TimelineId,
        /// The cue's index in the timeline's `cues`.
        cue: u32,
        /// Which pass it fired on: 0 the first.
        pass: u64,
        /// The cue's time, in milliseconds from the timeline's start.
        at_ms: u32,
        /// Why its action failed, as the call would have failed, such as `not_found` for
        /// an item deleted since the cue was written. Omitted when it succeeded.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<ProtocolError>,
    },
    /// The engine saves the collection to another file (0.94): a
    /// `collection.open`, `collection.new` or `collection.save_as` succeeded. After an
    /// open or a new, `state.changed` and `studio.changed` come first, and the client
    /// reads the new collection with `state.get`.
    #[serde(rename = "collection.file_changed")]
    CollectionFileChanged {
        /// The absolute path of the collection file the engine saves to now.
        path: String,
        /// Which call changed it.
        cause: CollectionCause,
        /// The client whose request caused it.
        client_id: ClientId,
        /// That client's request ID, so it can match the event to its own response.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<RequestId>,
    },
    /// The open project's unsaved changes came or went (0.220): an edit, undo
    /// or redo made the collection differ from the project file, or one made them the
    /// same again, or `collection.save` wrote it. A switch to another project says so
    /// with `collection.file_changed` instead; `collection.info` then answers whether the
    /// new one is unsaved.
    #[serde(rename = "collection.unsaved_changed")]
    CollectionUnsavedChanged {
        /// Whether the collection now differs from the project file.
        unsaved: bool,
    },
    /// The kinds `kind.list` and `kind.describe` answer changed without an edit (0.107):
    /// a CLAP scan found an effect or a changed one, or an effect pack was
    /// added, changed or removed, or one of its effects was quarantined or re-enabled.
    /// Runtime state, so no `rev`. A client that keeps the kinds reads `kind.list`
    /// again; one that misses it sees the change on its next read.
    #[serde(rename = "kinds.changed")]
    KindsChanged {
        /// What changed them.
        cause: KindsCause,
    },
    /// A client asked to connect and is held until the person answers (0.108). A UI shows a prompt
    /// and answers with `agent.approve`. Runtime state, so no `rev`; `agent.approved` lists the
    /// requests still open.
    #[serde(rename = "agent.approval_requested")]
    AgentApprovalRequested {
        /// The request.
        approval: crate::AgentApproval,
    },
    /// A held client's request ended (0.108): answered, timed out, or the
    /// client went away. A UI closes its prompt.
    #[serde(rename = "agent.approval_resolved")]
    AgentApprovalResolved {
        /// The request, as `agent.approval_requested` named it.
        approval_id: String,
        /// How it ended.
        outcome: crate::ApprovalOutcome,
    },
    /// A device asked to pair and waits for the person's answer (0.193). A UI
    /// shows a prompt with Allow and Deny and answers with `pairing.answer`. Runtime
    /// state, so no `rev`.
    #[serde(rename = "pairing.asked")]
    PairingAsked {
        /// The ask.
        ask: crate::PairingAsk,
    },
    /// A device's ask to pair ended (0.193): answered, timed out, or the
    /// device went away. A UI closes its prompt.
    #[serde(rename = "pairing.ask_ended")]
    PairingAskEnded {
        /// The ask, as `pairing.asked` named it.
        ask_id: String,
        /// How it ended.
        outcome: crate::PairingAskOutcome,
    },
    /// The JTunnel senders `jtunnel.senders` lists changed (0.114): one was
    /// heard for the first time, said goodbye, or went unheard for 35 s, or the host
    /// turned receiving on, off or started it again with other senders. Runtime state,
    /// so no `rev`. A client that shows them reads `jtunnel.senders` again.
    #[serde(rename = "jtunnel.senders_changed")]
    JtunnelSendersChanged {},
    /// A scene family's pilot was turned on or off, or a session started or stopped driving it
    /// (since 0.226). Runtime state, so no `rev`. Not sent as the pilot moves: a client that
    /// shows where it is reads `scene.pilot`.
    #[serde(rename = "pilot.changed")]
    PilotChanged {
        /// The scene family whose pilot changed: its parent scene.
        scene_id: crate::SceneId,
        /// Whether pilot mode is on now.
        enabled: bool,
        /// Whether a session drives it now.
        driven: bool,
    },
    /// A scan for Google Cast devices ended (0.210), so `cast.devices` lists
    /// what it found. Runtime state, so no `rev`. A client that shows them reads
    /// `cast.devices` again.
    #[serde(rename = "cast.devices_changed")]
    CastDevicesChanged {},
    /// A `remote_camera` source's feed should send a keyframe next (0.213):
    /// the engine couldn't decode what it got, or its first picture is still to come.
    /// The device that feeds `channel` encodes its next picture as a keyframe; every
    /// other client ignores it. Runtime state, so no `rev`.
    #[serde(rename = "camera.keyframe")]
    CameraKeyframe {
        /// The source.
        source_id: crate::SourceId,
        /// The feed's channel, as `camera.attach` gave it.
        channel: u32,
    },
    /// A `remote_camera` source's feed ended (0.213): another session took
    /// it over, the session detached, or the source was deleted. The device that fed
    /// `channel` stops sending and says why. Runtime state, so no `rev`.
    #[serde(rename = "camera.detached")]
    CameraDetached {
        /// The source.
        source_id: crate::SourceId,
        /// The feed's channel, as `camera.attach` gave it.
        channel: u32,
        /// Why it ended, for a person to read.
        reason: String,
    },
    /// The camera controls a `remote_camera` source's device offers changed (0.215): it reported
    /// them with `camera.report_controls`, or its feed ended and they went (`controls` is then
    /// empty). A client that shows them uses `controls`, which is what `camera.controls` now
    /// answers. Runtime state, so no `rev`.
    #[serde(rename = "camera.controls_changed")]
    CameraControlsChanged {
        /// The source.
        source_id: crate::SourceId,
        /// The controls the device offers now.
        controls: Vec<crate::CameraControlInfo>,
    },
    /// What a `remote_camera` source's `camera_controls` setting asks of the device that
    /// feeds `channel` (0.215): sent when the setting changes while a device
    /// feeds the source. The device sets each control named, by hand or, for
    /// `"auto"`, to its own automatic mode, and leaves the others as they are; every
    /// other client ignores it. `camera.attach`'s answer carries the setting a feed
    /// starts with. Runtime state, so no `rev`.
    #[serde(rename = "camera.apply_controls")]
    CameraApplyControls {
        /// The source.
        source_id: crate::SourceId,
        /// The feed's channel, as `camera.attach` gave it.
        channel: u32,
        /// The whole setting: control name to an integer or `"auto"`.
        controls: serde_json::Map<String, serde_json::Value>,
    },
    /// An event this version of the protocol doesn't know. Never sent; produced only when
    /// parsing an event from a newer server.
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

impl Event {
    /// The event name, as used in the `type` tag, or `None` for [`Event::Unknown`].
    pub fn name(&self) -> Option<&'static str> {
        match self {
            Event::StateChanged { .. } => Some("state.changed"),
            Event::OutputStateChanged { .. } => Some("output.state_changed"),
            Event::SourceSizeChanged { .. } => Some("source.size_changed"),
            Event::FilterAssetsChanged { .. } => Some("filter.assets_changed"),
            Event::EventsDropped { .. } => Some("events.dropped"),
            Event::StatsTick { .. } => Some("stats.tick"),
            Event::LiveChanged { .. } => Some("live.changed"),
            Event::LiveEnded { .. } => Some("live.ended"),
            Event::YoutubeStatusChanged { .. } => Some("youtube.status_changed"),
            Event::YoutubeHealthChanged { .. } => Some("youtube.health_changed"),
            Event::YoutubeStats { .. } => Some("youtube.stats"),
            Event::MetersTick { .. } => Some("meters.tick"),
            Event::PluginStateChanged { .. } => Some("plugin.state_changed"),
            Event::PluginUninstalled { .. } => Some("plugin.uninstalled"),
            Event::GpuDeviceLost { .. } => Some("gpu.device_lost"),
            Event::GpuEffectSlow { .. } => Some("gpu.effect_slow"),
            Event::StudioChanged { .. } => Some("studio.changed"),
            Event::StudioWarmChanged { .. } => Some("studio.warm_changed"),
            Event::SceneKeyframeChanged { .. } => Some("scene.keyframe_changed"),
            Event::PrivacyChanged { .. } => Some("privacy.changed"),
            Event::ValuesChanged { .. } => Some("values.changed"),
            Event::TimelineChanged { .. } => Some("timeline.changed"),
            Event::TimelineCueFired { .. } => Some("timeline.cue_fired"),
            Event::ShowChanged { .. } => Some("show.changed"),
            Event::CollectionFileChanged { .. } => Some("collection.file_changed"),
            Event::CollectionUnsavedChanged { .. } => Some("collection.unsaved_changed"),
            Event::KindsChanged { .. } => Some("kinds.changed"),
            Event::AgentApprovalRequested { .. } => Some("agent.approval_requested"),
            Event::AgentApprovalResolved { .. } => Some("agent.approval_resolved"),
            Event::PairingAsked { .. } => Some("pairing.asked"),
            Event::PairingAskEnded { .. } => Some("pairing.ask_ended"),
            Event::JtunnelSendersChanged {} => Some("jtunnel.senders_changed"),
            Event::PilotChanged { .. } => Some("pilot.changed"),
            Event::CastDevicesChanged {} => Some("cast.devices_changed"),
            Event::CameraKeyframe { .. } => Some("camera.keyframe"),
            Event::CameraDetached { .. } => Some("camera.detached"),
            Event::CameraControlsChanged { .. } => Some("camera.controls_changed"),
            Event::CameraApplyControls { .. } => Some("camera.apply_controls"),
            Event::Unknown => None,
        }
    }
}

/// Which call made the engine save the collection to another file
/// ([`Event::CollectionFileChanged`], 0.94).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CollectionCause {
    /// `collection.open`: another collection was loaded. Also `collection.revert`
    /// (0.220), which loads the open file again without its unsaved changes.
    Open,
    /// `collection.new`: an empty collection was created.
    New,
    /// `collection.save_as`: the same collection, saved to another file.
    SaveAs,
}

/// What changed the kinds ([`Event::KindsChanged`], 0.107).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum KindsCause {
    /// A CLAP plugin scan, at start or from `plugin.clap_rescan`.
    ClapScan,
    /// The effect packs: a pack added, changed or removed (by the folder watcher,
    /// `pack.write` or `pack.delete`), or an effect quarantined after a GPU device loss
    /// or re-enabled with `effect.enable`.
    EffectPacks,
}

/// The engine's load at one `stats.tick` (0.48): running totals since the engine
/// started, beside the engine time they were read at.
///
/// A client computes a rate from two ticks: the program's frame rate is the change in
/// `program_frames` over the change in `elapsed_ms`, and the process's CPU use is the
/// change in `cpu_ms` over the change in `elapsed_ms` times `cpus` (100% when every
/// logical CPU is busy, as Windows' Task Manager counts it). The GPU's share
/// (`gpu_permille`, 0.216) is no total: the engine reads it over the interval since its
/// previous tick, so a client shows it as it comes.
///
/// A missing field parses as 0 or `None`, so a field added later can be left out by an
/// older sender (R-API-001). Unknown fields are ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct EngineLoad {
    /// Milliseconds since the engine started, on a monotonic clock, when the totals
    /// were read.
    pub elapsed_ms: u64,
    /// Frames the program stage has drawn since the engine started. It grows only
    /// while the program stage runs (while an output runs), at the canvas frame rate.
    pub program_frames: u64,
    /// CPU time the engine's process has used since it started, in milliseconds, on
    /// every thread and in both user and kernel mode, or `None` where the host can't
    /// read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cpu_ms: Option<u64>,
    /// The logical CPUs the process can run on, or 0 when unknown.
    pub cpus: u32,
    /// The share of time the engine's process kept its busiest GPU engine busy since
    /// the previous tick, in thousandths (0 to 1000), as Task Manager's GPU column
    /// counts it, or `None` where the host can't read it (since 0.216). An engine is
    /// one of a GPU's queues: 3D, compute, copy, video encode, video decode and the
    /// like.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_permille: Option<u32>,
}

/// What the video chains of scenes and items, and since 0.66 the output stage's, add to
/// each frame the engine draws, as the current render plan schedules them: a gauge, not a
/// running total.
///
/// A scene with an enabled video filter is composited once per frame into a
/// canvas-sized layer, however many places show it, and each enabled filter then draws
/// one pass into a layer of its own. An item with an enabled effect is drawn into one
/// layer the size of its box plus the effects' outset, and each enabled effect then
/// draws one pass into a layer of its own. An item placed in two scenes counts once for
/// each. A filter of a kind the engine doesn't draw is bypassed and not counted. Every
/// layer is `Rgba16Float`, 8 bytes a pixel. Not counted: a source's own filters,
/// the scenes a `scene_mask` reads, and the canvas-sized layer a nested
/// scene without a chain is drawn into for an item with effects that shows it (it takes
/// the place of the layer the scene would be drawn into anyway).
///
/// The output stage (0.66) is counted for the running outputs only, as it runs only
/// when an output's frame is drawn, and as each output's frames are drawn since it
/// started: a video filter or mix set on a running output counts from its next start,
/// as it draws from then, and a virtual camera is drawn as the program. A mix that a
/// running output gets through a master or output video chain is drawn once per frame
/// into a canvas-sized layer (one layer and one pass, however many outputs get it), the
/// master chain runs once over it, and the own chain of each output that started with
/// one runs once after that; each enabled filter of either
/// draws one pass into a layer of its own. Not counted: the pass that fits the result
/// into each output's frame, which every output frame draws with or without a stage.
///
/// A missing field parses as 0, so a field added later can be left out by an older
/// sender (R-API-001). Unknown fields are ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct ChainCost {
    /// Scenes whose video chain runs each frame.
    pub scene_chains: u32,
    /// The offscreen layers those chains draw into: each scene's composite and one per
    /// filter.
    pub scene_layers: u32,
    /// The GPU passes those chains draw: each scene's composite and one per filter.
    pub scene_passes: u32,
    /// Items whose effects run each frame, once for each scene that draws the item.
    pub item_effects: u32,
    /// The offscreen layers those effects draw into: each item's box and one per
    /// effect.
    pub item_layers: u32,
    /// The GPU passes those effects draw: each item's box and one per effect.
    pub item_passes: u32,
    /// The texture memory of every layer counted here, the output stage's included
    /// (0.66), in bytes.
    pub layer_bytes: u64,
    /// The output stage's video chains that run each frame (0.66): the master chain
    /// once for each mix a running output gets through it, and each running output's
    /// own.
    pub stage_chains: u32,
    /// The offscreen layers the output stage draws into (0.66): each staged mix's
    /// canvas-sized layer and one per filter. Their bytes are in `layer_bytes`.
    pub stage_layers: u32,
    /// The GPU passes the output stage draws (0.66): each staged mix's composite into
    /// its layer and one per filter.
    pub stage_passes: u32,
}

/// One running output's live stats in a `stats.tick` (0.57): what it has sent and lost
/// since its `output.start`, its bitrate and its health.
///
/// The counts are running totals for this run of the output: they start at 0 on each
/// `output.start`, and a client that misses a tick subtracts the last one it did see.
/// `kbps` and `health` are gauges the engine works out from its own previous samples, so
/// they don't depend on the client seeing every tick.
///
/// Every field but `output_id` may be missing and parses as 0 (or `waiting`), so a
/// field added later can be left out by an older sender (R-API-001). Unknown fields are
/// ignored.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
pub struct OutputStatsInfo {
    /// The output.
    pub output_id: OutputId,
    /// Milliseconds since the engine received this run's `output.start`, on its
    /// monotonic clock: it includes opening the destination and starting the pipeline.
    /// It keeps counting while the output reconnects.
    #[serde(default)]
    pub uptime_ms: u64,
    /// Encoded bytes, video and audio, the output has handed to its muxer this run,
    /// left out while its live link is down: the publish target drops what it is handed
    /// then, and counts it in `dropped_packets`.
    #[serde(default)]
    pub bytes: u64,
    /// Video frames the output has handed to its muxer this run, left out like `bytes`
    /// while its live link is down.
    #[serde(default)]
    pub frames: u64,
    /// What the output sent over the last four seconds, in kilobits a second (bytes
    /// times 8 over the milliseconds since the sample four seconds back, or since the
    /// run's first sample while it is younger), so a keyframe's burst doesn't swing it
    /// (over the last tick's interval before 0.176). 0 on the first tick of a run
    /// that hasn't sent anything yet.
    #[serde(default)]
    pub kbps: u32,
    /// Video frames the output lost this run: frames its video encoder dropped (its
    /// input queue was full or it was busy), and encoded frames dropped on their way to
    /// this output because it fell behind. An encoder session that two outputs share
    /// counts its drops for each.
    #[serde(default)]
    pub dropped_frames: u64,
    /// Other encoded packets the output lost this run: audio packets that it fell
    /// behind on, packets the muxer refused or a stop's drain gave up on, and what the
    /// publish target dropped while its link was down.
    #[serde(default)]
    pub dropped_packets: u64,
    /// How the output is doing over the last ten seconds.
    #[serde(default)]
    pub health: OutputHealth,
}

/// How a running output is doing, from its own drops and link over the last ten
/// seconds: the share of its video frames lost there, and whether its live link is up.
/// Serialized as a snake_case string.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OutputHealth {
    /// It hasn't sent a video frame yet: it is connecting, or its encoder is starting.
    #[default]
    Waiting,
    /// Nothing lost in the last ten seconds.
    Good,
    /// Something lost in the last ten seconds, but under 2% of its video frames.
    Fair,
    /// 2% or more of its video frames lost in the last ten seconds, or its live link is
    /// down and reconnecting.
    Poor,
    /// A value this version doesn't know, from a newer server.
    #[serde(other)]
    Other,
}

/// Running totals of frames and packets the pipeline has dropped since the engine
/// started (R-RT-004).
///
/// Each field sums one kind of drop across every stage that counts it. A stage that
/// does not count that kind contributes nothing. Totals only grow: a client computes
/// an interval by subtracting the previous tick.
///
/// Silence a stage inserts to cover a gap (an audio underrun, a device gap, encoder
/// gap-fill) is not a drop and is not included.
///
/// A missing field parses as 0, so a counter added in a later minor version can be left
/// out by an older sender (R-API-001). Unknown fields are ignored.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct DropCounts {
    /// Video frames a capture replaced that the canvas could have shown: it repeated the
    /// capture's last frame beside them. A capture faster than the canvas replaces frames
    /// the canvas could never show, and those are not counted.
    pub capture_frames: u64,
    /// Audio frames dropped before the mixer consumed them: a device ring that
    /// overwrote unread frames, frames that arrived after the mixer had passed them,
    /// and frames the mixer skipped because it fell behind the clock.
    pub audio_frames: u64,
    /// Render ticks the render loop skipped to catch up with the media clock.
    pub render_ticks: u64,
    /// Video frames dropped before an encoder accepted them (its input queue was full,
    /// or the encoder was busy).
    pub encode_frames: u64,
    /// Audio blocks dropped before an encoder accepted them (its input queue was full,
    /// or the encoder was busy).
    pub encode_blocks: u64,
    /// Encoded packets dropped handing a stream to an output: a subscriber that fell
    /// behind, or the output's own queue.
    pub output_packets: u64,
}

impl DropCounts {
    /// The field-wise sum, saturating at [`u64::MAX`] rather than wrapping.
    #[must_use]
    pub fn saturating_add(self, other: Self) -> Self {
        Self {
            capture_frames: self.capture_frames.saturating_add(other.capture_frames),
            audio_frames: self.audio_frames.saturating_add(other.audio_frames),
            render_ticks: self.render_ticks.saturating_add(other.render_ticks),
            encode_frames: self.encode_frames.saturating_add(other.encode_frames),
            encode_blocks: self.encode_blocks.saturating_add(other.encode_blocks),
            output_packets: self.output_packets.saturating_add(other.output_packets),
        }
    }
}

/// The lifecycle state of an output.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OutputState {
    /// Not running.
    Stopped,
    /// Started and connecting or initializing.
    Starting,
    /// Running: streaming, recording or feeding the virtual camera.
    Active,
    /// Lost its connection and is retrying.
    Reconnecting,
    /// Stopping: flushing and disconnecting.
    Stopping,
    /// Stopped because of an error. Since 0.217 `output.state_changed` and
    /// `output.status` say why, in `reason`; the engine's log has it too.
    Failed,
}

#[cfg(test)]
mod tests {
    use super::Event;
    use serde_json::json;

    #[test]
    fn unknown_events_from_a_newer_server_parse() {
        let parsed = serde_json::from_value::<Event>(json!({"type": "future.event", "fps": 60}));
        assert_eq!(parsed.ok(), Some(Event::Unknown));
    }

    #[test]
    fn stats_tick_roundtrips_its_running_totals() {
        let event = Event::StatsTick {
            seq: 3,
            drops: super::DropCounts {
                capture_frames: 2,
                audio_frames: 5,
                render_ticks: 1,
                encode_frames: 4,
                encode_blocks: 6,
                output_packets: 7,
            },
            load: Some(super::EngineLoad {
                elapsed_ms: 2_000,
                program_frames: 120,
                cpu_ms: Some(150),
                cpus: 8,
                gpu_permille: Some(415),
            }),
            chains: Some(super::ChainCost {
                scene_chains: 1,
                scene_layers: 2,
                scene_passes: 2,
                item_effects: 1,
                item_layers: 3,
                item_passes: 3,
                layer_bytes: 99_532_800,
                stage_chains: 1,
                stage_layers: 2,
                stage_passes: 2,
            }),
            outputs: Vec::new(),
        };
        let value = serde_json::to_value(&event).expect("serializes");
        assert_eq!(
            value,
            json!({
                "type": "stats.tick",
                "seq": 3,
                "drops": {
                    "capture_frames": 2,
                    "audio_frames": 5,
                    "render_ticks": 1,
                    "encode_frames": 4,
                    "encode_blocks": 6,
                    "output_packets": 7,
                },
                "load": {
                    "elapsed_ms": 2000,
                    "program_frames": 120,
                    "cpu_ms": 150,
                    "cpus": 8,
                    "gpu_permille": 415,
                },
                "chains": {
                    "scene_chains": 1,
                    "scene_layers": 2,
                    "scene_passes": 2,
                    "item_effects": 1,
                    "item_layers": 3,
                    "item_passes": 3,
                    "layer_bytes": 99_532_800u64,
                    "stage_chains": 1,
                    "stage_layers": 2,
                    "stage_passes": 2,
                }
            })
        );
        let parsed = serde_json::from_value::<Event>(value).expect("parses");
        assert_eq!(parsed, event);
    }

    /// A tick from a peer with fewer (or more) counters than this version still parses:
    /// missing ones read as 0 and unknown ones are ignored (R-API-001).
    #[test]
    fn stats_tick_with_missing_or_extra_counters_parses() {
        let parsed = serde_json::from_value::<Event>(json!({
            "type": "stats.tick",
            "seq": 4,
            "drops": {"capture_frames": 2, "future_frames": 9}
        }))
        .expect("parses");
        assert_eq!(
            parsed,
            Event::StatsTick {
                seq: 4,
                drops: super::DropCounts {
                    capture_frames: 2,
                    ..super::DropCounts::default()
                },
                load: None,
                chains: None,
                outputs: Vec::new(),
            }
        );
    }

    /// A tick with a partial `load`, or one whose host can't read CPU time or GPU use,
    /// parses, and a load with neither leaves `cpu_ms` and `gpu_permille` out (R-API-001).
    #[test]
    fn stats_tick_load_fields_are_optional() {
        let parsed = serde_json::from_value::<Event>(json!({
            "type": "stats.tick",
            "seq": 5,
            "drops": {},
            "load": {"elapsed_ms": 1000, "future": 1}
        }))
        .expect("parses");
        let load = super::EngineLoad {
            elapsed_ms: 1000,
            ..super::EngineLoad::default()
        };
        assert_eq!(
            parsed,
            Event::StatsTick {
                seq: 5,
                drops: super::DropCounts::default(),
                load: Some(load),
                chains: None,
                outputs: Vec::new(),
            }
        );
        assert_eq!(
            serde_json::to_value(load).expect("serializes"),
            json!({"elapsed_ms": 1000, "program_frames": 0, "cpus": 0})
        );
    }

    /// A tick with a partial `chains` parses, missing counts reading as 0, and a tick
    /// without one leaves it out (R-API-001).
    #[test]
    fn stats_tick_chain_cost_is_optional() {
        let parsed = serde_json::from_value::<Event>(json!({
            "type": "stats.tick",
            "seq": 5,
            "drops": {},
            "chains": {"item_effects": 2, "future_layers": 1}
        }))
        .expect("parses");
        assert_eq!(
            parsed,
            Event::StatsTick {
                seq: 5,
                drops: super::DropCounts::default(),
                load: None,
                chains: Some(super::ChainCost {
                    item_effects: 2,
                    ..super::ChainCost::default()
                }),
                outputs: Vec::new(),
            }
        );
        let without = Event::StatsTick {
            seq: 6,
            drops: super::DropCounts::default(),
            load: None,
            chains: None,
            outputs: Vec::new(),
        };
        let value = serde_json::to_value(&without).expect("serializes");
        assert_eq!(value.get("chains"), None);
        assert_eq!(value.get("outputs"), None);
    }

    /// A tick's per-output stats round-trip, and one from a peer with fewer (or more)
    /// fields, or a health this version doesn't know, still parses (R-API-001).
    #[test]
    fn stats_tick_output_stats_roundtrip_and_tolerate_peers() {
        let event = Event::StatsTick {
            seq: 7,
            drops: super::DropCounts::default(),
            load: None,
            chains: None,
            outputs: vec![super::OutputStatsInfo {
                output_id: crate::OutputId::new("out_1"),
                uptime_ms: 61_000,
                bytes: 45_750_000,
                frames: 3_660,
                kbps: 6_000,
                dropped_frames: 3,
                dropped_packets: 1,
                health: super::OutputHealth::Fair,
            }],
        };
        let value = serde_json::to_value(&event).expect("serializes");
        assert_eq!(
            value["outputs"],
            json!([{
                "output_id": "out_1",
                "uptime_ms": 61_000,
                "bytes": 45_750_000,
                "frames": 3_660,
                "kbps": 6_000,
                "dropped_frames": 3,
                "dropped_packets": 1,
                "health": "fair",
            }])
        );
        assert_eq!(
            serde_json::from_value::<Event>(value).expect("parses"),
            event
        );
        let parsed = serde_json::from_value::<Event>(json!({
            "type": "stats.tick",
            "seq": 8,
            "drops": {},
            "outputs": [{"output_id": "out_2", "kbps": 12, "health": "superb", "future": 1}]
        }))
        .expect("parses");
        let Event::StatsTick { outputs, .. } = parsed else {
            panic!("a stats.tick");
        };
        assert_eq!(
            outputs,
            vec![super::OutputStatsInfo {
                output_id: crate::OutputId::new("out_2"),
                uptime_ms: 0,
                bytes: 0,
                frames: 0,
                kbps: 12,
                dropped_frames: 0,
                dropped_packets: 0,
                health: super::OutputHealth::Other,
            }]
        );
    }
}
