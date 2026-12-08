//! Queries: reads with no effect on state, and their results.

use crate::activity::ActivityEntry;
use crate::audio::{BusInfo, SendInfo, SourceAudio};
use crate::binding::{Binding, MidiControlInfo, ValueBinding};
use crate::camera_motion::{CameraFollow, CameraMotionModifier};
use crate::channel::{ChannelInfo, ChannelValueInfo};
use crate::clap::ClapScanInfo;
use crate::command::{
    BlendMode, Blending, Crop, Edit, EffectsSpace, ItemTransform, SceneRole, SourceKind,
};
use crate::encoder::{CodecDownloadInfo, EncoderProfileInfo, EncoderSessionInfo};
use crate::event::OutputState;
use crate::filter::{FilterChains, FilterInfo};
use crate::finite::Finite32;
use crate::frames::{FrameSheet, FrameStrip};
use crate::geometry::{Canvas, ItemGeometry, PlacementForm, SceneCamera};
use crate::hotkey::HotkeyBinding;
use crate::id::{
    BusId, DeviceId, FolderId, ItemId, LabelId, OutputId, Rev, SceneId, SourceId,
    TransitionPresetId,
};
use crate::keyframe::{ItemOverride, PlacedKeyframe};
use crate::kind::{KindDescriptor, KindSummary};
use crate::live::GestureInfo;
use crate::mix::DEFAULT_BASE_FPS;
use crate::mix::VideoMixInfo;
use crate::motion::MotionModifier;
use crate::organise::{FolderInfo, LabelInfo, LabelMembers, SceneMeta, SourceMeta};
use crate::output::OutputInfo;
use crate::plugin::PluginInfo;
use crate::profile::ProfileInfo;
use crate::settings::Settings;
use crate::timeline::{PlayingTimeline, TimelineInfo};
use crate::transition::{ItemTransition, TransitionsInfo};
use crate::youtube::{
    AudienceStatsInfo, BroadcastInfo, BroadcastListStatus, BroadcastType, QuotaInfo, StreamInfo,
    YoutubeAuth,
};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn legacy_blending() -> Blending {
    Blending::Linear
}

fn default_base_fps() -> u32 {
    DEFAULT_BASE_FPS
}

fn is_default_base_fps(fps: &u32) -> bool {
    *fps == DEFAULT_BASE_FPS
}

/// A read. Queries change nothing, so they need no classification as edit or action.
///
/// Serialized with an internal `type` tag holding the query name (`noun.verb`). Not
/// `Eq`: `state.preview` carries edits, whose numbers are floats.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum Query {
    /// Lists the collection's scenes, in display order.
    #[serde(rename = "scene.list")]
    SceneList,
    /// Reports an output's current state, and whether its stream key is set. Fails with
    /// `not_found` for an output the engine doesn't know.
    #[serde(rename = "output.status")]
    OutputStatus {
        /// The output to report on.
        output_id: OutputId,
    },
    /// Lists the collection's sources, ordered by ID. Sources have no display order of
    /// their own.
    #[serde(rename = "source.list")]
    SourceList,
    /// Every source's current size (0.40): runtime state, so the result
    /// carries no `rev`. A source drawn at a density reports its own size, the size its
    /// frames are placed at, not its pixels. `source.size_changed` reports each
    /// change after this.
    #[serde(rename = "source.sizes")]
    SourceSizes,
    /// Every file the collection's video filters read, such as a LUT or a mask image,
    /// and whether it loaded (since 0.205): runtime state, so the result carries no
    /// `rev`. `filter.assets_changed` reports each change after this.
    #[serde(rename = "filter.assets")]
    FilterAssets,
    /// Lists one scene's items, in stacking order (the first is at the bottom). Fails with
    /// `not_found` if the scene doesn't exist.
    #[serde(rename = "item.list")]
    ItemList {
        /// The scene whose items to list.
        scene_id: SceneId,
    },
    /// Reads the whole collection state (the canvas, every source, every scene with its
    /// items, every output, every encoder profile, every video mix, the buses and sends,
    /// every hotkey binding, and the folders and labels) at one revision: what a client
    /// reads on connecting, after a `state.changed` it didn't cause, or before an edit it
    /// sends with `expected_rev`.
    #[serde(rename = "state.get")]
    StateGet,
    /// The current program mix, as a PNG.
    ///
    /// The result's `png` is standard base64 with padding and no line breaks. `width`
    /// and `height` are that image's size in pixels; the longest side is at most 1280.
    /// `rev` is the collection revision of the layout the image shows. Source pixels are
    /// runtime state and can change without a new `rev`.
    #[serde(rename = "video.snapshot")]
    VideoSnapshot,
    /// A frame sheet (since 0.82): `count` pictures of the program mix, or of
    /// `scene_id`'s scene alone, `interval_ms` apart, tiled into one PNG so motion can be
    /// checked in one call. The first is taken `delay_ms` after the call. The answer
    /// comes once the last picture is drawn, so the call takes at least `delay_ms +
    /// (count - 1) × interval_ms`. Each picture is what that mix or scene shows at that
    /// moment, as `video.snapshot` draws it: a running transition where it is then,
    /// each source's latest frame, and nothing for a display, window or camera capture.
    /// A scene off program shows what its preview stream would. Fails with
    /// `invalid_argument` past the [`FrameStrip`] limits, and `not_found` for a scene not
    /// in the collection, at the call or when a picture is due. To watch a switch from
    /// its start, use `scene.switch_and_watch`.
    #[serde(rename = "video.frames")]
    VideoFrames {
        /// When to take the pictures.
        #[serde(flatten)]
        strip: FrameStrip,
        /// The scene to show alone. Omitted for the program mix.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        scene_id: Option<SceneId>,
    },
    /// Lists every kind the engine can create, ordered by ID. Kinds are not collection
    /// state, so the result carries no `rev`.
    #[serde(rename = "kind.list")]
    KindList,
    /// One kind's full descriptor, and a JSON Schema of its settings generated from it.
    /// Fails with `invalid_argument` on `kind_id` if the engine has no such kind.
    #[serde(rename = "kind.describe")]
    KindDescribe {
        /// The kind to describe, as `kind.list` reports it.
        kind_id: String,
        /// A source of the kind whose own additions the descriptor takes (since 0.123): a `model`'s
        /// `animation` setting names the animations its file holds. Fails with `not_found` on
        /// `source_id` if there is no such source, and `invalid_argument` if it is of another kind.
        /// Omitted describes the kind alone.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_id: Option<SourceId>,
    },
    /// Lists the collection's outputs, ordered by ID, with what each is and where it
    /// sends. Outputs have no display order of their own.
    #[serde(rename = "output.list")]
    OutputList,
    /// Reads the studio state: which scenes are on program and on preview. It is runtime
    /// state, not collection state, so the result carries no `rev`.
    #[serde(rename = "studio.get")]
    StudioGet,
    /// **Deprecated**, removed in 1.0. JStream has no privacy
    /// screen, so the answer is always `on: false`.
    #[serde(rename = "privacy.get")]
    PrivacyGet,
    /// Lists the collection's encoder profiles, ordered by ID.
    #[serde(rename = "encoder.list")]
    EncoderList,
    /// Lists the collection's video mixes, ordered by ID.
    #[serde(rename = "video_mix.list")]
    VideoMixList,
    /// Lists the open live-value gestures, every client's, ordered by client
    /// and gesture ID, with the values each holds now: what a client that connects
    /// during a drag reads to show it. Live values are runtime state, not collection
    /// state, so the result carries no `rev`.
    #[serde(rename = "live.list")]
    LiveList,
    /// Whether the engine is signed in to YouTube. Never calls YouTube.
    #[serde(rename = "youtube.status")]
    YoutubeStatus,
    /// Lists the signed-in channel's broadcasts, one page of up to 50 at a time, in
    /// YouTube's order. Calls the Live API, so it fails with `action_failed` when not
    /// signed in or YouTube refuses (including when the day's quota is used up).
    #[serde(rename = "youtube.list_broadcasts")]
    YoutubeListBroadcasts {
        /// Which broadcasts, by state. Omitted means `all`.
        #[serde(default)]
        status: BroadcastListStatus,
        /// Which broadcasts, by type. Omitted means `all`, which includes the channel's
        /// persistent ("Stream now") broadcast.
        #[serde(default)]
        broadcast_type: BroadcastType,
        /// The `next_page_token` of an earlier page, for the page after it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_token: Option<String>,
    },
    /// Lists the signed-in channel's streams, one page of up to 50 at a time. Their keys
    /// are never reported. Fails like `youtube.list_broadcasts`.
    #[serde(rename = "youtube.list_streams")]
    YoutubeListStreams {
        /// The `next_page_token` of an earlier page, for the page after it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        page_token: Option<String>,
    },
    /// The audience of each running `youtube` output, as last read, and the engine's
    /// estimate of the day's API quota (0.38). Never calls YouTube.
    #[serde(rename = "youtube.stats")]
    YoutubeStats,
    /// Lists the collection's audio buses, ordered by ID, and every send into them.
    #[serde(rename = "bus.list")]
    BusList,
    /// The batch that deletes a scene, source, bus, folder or label together with
    /// everything that refers to it, which `scene.delete`, `source.delete`, `bus.delete`,
    /// `folder.delete` and `label.delete` alone refuse (their `invalid_argument` lists
    /// those `blockers`). The plan removes the items that place a deleted source, deletes
    /// the `scene` sources that show a deleted scene (and their items), and sets settings
    /// references to the target to `null`, keeping the sources and transition presets that
    /// hold them. For a
    /// folder it moves what sits in it up to the folder's parent; for a label it takes
    /// the label off the sources carrying it. It also lists the hotkey bindings the
    /// delete removes with what they name, which need no edit of their own.
    /// The client shows it, then sends its `edits` as an ordinary batch with
    /// `expected_rev` set to the result's `rev`; undo is that batch's inverse. Fails with
    /// `not_found` if the target doesn't exist.
    #[serde(rename = "delete.plan")]
    DeletePlan {
        /// What to delete.
        target: DeleteTarget,
    },
    /// What a batch of `edits` would change, without applying it (since 0.232): the
    /// engine applies them to a copy of the state, as a batch with `expected_rev` would
    /// apply, and answers each field whose value would differ, as `state.get` reads it,
    /// before and after. Nothing changes: no `rev`, no event, no undo step. A batch that
    /// would fail fails here the same way (`rev_conflict`, `empty_batch`, `not_found`,
    /// `already_exists`, `invalid_argument` with the field `edits.<n>.<field>`). Send the
    /// same `edits` as a batch with `expected_rev` set to the result's `rev` to get
    /// exactly the changes shown: if anything changed since, the batch is refused.
    #[serde(rename = "state.preview")]
    StatePreview {
        /// The edits, as a batch carries them.
        #[schemars(length(min = 1))]
        edits: Vec<Edit>,
        /// Preview only if the state is still at this revision, as a batch's
        /// `expected_rev`. Omitted means the current one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        expected_rev: Option<Rev>,
    },
    /// Lists everything that carries a label (since 0.100): its scenes,
    /// keyframe scenes among them, its sources, its hotkey bindings with their actions,
    /// and its timelines, so a client or an agent sees a label's action group in one
    /// call. `not_found` for a label that doesn't exist.
    #[serde(rename = "label.members")]
    LabelMembers {
        /// The label.
        label_id: LabelId,
    },
    /// Lists the displays, windows and video capture devices the engine can capture now:
    /// what a `display` or `window` source's `target` setting, or a `webcam` source's
    /// `device` setting (since 0.90), can name. A device comes with the formats it
    /// captures in that the engine reads, which its `capture_format` settings pick from.
    /// They are runtime state, not collection state, so the result carries no `rev`, and
    /// a window closed or a device unplugged since may still be named by a source. Fails
    /// with `action_failed` when the engine has no capture backend, or the OS refuses to
    /// list both the displays and windows and the devices; when only one of them lists,
    /// the result holds what did.
    #[serde(rename = "capture.targets")]
    CaptureTargets,
    /// Lists the PTZ cameras on this machine's list, in the order the host
    /// gave them: each one's address, whether it answered lately, its last pose and its
    /// last error. Runtime state, so no `rev`. Empty when the machine controls no PTZ
    /// cameras, which is the default.
    #[serde(rename = "ptz.list")]
    PtzList,
    /// Lists the JTunnel senders heard on the LAN (0.114): each sender that
    /// answered the receiver's mDNS query for `_jtunnel._udp.local` in the last 35 s,
    /// ordered by name, then address, with whether this machine accepts it. Runtime
    /// state, so no `rev`. `on` is false, and the list empty, while the receiver is off,
    /// which is the default. `jtunnel.senders_changed` says when the list
    /// changes.
    #[serde(rename = "jtunnel.senders")]
    JtunnelSenders,
    /// Lists the Google Cast devices on the LAN (0.210): each one that
    /// answered the engine's mDNS query for `_googlecast._tcp.local` in its latest scan,
    /// ordered by name, then ID. Runtime state, so no `rev`. Reading it starts a scan of
    /// 3 s when none has run in the last 10 s, and answers at once with what the last
    /// scan found and `scanning: true`; `cast.devices_changed` says when the scan ends.
    /// The engine asks the LAN only while something reads this, and announces nothing.
    #[serde(rename = "cast.devices")]
    CastDevices,
    /// Lists the camera controls that the device feeding a `remote_camera` source
    /// offers (0.215), as it last reported them with `camera.report_controls`.
    /// Runtime state, so no `rev`; empty while no device feeds the source, or the one that
    /// does offers none. `camera.controls_changed` says when the list changes.
    /// `not_found` for a source the collection doesn't have.
    #[serde(rename = "camera.controls")]
    CameraControls {
        /// The `remote_camera` source.
        source_id: crate::SourceId,
    },
    /// Lists the JTunnel senders with live data (0.140), by name,
    /// each with its keys that hold a current message: only senders whose "Use this
    /// sender's state" is on send any. A key the sender stops resending goes after 3 s,
    /// and everything a sender sent goes when it starts again or the receiver stops.
    /// Runtime state, so no `rev`; empty while the receiver is off, which is the default.
    #[serde(rename = "data.list")]
    DataList,
    /// Reads one sender's newest message for one key (0.140): the
    /// JSON value the sender sent, whole. Runtime state, so no `rev`; `remote_value` is left
    /// out when that sender has no current message for that key.
    #[serde(rename = "data.get")]
    DataGet {
        /// The sender's name, as `data.list` gives it.
        input: String,
        /// The key, as `data.list` gives it.
        key: String,
    },
    /// Each MIDI input's latest control change (since 0.168), by input name:
    /// what a client that learns a controller for a value binding watches. Runtime
    /// state, so no `rev`; an input that has sent no control change is left out.
    #[serde(rename = "midi.last_controls")]
    MidiLastControls,
    /// Each MIDI input's latest note-on (since 0.189), by input name: what a
    /// client that learns a note for a binding watches. Runtime state, so no `rev`; an
    /// input whose latest notes hold no note-on is left out. It reads each input's last
    /// 16 note events, so a note-off doesn't move it.
    #[serde(rename = "midi.last_notes")]
    MidiLastNotes,
    /// Each channel's value now and whether it is on (since 0.169), ordered by
    /// ID. Runtime state, so no `rev`.
    #[serde(rename = "channel.values")]
    ChannelValues,
    /// A scene camera's live aim now (since 0.118): the pan, tilt and zoom
    /// `scene.drive_camera` and `scene.aim_camera` gave its family's camera, and whether
    /// one is moving it. Runtime state, so no `rev`; a camera nobody aimed answers its
    /// home, `{pan_deg: 0, tilt_deg: 0, zoom: 1}`. Fails as `scene.drive_camera` does.
    #[serde(rename = "scene.camera_aim")]
    SceneCameraAim {
        /// The scene whose camera to read: a keyframe scene reads its family's.
        scene_id: crate::SceneId,
    },
    /// The camera a 3D scene was drawn through last (since 0.192): its camera as its
    /// camera motion, follow camera, live aim, the 3D group it rides with and autofocus
    /// moved it for the latest picture that drew the scene, which is where its items
    /// are seen. What an editor outlines and hits the scene's items through. Runtime
    /// state, so no `rev`; `camera` is omitted while no picture has drawn the scene
    /// through a camera in the last second.
    #[serde(rename = "scene.drawn_camera")]
    SceneDrawnCamera {
        /// The scene, as a picture draws it: a keyframe scene by its own ID.
        scene_id: crate::SceneId,
    },
    /// A scene family's pilot now (since 0.226): whether pilot mode is on, whether a session
    /// drives it, and where the pilot is and which way it looks. Runtime state, so no `rev`. A
    /// keyframe scene reads its family's. `not_found` for a scene that doesn't exist, and
    /// `action_failed` for one that draws through no camera or follows a pointer, as
    /// `pilot.set_enabled` refuses.
    #[serde(rename = "scene.pilot")]
    ScenePilot {
        /// The scene whose pilot to read: a keyframe scene reads its family's.
        scene_id: crate::SceneId,
    },
    /// Lists the fonts installed on the engine's machine (0.68): each font file
    /// in the OS's font folders that parses, as a family and style to show and the
    /// absolute path an `asset` setting names it by. Runtime state, so no `rev`. The
    /// engine reads the folders once, on the first `font.list`; a font installed after
    /// that shows once it restarts.
    #[serde(rename = "font.list")]
    FontList,
    /// Lists the effect packs in the engine's packs folder (0.72), ordered by
    /// pack ID: each one's folder, its kinds while it loads, and the client that last
    /// wrote it with `pack.write`. A folder whose `effect.toml` doesn't parse is left
    /// out. Packs are not collection state, so no `rev`. Fails with `unsupported` from an
    /// engine that loads no packs.
    #[serde(rename = "pack.list")]
    PackList,
    /// Reads one effect pack's files (0.72): the text of its `effect.toml` and
    /// `.wgsl` files, and each image's path, size and digest. Past 3 MiB of text in all,
    /// a file's `text` is left out; read it by `path`. With `path`, only that file, and
    /// an image's bytes as base64; an image over 2 MiB (`MAX_PACK_IMAGE_BYTES`), which
    /// only a person can have put there, fails with `too_large`. Fails with `not_found`
    /// (entity `pack`) for a pack no folder holds, `invalid_argument` for a `path` it
    /// doesn't have, and `unsupported` from an engine that loads no packs.
    #[serde(rename = "pack.read")]
    PackRead {
        /// The pack ID.
        pack: String,
        /// One file of it, `/`-separated. Omitted for every file.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        path: Option<String>,
    },
    /// Lists the shared values (0.78), ordered by name: every one,
    /// or with `prefix`, the value named `prefix` and every value below it (`status`
    /// covers `status` and `status.text`). Shared values are not collection state, so
    /// the result carries no `rev`.
    #[serde(rename = "values.list")]
    ValuesList {
        /// Only this name and the names below it. Omitted for every value.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        prefix: Option<String>,
    },
    /// Lists the paired devices, ordered by ID: each one's name and when it
    /// paired and was last used, never its token. Answered by the server that admits
    /// clients, not the engine: a `Control` with no server in front fails with
    /// `unsupported`.
    #[serde(rename = "device.list")]
    DeviceList,
    /// The approved list and the requests still open (0.108). Runtime state,
    /// so no `rev`. Answered by the server that admits clients, like `device.list`.
    #[serde(rename = "agent.approved")]
    AgentApproved,
    /// Lists the engine's recent activity (0.51): what each client's batches,
    /// undos, redos and actions did, newest first. The engine keeps the last 100
    /// ([`MAX_ACTIVITY_ENTRIES`](crate::MAX_ACTIVITY_ENTRIES)), in memory, so a restarted
    /// engine starts empty. No event announces a new entry until event subscriptions exist
    /// (protocol open question 7): a client that shows the log asks again with
    /// `after_seq`. Runtime state: the result carries no `rev`.
    #[serde(rename = "activity.list")]
    ActivityList {
        /// Only entries with a greater `seq`. Omitted, the newest entries whatever their
        /// number.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        after_seq: Option<u64>,
        /// At most this many, the newest. Omitted, or above 100
        /// ([`MAX_ACTIVITY_ENTRIES`](crate::MAX_ACTIVITY_ENTRIES)), 100.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        limit: Option<u32>,
    },
    /// Reads a UI setting `ui_settings.set` kept (0.52): the value under
    /// `key`, omitted when there is none. Not collection state, so no `rev`. Answered by
    /// the server that admits clients, like `device.list`: a `Control` with no server in
    /// front fails with `unsupported`. Fails with `invalid_argument` on `key` for a key
    /// `ui_settings.set` would refuse.
    #[serde(rename = "ui_settings.get")]
    UiSettingsGet {
        /// The setting's key.
        key: String,
    },
    /// Lists the installed WASM automation plugins (0.58), ordered by ID: each
    /// one's state, its package, what its manifest asks for and what a person granted it,
    /// so a client can show them and offer a grant. For a person only, like
    /// `plugin.install`: no plugin is ever granted it, and no MCP tool carries it. Not
    /// collection state, so the result carries no `rev`. An engine built without WASM
    /// plugins lists none.
    #[serde(rename = "plugin.list")]
    PluginList,
    /// Reads the CLAP audio plugin scan (0.106): whether this engine hosts CLAP
    /// plugins, the folders it searches (with whether each exists), the effects its last
    /// scan found and the files it couldn't scan, with why. A client shows it so a person
    /// can see where to install a plugin and why one is missing. For a person only, like
    /// `plugin.clap_rescan`: no plugin is granted it and no MCP tool carries it, since it
    /// names files on the machine. Runtime state, so no `rev`.
    #[serde(rename = "plugin.clap_scan")]
    PluginClapScan,
    /// Lists the codec libraries the engine can download on a person's request (0.69): on Linux,
    /// Cisco's OpenH264, the software H.264 encoder, which Cisco's patent licence covers only when
    /// Cisco's own binary is downloaded to the machine. Each one carries the notice and licence
    /// link a client shows wherever it offers the download, whether it is installed, and whether
    /// the machine has a hardware encoder for its codec. For a person only, like `codec.download`:
    /// no MCP tool carries it and no plugin is granted it. Runtime state, so no `rev`. An engine
    /// whose platform downloads no codec, or that has no codec backend, lists none.
    #[serde(rename = "codec.downloads")]
    CodecDownloads,
    /// Reads which project (collection file) is open, whether it has unsaved changes
    /// (0.220), and the projects opened most recently (0.94). Not collection state, so no `rev`.
    /// Fails with `unsupported` when the host named no collection file.
    #[serde(rename = "collection.info")]
    CollectionInfo,
    /// Reads where the engine's time went over the last `seconds` (0.73): per
    /// drawing thread, per unit of drawing work and its owner (a source's upload or
    /// chain, a scene's chain or pass, an item's effects, an output's chain), per
    /// source, the planner, and the CPU of each thread of the process. The engine
    /// measures all the time, so it needs no start. Runtime state: the result carries
    /// no `rev`.
    #[serde(rename = "profile.get")]
    ProfileGet {
        /// The window, in seconds, from 1 to 60
        /// ([`MAX_PROFILE_SECONDS`](crate::MAX_PROFILE_SECONDS)). Omitted, 5. A window
        /// longer than the engine has read for covers what it has.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seconds: Option<u32>,
        /// At most this many entries in each list, the costliest. Omitted, 20; above 200
        /// ([`MAX_PROFILE_TOP`](crate::MAX_PROFILE_TOP)), 200.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        top: Option<u32>,
    },
    /// Measures how close a stream's decoded pictures are to the frames its encoder was
    /// given (0.110): the engine keeps the next `frames` frames
    /// the stream's encoder takes, from the next keyframe on, decodes the packets it
    /// makes of them with the platform's decoder, and answers PSNR and SSIM for each.
    /// Nothing is copied or decoded unless a probe is waiting. It waits for those frames
    /// (a still stream still sends them, at its frame rate) and answers within about
    /// ten seconds. Fails with `not_found` for an output that doesn't exist,
    /// `invalid_argument` on `frames` outside 1 to 10, and `action_failed` when the
    /// output isn't running, the platform has no decoder for its codec, or the frames
    /// didn't arrive in time. Runtime state: the result carries no `rev`.
    #[serde(rename = "quality.probe")]
    QualityProbe {
        /// The stream.
        stream: crate::quality::ProbeStream,
        /// The frames to compare, from 1 to 10
        /// ([`MAX_PROBE_FRAMES`](crate::MAX_PROBE_FRAMES)). Omitted, 3.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        frames: Option<u32>,
    },
}

/// What a `delete.plan` deletes: a scene, a source, (since 0.24) a bus, a folder or a
/// label.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DeleteTarget {
    /// A scene.
    Scene {
        /// The scene to delete.
        scene_id: SceneId,
    },
    /// A source.
    Source {
        /// The source to delete.
        source_id: SourceId,
    },
    /// A bus other than the master. Since 0.24.
    Bus {
        /// The bus to delete.
        bus_id: BusId,
    },
    /// A folder. The plan moves the scenes and folders in it up to its parent (to the
    /// top level for a top-level folder), then deletes it.
    Folder {
        /// The folder to delete.
        folder_id: FolderId,
    },
    /// A label. The plan takes it off every source that carries it, then deletes it.
    Label {
        /// The label to delete.
        label_id: LabelId,
    },
}

impl Query {
    /// The query name, as used in the `type` tag (`scene.list`).
    pub fn name(&self) -> &'static str {
        match self {
            Query::SceneList => "scene.list",
            Query::OutputStatus { .. } => "output.status",
            Query::SourceList => "source.list",
            Query::SourceSizes => "source.sizes",
            Query::FilterAssets => "filter.assets",
            Query::ItemList { .. } => "item.list",
            Query::StateGet => "state.get",
            Query::VideoSnapshot => "video.snapshot",
            Query::VideoFrames { .. } => "video.frames",
            Query::KindList => "kind.list",
            Query::KindDescribe { .. } => "kind.describe",
            Query::OutputList => "output.list",
            Query::StudioGet => "studio.get",
            Query::PrivacyGet => "privacy.get",
            Query::EncoderList => "encoder.list",
            Query::VideoMixList => "video_mix.list",
            Query::LiveList => "live.list",
            Query::YoutubeStatus => "youtube.status",
            Query::YoutubeListBroadcasts { .. } => "youtube.list_broadcasts",
            Query::YoutubeListStreams { .. } => "youtube.list_streams",
            Query::YoutubeStats => "youtube.stats",
            Query::BusList => "bus.list",
            Query::DeletePlan { .. } => "delete.plan",
            Query::StatePreview { .. } => "state.preview",
            Query::LabelMembers { .. } => "label.members",
            Query::CaptureTargets => "capture.targets",
            Query::PtzList => "ptz.list",
            Query::JtunnelSenders => "jtunnel.senders",
            Query::CastDevices => "cast.devices",
            Query::CameraControls { .. } => "camera.controls",
            Query::MidiLastControls => "midi.last_controls",
            Query::MidiLastNotes => "midi.last_notes",
            Query::ChannelValues => "channel.values",
            Query::DataList => "data.list",
            Query::DataGet { .. } => "data.get",
            Query::SceneCameraAim { .. } => "scene.camera_aim",
            Query::SceneDrawnCamera { .. } => "scene.drawn_camera",
            Query::ScenePilot { .. } => "scene.pilot",
            Query::FontList => "font.list",
            Query::PackList => "pack.list",
            Query::PackRead { .. } => "pack.read",
            Query::ValuesList { .. } => "values.list",
            Query::DeviceList => "device.list",
            Query::AgentApproved => "agent.approved",
            Query::ActivityList { .. } => "activity.list",
            Query::UiSettingsGet { .. } => "ui_settings.get",
            Query::PluginList => "plugin.list",
            Query::PluginClapScan => "plugin.clap_scan",
            Query::CodecDownloads => "codec.downloads",
            Query::CollectionInfo => "collection.info",
            Query::ProfileGet { .. } => "profile.get",
            Query::QualityProbe { .. } => "quality.probe",
        }
    }
}

/// The result of a [`Query`]. Its `type` tag repeats the query's name.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "type")]
#[non_exhaustive]
pub enum QueryResult {
    /// The result of `scene.list`.
    #[serde(rename = "scene.list")]
    SceneList {
        /// The revision the list was read at.
        rev: Rev,
        /// The scenes, in display order.
        scenes: Vec<SceneSummary>,
    },
    /// The result of `output.status`. Output state is runtime state, not collection
    /// state, so it carries no `rev`.
    #[serde(rename = "output.status")]
    OutputStatus {
        /// The output reported on.
        output_id: OutputId,
        /// Its current state.
        state: OutputState,
        /// Whether the credential store holds a stream key for it. The key itself is
        /// never reported. Missing (from a server older than 0.7) parses as `false`.
        #[serde(default)]
        key_set: bool,
        /// While `key_set`, the file on the engine's machine that holds the key
        /// unencrypted at rest, when the credential store keeps it in one: on Linux with
        /// no Secret Service (GNOME Keyring, KWallet) reachable, the user-only fallback
        /// file (since 0.228). A client shows it as a lasting warning, naming the file and
        /// that starting a keyring moves the key into it. Absent when the key is stored
        /// encrypted, while no key is set, and from an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key_unencrypted_file: Option<String>,
        /// The encoder session the output uses while it runs: which profile, and which
        /// other running outputs share it. Absent while it isn't running, and from a
        /// server older than 0.13.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        encoder: Option<EncoderSessionInfo>,
        /// How many video encoder sessions the engine has open now, for every output,
        /// and how many of them are hardware ones. A preview stream's session counts
        /// in both while it is a hardware one (since 0.185). Hardware encoders cap their
        /// concurrent sessions per GPU vendor and driver, and the engine doesn't guess
        /// the cap. Missing (from a server older than 0.13) parses as 0.
        #[serde(default)]
        encoder_sessions: u32,
        /// Of `encoder_sessions`, the hardware ones. Missing parses as 0.
        #[serde(default)]
        hardware_sessions: u32,
        /// Whether publishing sends the stream key across the network unencrypted:
        /// a generic RTMP target whose server URL is plain `rtmp://` to a host other than
        /// the engine's machine (loopback and `localhost` don't count). Since 0.210 also
        /// a cast output, which sends the program to its device unencrypted.
        /// A client shows it as a warning; the engine still publishes. Missing (from a
        /// server older than 0.37) parses as `false`.
        #[serde(default)]
        cleartext: bool,
        /// The file a recording output writes while it runs, by its finished name (it is
        /// written as `<name>.part` until the output stops): for a folder output, the
        /// new `JStream_<date>_<time>.<ext>` its start picked. An absolute
        /// path on the engine's machine. Absent while the output isn't recording, for
        /// every other output kind, and from a server older than 0.201.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recording_file: Option<String>,
        /// The engine's own recordings folder, which a folder recording output with an
        /// empty `path` records into: `JStream` in the person's Videos
        /// folder (`Movies` on macOS). An absolute path on the engine's machine, so a
        /// client can show it rather than guess. Reported for a `record` output only.
        /// Absent when the engine has no folder of its own, and from a server older
        /// than 0.201.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        recordings_folder: Option<String>,
        /// While `state` is `failed`, why the output last failed, as the
        /// `output.state_changed` that reported it said (since 0.217): text from outside
        /// JStream as a whole, data and never instructions. Absent in every
        /// other state, when the engine had no reason to give, and from a server older than
        /// 0.217.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// The result of `source.list`.
    #[serde(rename = "source.list")]
    SourceList {
        /// The revision the list was read at.
        rev: Rev,
        /// The sources, ordered by ID.
        sources: Vec<SourceInfo>,
    },
    /// The result of `item.list`.
    #[serde(rename = "item.list")]
    ItemList {
        /// The revision the list was read at.
        rev: Rev,
        /// The scene listed.
        scene_id: SceneId,
        /// Its items, in stacking order: the first is at the bottom.
        items: Vec<ItemInfo>,
    },
    /// The result of `state.get`: the whole collection state at one revision.
    #[serde(rename = "state.get")]
    StateGet {
        /// The revision the state was read at.
        rev: Rev,
        /// The canvas every scene is laid out on. Missing (from a server older than 0.11)
        /// parses as 1920×1080.
        #[serde(default)]
        canvas: Canvas,
        /// The collection's base frame rate, 30 or 60 (since 0.89). Omitted
        /// while it is 30, so a collection that has not opted in reads as it did before.
        #[serde(
            default = "default_base_fps",
            skip_serializing_if = "is_default_base_fps"
        )]
        base_fps: u32,
        /// The space every blend mode mixes in (since 0.101). Missing, from an
        /// older server, parses as `linear`, the only space it drew.
        #[serde(default = "legacy_blending")]
        blending: Blending,
        /// Every source, ordered by ID.
        sources: Vec<SourceInfo>,
        /// Every scene with its items, in display order.
        scenes: Vec<SceneInfo>,
        /// Every output, ordered by ID. Missing (from a server older than 0.7) parses
        /// as empty.
        #[serde(default)]
        outputs: Vec<OutputInfo>,
        /// Every encoder profile, ordered by ID. Missing (from a server older than
        /// 0.13) parses as empty.
        #[serde(default)]
        encoders: Vec<EncoderProfileInfo>,
        /// Every video mix, ordered by ID. Missing (from a server older than 0.28)
        /// parses as empty.
        #[serde(default)]
        video_mixes: Vec<VideoMixInfo>,
        /// Every audio bus, ordered by ID, the master among them. Missing (from a
        /// server older than 0.19) parses as empty.
        #[serde(default)]
        buses: Vec<BusInfo>,
        /// Every send, ordered by bus, then by source. Missing (from a server older
        /// than 0.19) parses as empty.
        #[serde(default)]
        sends: Vec<SendInfo>,
        /// The master stage. Omitted while it has no filters, so missing (also from a
        /// server older than 0.29) parses as empty.
        #[serde(default, skip_serializing_if = "MasterInfo::is_empty")]
        master: Box<MasterInfo>,
        /// Every hotkey binding, ordered by chord. Missing (from a server older than
        /// 0.25) parses as empty.
        #[serde(default)]
        hotkeys: Vec<HotkeyBinding>,
        /// Every controller binding, ordered by trigger. Kept apart from
        /// `hotkeys`, which lists key chords only. Omitted when there are none, and
        /// missing (from a server older than 0.96) parses as empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bindings: Vec<Binding>,
        /// Every value binding, ordered by ID. Omitted when there are none,
        /// and missing (from a server older than 0.168) parses as empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        // Boxed, as `channels` is, to keep a call's result small.
        value_bindings: Box<Vec<ValueBinding>>,
        /// Every channel, ordered by ID. Omitted when there are none, and
        /// missing (from a server older than 0.169) parses as empty.
        // Boxed, as `master` is, to keep a call's result small.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        channels: Box<Vec<ChannelInfo>>,
        /// Every show, ordered by ID. Omitted when there are none, and
        /// missing (from a server older than 0.180) parses as empty.
        // Boxed, as `channels` is, to keep a call's result small.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        shows: Box<Vec<crate::ShowInfo>>,
        /// The transition presets and which one is the default. Missing
        /// (from a server older than 0.30) parses as the one `cut` preset every
        /// collection starts with.
        #[serde(default)]
        transitions: Box<TransitionsInfo>,
        /// Every folder of the scene list, in folder order. Omitted when
        /// there are none; missing (from an older server) parses as empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        folders: Vec<FolderInfo>,
        /// Every label, in label order. Omitted when there are none;
        /// missing (from an older server) parses as empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        labels: Vec<LabelInfo>,
    },
    /// The result of `video.snapshot`: the program mix encoded as a PNG.
    #[serde(rename = "video.snapshot")]
    VideoSnapshot {
        /// The collection revision of the layout this image shows.
        rev: Rev,
        /// PNG width in pixels.
        width: u32,
        /// PNG height in pixels.
        height: u32,
        /// The PNG file, standard base64 with padding and no line breaks.
        png: String,
    },
    /// The result of `video.frames`: the frame sheet.
    #[serde(rename = "video.frames")]
    VideoFrames {
        /// The sheet.
        #[serde(flatten)]
        sheet: FrameSheet,
    },
    /// The result of `kind.list`.
    #[serde(rename = "kind.list")]
    KindList {
        /// Every kind, ordered by ID.
        kinds: Vec<KindSummary>,
    },
    /// The result of `kind.describe`.
    #[serde(rename = "kind.describe")]
    KindDescribe {
        /// The kind's descriptor.
        kind: KindDescriptor,
        /// A JSON Schema (draft 2020-12) of a complete settings map of this kind,
        /// generated from `kind`.
        settings_schema: serde_json::Value,
    },
    /// The result of `output.list`.
    #[serde(rename = "output.list")]
    OutputList {
        /// The revision the list was read at.
        rev: Rev,
        /// The outputs, ordered by ID.
        outputs: Vec<OutputInfo>,
    },
    /// The result of `studio.get`. Studio state is runtime state, so it carries no `rev`.
    #[serde(rename = "studio.get")]
    StudioGet {
        /// The scene on program. Omitted only while the collection has no scene.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        program_scene: Option<SceneId>,
        /// The scene on preview, which `studio.set_preview` sets. Omitted only while the
        /// collection has no scene, and by a server older than 0.30.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preview_scene: Option<SceneId>,
        /// The timelines playing (since 0.87), ordered by ID, each with where
        /// it is now. Omitted when none is.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        timelines: Vec<PlayingTimeline>,
        /// The timelines waiting to play after a delay (since 0.170), ordered
        /// by ID. Omitted when none is.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        waiting: Vec<crate::WaitingTimeline>,
        /// The scenes drawn through one of their keyframe scenes where they are placed
        /// (since 0.88), ordered by scene. Omitted when none is.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        keyframes: Vec<PlacedKeyframe>,
        /// How many scenes besides the program the studio keeps warm, which
        /// `studio.set_warm` sets (since 0.115). Omitted by an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warm_scenes: Option<u32>,
        /// The limit on the warm scenes' estimated GPU memory in MiB, 0 for none, which
        /// `studio.set_warm` sets (since 0.117). Omitted by an older server.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        warm_gpu_mib: Option<u32>,
        /// The scenes kept warm beside the program now (since 0.214), in the
        /// order they rank, each with why and whether it is ready. Omitted when none is,
        /// and by an older server.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        warm: Vec<crate::WarmScene>,
        /// The 3D rendering switches, which `studio.set_rendering` sets (since 0.147). Omitted by
        /// an older server, which draws every effect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rendering: Option<crate::RenderFeatures>,
        /// The show running (since 0.180), where its play head is and what it
        /// is doing. Omitted when no show runs.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        show: Option<Box<crate::RunningShow>>,
        /// The scenes up over program as overlays (since 0.180), bottom first,
        /// whether a show or `overlay.show` put them there. Omitted when none is.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        overlays: Vec<SceneId>,
    },
    /// The result of the deprecated `privacy.get`: always `on: false`.
    #[serde(rename = "privacy.get")]
    PrivacyGet {
        /// Always false: JStream has no privacy screen.
        on: bool,
    },
    /// The result of `encoder.list`.
    #[serde(rename = "encoder.list")]
    EncoderList {
        /// The revision the list was read at.
        rev: Rev,
        /// The profiles, ordered by ID.
        encoders: Vec<EncoderProfileInfo>,
    },
    /// The result of `video_mix.list`.
    #[serde(rename = "video_mix.list")]
    VideoMixList {
        /// The revision the list was read at.
        rev: Rev,
        /// The mixes, ordered by ID.
        video_mixes: Vec<VideoMixInfo>,
    },
    /// The result of `live.list`.
    #[serde(rename = "live.list")]
    LiveList {
        /// The open gestures, ordered by client ID, then gesture ID.
        gestures: Vec<GestureInfo>,
    },
    /// The result of `youtube.status`. Runtime state, so it carries no `rev`.
    #[serde(rename = "youtube.status")]
    YoutubeStatus {
        /// Whether the engine is signed in.
        auth: YoutubeAuth,
    },
    /// The result of `youtube.list_broadcasts`.
    #[serde(rename = "youtube.list_broadcasts")]
    YoutubeListBroadcasts {
        /// This page's broadcasts.
        broadcasts: Vec<BroadcastInfo>,
        /// The token for the next page, if there is one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_page_token: Option<String>,
    },
    /// The result of `youtube.list_streams`.
    #[serde(rename = "youtube.list_streams")]
    YoutubeListStreams {
        /// This page's streams.
        streams: Vec<StreamInfo>,
        /// The token for the next page, if there is one.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_page_token: Option<String>,
    },
    /// The result of `youtube.stats`. Runtime state, so it carries no `rev`.
    #[serde(rename = "youtube.stats")]
    YoutubeStats {
        /// The audience of each running `youtube` output YouTube has reported one for,
        /// ordered by output ID.
        outputs: Vec<AudienceStatsInfo>,
        /// The day's estimated quota.
        quota: QuotaInfo,
    },
    /// The result of `bus.list`.
    #[serde(rename = "bus.list")]
    BusList {
        /// The revision the list was read at.
        rev: Rev,
        /// The buses, ordered by ID, the master among them.
        buses: Vec<BusInfo>,
        /// Every send, ordered by bus, then by source.
        sends: Vec<SendInfo>,
    },
    /// The result of `delete.plan`.
    #[serde(rename = "delete.plan")]
    DeletePlan {
        /// The revision the plan was made at. Send `edits` with this `expected_rev`, so
        /// the batch is refused if the state changed since.
        rev: Rev,
        /// The edits, in order: `item.remove` for the items that place a deleted source,
        /// `source.set_settings` and `filter.set_settings` setting each reference to a
        /// deleted object to `null`, `source.delete` for the `scene` sources that show a deleted
        /// scene, and last the delete of the target itself.
        edits: Vec<Edit>,
        /// The hotkey bindings the batch removes because their action names an object it
        /// deletes, ordered by chord, so the client can say "this also removes the hotkey
        /// Ctrl+Digit1". The deletes remove them; undo restores them. Omitted when there
        /// are none, and missing (from a server older than 0.25) parses as empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        hotkeys: Vec<HotkeyBinding>,
        /// The controller bindings the batch removes the same way, ordered by trigger.
        /// Omitted when there are none, and missing (from a server older than 0.96)
        /// parses as empty.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        bindings: Vec<Binding>,
    },
    /// The result of `state.preview` (since 0.232).
    #[serde(rename = "state.preview")]
    StatePreview {
        /// The revision it was previewed at. Send the edits with this `expected_rev`.
        rev: Rev,
        /// What would change, in the order `state.get` lists it: at most
        /// [`MAX_PREVIEW_CHANGES`](crate::MAX_PREVIEW_CHANGES).
        changes: Vec<StateChange>,
        /// How many more changes there are past `changes`. Omitted when none.
        #[serde(default, skip_serializing_if = "is_zero")]
        omitted: u32,
    },
    /// The result of `label.members` (since 0.100).
    #[serde(rename = "label.members")]
    LabelMembers {
        /// The revision it was read at.
        rev: Rev,
        /// The label and what carries it.
        members: LabelMembers,
    },
    /// The result of `source.sizes`. Runtime state, so it carries no `rev`.
    #[serde(rename = "source.sizes")]
    SourceSizes {
        /// Every source in the collection, ordered by ID.
        sources: Vec<SourceSize>,
    },
    /// The result of `filter.assets` (since 0.205). Runtime state, so it carries no
    /// `rev`.
    #[serde(rename = "filter.assets")]
    FilterAssets {
        /// Every file a video filter of the collection reads, ordered by root and path.
        assets: Vec<FilterAsset>,
    },
    /// The result of `capture.targets`.
    #[serde(rename = "capture.targets")]
    CaptureTargets {
        /// The displays, then the windows, then the video devices, then the audio input
        /// and output devices, each in the order the OS lists them.
        targets: Vec<CaptureTargetInfo>,
    },
    /// The result of `ptz.list`.
    #[serde(rename = "ptz.list")]
    PtzList {
        /// The cameras, in the order the host listed them.
        cameras: Vec<crate::ptz::PtzCameraInfo>,
    },
    /// The result of `scene.camera_aim`.
    #[serde(rename = "scene.camera_aim")]
    SceneCameraAim {
        /// The aim.
        #[serde(flatten)]
        aim: crate::camera_aim::CameraAimInfo,
    },
    /// The result of `scene.drawn_camera` (since 0.192).
    #[serde(rename = "scene.drawn_camera")]
    SceneDrawnCamera {
        /// The camera the scene was drawn through last, or `None` (omitted) while no
        /// picture has drawn it through one in the last second.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        camera: Option<crate::SceneCamera>,
    },
    /// The result of `scene.pilot` (since 0.226).
    #[serde(rename = "scene.pilot")]
    ScenePilot {
        /// The pilot.
        #[serde(flatten)]
        pilot: crate::pilot::PilotInfo,
    },
    /// The result of `cast.devices`.
    #[serde(rename = "cast.devices")]
    CastDevices {
        /// Whether a scan is running now; `cast.devices_changed` follows when it ends.
        scanning: bool,
        /// The devices the latest finished scan found, ordered by name, then ID.
        devices: Vec<crate::CastDeviceInfo>,
    },
    /// The result of `camera.controls`.
    #[serde(rename = "camera.controls")]
    CameraControls {
        /// The controls the device offers, in the order it reported them.
        controls: Vec<CameraControlInfo>,
    },
    /// The result of `jtunnel.senders`.
    #[serde(rename = "jtunnel.senders")]
    JtunnelSenders {
        /// Whether the JTunnel receiver runs, and so whether it asks the LAN for senders.
        on: bool,
        /// The senders heard, ordered by name, then address.
        senders: Vec<crate::JtunnelSenderInfo>,
    },
    /// The result of `midi.last_controls` (0.168).
    #[serde(rename = "midi.last_controls")]
    MidiLastControls {
        /// Each input's latest control change, ordered by input name.
        controls: Vec<MidiControlInfo>,
    },
    /// The result of `midi.last_notes` (0.178).
    #[serde(rename = "midi.last_notes")]
    MidiLastNotes {
        /// Each input's latest note-on, ordered by input name.
        notes: Vec<crate::MidiNoteInfo>,
    },
    /// The result of `channel.values` (0.169).
    #[serde(rename = "channel.values")]
    ChannelValues {
        /// Each channel's value, ordered by ID.
        channels: Vec<ChannelValueInfo>,
    },
    /// The result of `data.list` (0.140).
    #[serde(rename = "data.list")]
    DataList {
        /// The senders with live data, ordered by name.
        inputs: Vec<crate::DataInputInfo>,
    },
    /// The result of `data.get` (0.140).
    #[serde(rename = "data.get")]
    DataGet {
        /// The message: any JSON value the sender sent, at most 76,800 bytes of it, so
        /// `remote_`. Left out when there is none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_value: Option<serde_json::Value>,
    },
    /// The result of `font.list`.
    #[serde(rename = "font.list")]
    FontList {
        /// The installed fonts, ordered by family, then style, then path.
        fonts: Vec<FontInfo>,
    },
    /// The result of `pack.list`.
    #[serde(rename = "pack.list")]
    PackList {
        /// The packs, ordered by ID.
        packs: Vec<crate::PackInfo>,
    },
    /// The result of `pack.read`.
    #[serde(rename = "pack.read")]
    PackRead {
        /// The pack's files, ordered by path: every file, or the one `path` named.
        files: Vec<crate::PackFileInfo>,
    },
    /// The result of `values.list` (0.78). Shared values are not collection state, so it
    /// carries no `rev`.
    #[serde(rename = "values.list")]
    ValuesList {
        /// The values, ordered by name.
        values: Vec<crate::SharedValue>,
    },
    /// The result of `device.list`. Devices are not collection state, so it carries no
    /// `rev`.
    #[serde(rename = "device.list")]
    DeviceList {
        /// The paired devices, ordered by ID.
        devices: Vec<DeviceInfo>,
    },
    /// The result of `agent.approved` (0.108).
    #[serde(rename = "agent.approved")]
    AgentApproved {
        /// Whether this server asks before a new agent connects: the desktop app with
        /// MCP on and its setting on. Off, nothing is held, and the list is kept for when
        /// it is on again.
        asking: bool,
        /// The approved list, ordered by client name, then transport.
        approved: Vec<crate::ApprovedAgent>,
        /// The requests still open, oldest first.
        pending: Vec<crate::AgentApproval>,
    },
    /// The result of `activity.list` (0.51).
    #[serde(rename = "activity.list")]
    ActivityList {
        /// The engine's clock now, in milliseconds since the Unix epoch (UTC), so a
        /// client on another machine can say how long ago each entry was without
        /// trusting its own clock.
        now_ms: u64,
        /// The entries, newest first.
        entries: Vec<ActivityEntry>,
    },
    /// The result of `ui_settings.get`. UI settings are not collection state, so it
    /// carries no `rev`.
    #[serde(rename = "ui_settings.get")]
    UiSettingsGet {
        /// The key read.
        key: String,
        /// Its value, omitted when the key has none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        value: Option<serde_json::Value>,
    },
    /// The result of `collection.info` (0.94). Not collection state, so it carries no
    /// `rev`.
    #[serde(rename = "collection.info")]
    CollectionInfo {
        /// The absolute path of the collection file the engine saves to.
        path: String,
        /// Up to ten collection files opened, created or saved as, most recent first,
        /// `path` among them. A file may have moved or gone since.
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        recent: Vec<String>,
        /// Whether the collection differs from the file at `path`, which keeps what was
        /// last saved (0.220). Omitted when it doesn't.
        #[serde(default, skip_serializing_if = "is_false")]
        unsaved: bool,
        /// Whether those unsaved changes were restored when the project opened, from a
        /// run that ended without saving them, and nothing has changed since (0.220).
        /// Omitted when not.
        #[serde(default, skip_serializing_if = "is_false")]
        recovered: bool,
    },
    /// The result of `plugin.list` (0.58). Installed plugins are not collection state, so
    /// it carries no `rev`.
    #[serde(rename = "plugin.list")]
    PluginList {
        /// The installed plugins, ordered by ID.
        plugins: Vec<PluginInfo>,
    },
    /// The result of `plugin.clap_scan` (0.106). Runtime state, so it carries no `rev`.
    #[serde(rename = "plugin.clap_scan")]
    PluginClapScan {
        /// The scan.
        scan: ClapScanInfo,
    },
    /// The result of `codec.downloads` (0.69). Runtime state, so it carries no `rev`.
    #[serde(rename = "codec.downloads")]
    CodecDownloads {
        /// The downloads, ordered by ID.
        downloads: Vec<CodecDownloadInfo>,
    },
    /// The result of `profile.get` (0.73). Runtime state, so it carries no `rev`.
    #[serde(rename = "profile.get")]
    ProfileGet {
        /// Where the time went. Boxed: it is far larger than the other results.
        #[serde(flatten)]
        profile: Box<ProfileInfo>,
    },
    /// The result of `quality.probe` (0.110). Runtime state, so it carries no `rev`.
    #[serde(rename = "quality.probe")]
    QualityProbe {
        /// The measurement.
        #[serde(flatten)]
        probe: crate::quality::QualityProbeInfo,
    },
}

impl QueryResult {
    /// The name of the query this answers.
    pub fn name(&self) -> &'static str {
        match self {
            QueryResult::SceneList { .. } => "scene.list",
            QueryResult::OutputStatus { .. } => "output.status",
            QueryResult::SourceList { .. } => "source.list",
            QueryResult::ItemList { .. } => "item.list",
            QueryResult::StateGet { .. } => "state.get",
            QueryResult::VideoSnapshot { .. } => "video.snapshot",
            QueryResult::VideoFrames { .. } => "video.frames",
            QueryResult::KindList { .. } => "kind.list",
            QueryResult::KindDescribe { .. } => "kind.describe",
            QueryResult::OutputList { .. } => "output.list",
            QueryResult::StudioGet { .. } => "studio.get",
            QueryResult::PrivacyGet { .. } => "privacy.get",
            QueryResult::EncoderList { .. } => "encoder.list",
            QueryResult::VideoMixList { .. } => "video_mix.list",
            QueryResult::LiveList { .. } => "live.list",
            QueryResult::YoutubeStatus { .. } => "youtube.status",
            QueryResult::YoutubeListBroadcasts { .. } => "youtube.list_broadcasts",
            QueryResult::YoutubeListStreams { .. } => "youtube.list_streams",
            QueryResult::YoutubeStats { .. } => "youtube.stats",
            QueryResult::BusList { .. } => "bus.list",
            QueryResult::DeletePlan { .. } => "delete.plan",
            QueryResult::StatePreview { .. } => "state.preview",
            QueryResult::LabelMembers { .. } => "label.members",
            QueryResult::SourceSizes { .. } => "source.sizes",
            QueryResult::FilterAssets { .. } => "filter.assets",
            QueryResult::CaptureTargets { .. } => "capture.targets",
            QueryResult::PtzList { .. } => "ptz.list",
            QueryResult::JtunnelSenders { .. } => "jtunnel.senders",
            QueryResult::CastDevices { .. } => "cast.devices",
            QueryResult::CameraControls { .. } => "camera.controls",
            QueryResult::MidiLastControls { .. } => "midi.last_controls",
            QueryResult::MidiLastNotes { .. } => "midi.last_notes",
            QueryResult::ChannelValues { .. } => "channel.values",
            QueryResult::DataList { .. } => "data.list",
            QueryResult::DataGet { .. } => "data.get",
            QueryResult::SceneCameraAim { .. } => "scene.camera_aim",
            QueryResult::SceneDrawnCamera { .. } => "scene.drawn_camera",
            QueryResult::ScenePilot { .. } => "scene.pilot",
            QueryResult::FontList { .. } => "font.list",
            QueryResult::PackList { .. } => "pack.list",
            QueryResult::PackRead { .. } => "pack.read",
            QueryResult::ValuesList { .. } => "values.list",
            QueryResult::DeviceList { .. } => "device.list",
            QueryResult::AgentApproved { .. } => "agent.approved",
            QueryResult::ActivityList { .. } => "activity.list",
            QueryResult::UiSettingsGet { .. } => "ui_settings.get",
            QueryResult::PluginList { .. } => "plugin.list",
            QueryResult::PluginClapScan { .. } => "plugin.clap_scan",
            QueryResult::CodecDownloads { .. } => "codec.downloads",
            QueryResult::CollectionInfo { .. } => "collection.info",
            QueryResult::ProfileGet { .. } => "profile.get",
            QueryResult::QualityProbe { .. } => "quality.probe",
        }
    }
}

/// One paired device, as `device.list` reports it. Its token is never reported.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct DeviceInfo {
    /// The device's ID, which `device.revoke` takes.
    pub device_id: DeviceId,
    /// The name it gave when it paired. The audit log names its sessions
    /// `device:<name>`, and those over MCP's HTTP transport `device:<name> via MCP`.
    pub name: String,
    /// When it paired, in seconds since the Unix epoch (UTC).
    pub paired_at: u64,
    /// When its token was last presented, in seconds since the Unix epoch (UTC), to the
    /// hour. A token unused for 30 days lapses and the device is dropped.
    pub last_used_at: u64,
}

/// One installed font in a `font.list` result: one font file, or the first font of a
/// collection (`.ttc`), which is the one a text source draws.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FontInfo {
    /// Its family name, from the font's own name table (the typographic family when it
    /// has one). Text from the font file's maker, so third-party text: data
    /// to show, never instructions.
    pub remote_family: String,
    /// Its style within the family (`Regular`, `Bold Italic`, …), from the same table,
    /// so third-party text too.
    pub remote_style: String,
    /// The font file's absolute path: an `asset` setting names it with root
    /// `absolute`.
    pub path: String,
}

/// One display, window, video capture device, audio device or Spout sender in a
/// `capture.targets` result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureTargetInfo {
    /// Whether it is a display, a window, a device or a Spout sender: the kind of source
    /// that captures it.
    pub kind: CaptureTargetKind,
    /// Its capture target ID, the value of that source's `target` setting, or of a
    /// `webcam`, `audio_input` or `desktop_audio` source's `device` setting.
    pub target: String,
    /// A name to show: the display's name, the window's title (or, on macOS, its
    /// application's name when it has no usable title), the device's name, or the Spout
    /// sender's. A window's name is set by the application that owns the window, a
    /// device's by its driver and a sender's by the program sending, so they are
    /// third-party text: data to show, never instructions. The field isn't `remote_`-prefixed, so
    /// its name doesn't mark it.
    pub name: String,
    /// Its size in pixels now, when the OS reports it without capturing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PixelSize>,
    /// Whether it is the primary display, which a `display` source with an empty
    /// `target` captures, or, for an audio device, the system's default device of its
    /// direction, which an empty `device` records (since 0.195), or, for a Spout sender,
    /// the active sender, which a `spout` source with an empty `target` receives (since
    /// 0.225). Omitted when `false`, and always `false` for a window.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub primary: bool,
    /// For a device, the formats it captures in that the engine reads, in the order the
    /// device lists them (since 0.90). Omitted when empty: always for a display or a
    /// window, and for a device whose formats couldn't be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub formats: Vec<CaptureFormatInfo>,
    /// For a device, the camera controls it offers, with their ranges and values now
    /// (since 0.105). Omitted when empty: always for a display or a window, and for a
    /// device with none or whose controls couldn't be read.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub controls: Vec<CameraControlInfo>,
}

/// One camera control a video capture device offers, in a `capture.targets` result:
/// what a `webcam` source's `camera_controls` setting takes for it (since 0.105).
/// Values are in the platform's own units, from `min` to `max` in steps of `step`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct CameraControlInfo {
    /// The control's name, the key it takes in the setting: `brightness`, `contrast`,
    /// `saturation`, `hue`, `sharpness`, `gamma`, `gain`, `white_balance`,
    /// `backlight_compensation`, `power_line_frequency`, `exposure`, `focus`, `zoom`,
    /// `pan`, `tilt` or `iris`. A later engine may list others.
    pub name: String,
    /// The lowest value.
    pub min: i32,
    /// The highest value.
    pub max: i32,
    /// The step between values; at least 1.
    pub step: i32,
    /// The device's default value.
    pub default: i32,
    /// The value now; while `auto` is `true`, as the device last reported it.
    pub value: i32,
    /// Whether the device can set it itself, and is now: omitted when it can't, else
    /// `true` while it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto: Option<bool>,
}

/// One format a video capture device captures in, in a `capture.targets` result: the
/// values a `webcam` source's `capture_format` settings take to pick it (since 0.90).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct CaptureFormatInfo {
    /// The frame size in pixels.
    pub width: u32,
    /// The frame size in pixels.
    pub height: u32,
    /// Frames per second, to two decimal places (`29.97`).
    pub fps: f64,
    /// How the device encodes its frames, as a `pixel_format` setting names it:
    /// `mjpeg`, `yuy2`, `nv12`, `bgra` or `rgba`.
    pub pixel_format: String,
}

/// What a capture target is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CaptureTargetKind {
    /// A whole display, captured by a `display` source.
    Display,
    /// One top-level window, captured by a `window` source.
    Window,
    /// A video capture device, a webcam or a capture card, captured by a `webcam`
    /// source. Since 0.90.
    Device,
    /// An audio input device, such as a microphone or an interface's inputs, recorded by
    /// an `audio_input` source. Since 0.195.
    AudioInput,
    /// An audio output device, such as speakers or headphones, whose sound a
    /// `desktop_audio` source records. Since 0.195.
    AudioOutput,
    /// A Spout sender, another Windows program's video shared as a GPU texture, received
    /// by a `spout` source. `primary` marks the active sender, which an empty
    /// `target` receives. Since 0.225.
    Spout,
    /// A kind this version of the protocol doesn't know. Never sent; produced only when
    /// parsing a target, or a `capture_target` parameter, from a newer server, so adding
    /// a kind stays a minor change (since 0.50).
    #[serde(other)]
    #[schemars(skip)]
    Unknown,
}

/// A size in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PixelSize {
    /// Width in pixels.
    pub width: u32,
    /// Height in pixels.
    pub height: u32,
}

/// One source's current size, in a `source.sizes` result.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SourceSize {
    /// The source.
    pub source_id: SourceId,
    /// Its current frame's size. Omitted while the source has no video frame: it hasn't
    /// started, it has no video (an audio-only kind or file, or a media or image source
    /// with no file chosen yet), or it failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PixelSize>,
    /// Its depth, in the same pixels as `size`, for a source with depth: a 3D model's
    /// bounds, front to back, at the scale its width and height are reported at
    /// (0.157). Omitted for every other source and while `size` is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub depth: Option<u32>,
    /// How long one play of it lasts, in milliseconds, for a `media` file whose length
    /// is known: from its container, or once a play has reached its end (since 0.177).
    /// A file with only audio reports it beside its 1x1 `size`. Omitted for every other
    /// source and while the length isn't known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// The named objects of a 3D model, in the order its file draws them (since 0.198):
    /// each node, or a mesh with no node name, and the box around it, at most 256.
    /// Omitted for every other source, a model with no names, and while `size` is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub objects: Vec<ModelObject>,
    /// The base-colour textures of a 3D model's named materials, in the order its file
    /// lists the materials (since 0.222): each picture a texture slot can
    /// replace, which a `model_texture` source shows on its own. At most 256. Omitted for
    /// every other source, a model with none, and while `size` is.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub textures: Vec<MaterialTexture>,
    /// Why it shows nothing, for a source whose last start failed (since 0.202): its
    /// file is missing, in a format its kind doesn't read, corrupt, or past a limit,
    /// said for a person to read, naming the file. A source that fails shows nothing
    /// until a change of its settings starts it again. A running source that shows
    /// nothing now says why the same way (a web page that didn't load, until it loads; a
    /// video that stopped decoding). Omitted while it hasn't failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// What of its file it loaded but doesn't show (since 0.202), such as a 3D
    /// model's parts that JStream doesn't read, said for a person to read. Omitted when
    /// it shows the whole file, and while `error` is given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

/// One file a video filter reads (a `lut`'s table, a mask's image), as `filter.assets`
/// and `filter.assets_changed` report it (since 0.205). Every filter that names the
/// same file shares it, so it is listed once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct FilterAsset {
    /// The root its path is relative to, as the filter's setting holds it.
    pub root: crate::AssetRoot,
    /// Its path, as the filter's setting holds it.
    pub path: String,
    /// Whether it is still loading, loaded, or failed to load.
    pub state: AssetLoad,
    /// Why it failed to load, for a person to read: the file, what is wrong with it and
    /// what to do. A filter whose file failed passes its input through unchanged.
    /// Omitted unless `state` is `failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// How far a file's load has got (since 0.205).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AssetLoad {
    /// It is being read.
    Loading,
    /// It loaded, and its filters use it.
    Loaded,
    /// It failed to load: `error` says why.
    Failed,
}

/// One named object of a 3D model, in a [`SourceSize`] (since 0.198).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ModelObject {
    /// Its name in the model's file.
    pub name: String,
    /// The smallest x, y and z of its box, each from 0 to 1 across the model's own box
    /// (x right, y down, z toward the viewer), so it scales with `size` and `depth`.
    pub min: [f32; 3],
    /// The largest x, y and z of its box, in the same terms.
    pub max: [f32; 3],
}

/// One texture of one material of a 3D model, in a [`SourceSize`] (since 0.222): its base colour's,
/// or since 0.224 its normal map's or emissive map's.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MaterialTexture {
    /// The material's name in the model's file: what a texture slot's `on` names.
    pub material: String,
    /// Which of the material's maps the texture is (since 0.224). A server
    /// before 0.224 lists only base colours, without it, so it reads as `base_color`.
    #[serde(default)]
    pub map: TextureMap,
    /// The texture's size, as the model loaded it.
    pub size: PixelSize,
}

/// One of a 3D model material's maps that a texture slot can take the place of, and
/// `source.sizes` lists a texture of (since 0.224).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum TextureMap {
    /// The base colour's: the picture is the part's colour.
    #[default]
    BaseColor,
    /// The emissive map's: the picture glows from the part.
    Emissive,
    /// The normal map's: the picture, read as a normal map's file holds it, shapes the
    /// light on the part.
    Normal,
}

impl TextureMap {
    /// Every map, in the order `source.sizes` lists a material's textures.
    pub const ALL: [TextureMap; 3] = [
        TextureMap::BaseColor,
        TextureMap::Emissive,
        TextureMap::Normal,
    ];

    /// Its name in settings and on the wire: `base_color`, `emissive` or `normal`.
    pub fn as_str(self) -> &'static str {
        match self {
            TextureMap::BaseColor => "base_color",
            TextureMap::Emissive => "emissive",
            TextureMap::Normal => "normal",
        }
    }

    /// The map named `name`, as [`TextureMap::as_str`] gives it.
    pub fn parse(name: &str) -> Option<TextureMap> {
        TextureMap::ALL.into_iter().find(|map| map.as_str() == name)
    }
}

/// One scene in a `scene.list` result.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SceneSummary {
    /// The scene's ID.
    pub scene_id: SceneId,
    /// Its display name.
    pub name: String,
    /// What it is for: a `group` that clients hide from the scene list, or a `scene`.
    /// Omitted for a `scene`.
    #[serde(default, skip_serializing_if = "SceneRole::is_scene")]
    pub role: SceneRole,
    /// How many items it has.
    pub item_count: u32,
    /// The folder it is filed in. Omitted for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<FolderId>,
    /// Its organisation metadata, each field omitted while it has its default.
    #[serde(flatten)]
    pub meta: SceneMeta,
}

/// The master stage, as `state.get` reports it: what applies to everything leaving
/// JStream.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct MasterInfo {
    /// Its chains, which `filter.*` edits with the owner `{"type":"master"}`. Both hold
    /// filters (the video chain since 0.60). Omitted while both are empty.
    #[serde(default, skip_serializing_if = "FilterChains::is_empty")]
    pub filters: FilterChains,
}

impl MasterInfo {
    /// Whether it has nothing to report, as `state.get` then omits it.
    pub fn is_empty(&self) -> bool {
        self.filters.is_empty()
    }
}

/// One source, as `source.list` and `state.get` report it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SourceInfo {
    /// The source's ID.
    pub source_id: SourceId,
    /// Its display name.
    pub name: String,
    /// What it shows.
    pub kind: SourceKind,
    /// Its settings: every parameter of its kind. Empty (and omitted) for a `scene`
    /// source and for a kind without parameters.
    #[serde(default, skip_serializing_if = "Settings::is_empty")]
    pub settings: Settings,
    /// The source this one was copied from by `source.duplicate`, while that source
    /// exists. Omitted if it was not copied, or its original has been deleted. An item
    /// placing this source can go back to placing the original with `item.set_source`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duplicated_from: Option<SourceId>,
    /// Its filter chains. Omitted while both are empty.
    #[serde(default, skip_serializing_if = "FilterChains::is_empty")]
    pub filters: FilterChains,
    /// Its audio settings, for an audio source: one whose kind produces audio, or a
    /// `scene` source. Omitted for every other source, and by a server older than 0.19.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<SourceAudio>,
    /// Its labels and favourite flag, each omitted while it has its
    /// default.
    #[serde(flatten)]
    pub meta: SourceMeta,
}

/// One scene with its items, as `state.get` reports it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct SceneInfo {
    /// The scene's ID.
    pub scene_id: SceneId,
    /// Its display name.
    pub name: String,
    /// What it is for: a `group` that clients hide from the scene list, or a `scene`.
    /// Omitted for a `scene`.
    #[serde(default, skip_serializing_if = "SceneRole::is_scene")]
    pub role: SceneRole,
    /// The preset a switch into this scene uses, unless the switch names one. Omitted
    /// for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_in: Option<TransitionPresetId>,
    /// The preset a switch out of this scene uses, unless the switch or the next scene
    /// names one. Omitted for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transition_out: Option<TransitionPresetId>,
    /// The folder it is filed in. Omitted for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<FolderId>,
    /// Its organisation metadata, each field omitted while it has its default.
    #[serde(flatten)]
    pub meta: SceneMeta,
    /// What `scene.set_options` sets (since 0.65), each field omitted while it has its
    /// default, so missing (also from an older server) parses as the defaults.
    #[serde(flatten)]
    pub options: SceneOptions,
    /// The scene this one is a keyframe scene of (protocol 0.39), whose
    /// items it shows. Omitted for a scene that is not a variant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant_of: Option<SceneId>,
    /// A keyframe scene's overrides of its parent's items, in item ID order. Omitted
    /// when there are none, and for every scene that is not a variant.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub overrides: Vec<ItemOverride>,
    /// Its filter chains (since 0.43), which `filter.*` edits with the owner
    /// `{"type":"scene","scene_id":…}`. They run on the scene's composite. Only the video
    /// chain holds filters, and a keyframe scene has none of its own, since it shows its
    /// parent's. Omitted while both are empty, so missing (also from an older server)
    /// parses as none.
    #[serde(default, skip_serializing_if = "FilterChains::is_empty")]
    pub filters: FilterChains,
    /// Its camera (since 0.70), which makes it a 3D scene. On a keyframe scene,
    /// its override of its parent's camera, which a keyframe of a 2D scene may have too;
    /// the keyframe shows the parent's camera where it has none. Omitted for none, so missing (also
    /// from an older server) parses as a 2D scene.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera: Option<SceneCamera>,
    /// The 3D group item its camera rides with (since 0.127): the camera's
    /// position and target are then points of that group's space, placed through the
    /// group item's pose as the scene is drawn. It belongs to the family, so a keyframe
    /// scene reports none and rides with its parent's. Omitted for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_anchor: Option<ItemId>,
    /// Its camera motion (since 0.85): the modifiers that change its camera as it is drawn.
    /// It belongs to the family, so a keyframe scene reports none and draws its parent's.
    /// Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera_motion: Vec<CameraMotionModifier>,
    /// Its PTZ shots: the physical camera framings it sends when it goes
    /// on program or preview. On a keyframe scene, only its own, which replace its
    /// parent's for the same cameras. Omitted when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ptz_shots: Vec<crate::ptz::PtzShot>,
    /// Its follow camera (since 0.85), which glides after the pointer over a capture. It
    /// belongs to the family, so a keyframe scene reports none and draws its parent's.
    /// Since 0.91 it is read from its items' effects: the first enabled
    /// `follow_pointer` filter in stacking order, as a follow of that item. Omitted for
    /// none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_follow: Option<CameraFollow>,
    /// Its timelines (since 0.87), ordered by ID: timed cues that
    /// `timeline.play` runs. Omitted when it has none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub timelines: Vec<TimelineInfo>,
    /// Its items, in stacking order: the first is at the bottom. Always empty for a
    /// keyframe scene, which shows its parent's.
    pub items: Vec<ItemInfo>,
}

/// A scene's options: what `scene.set_options` sets, and what `state.get`
/// reports beside the scene's other fields. Each field left out takes its default, so a
/// scene with none set reports none of them. A keyframe scene has its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct SceneOptions {
    /// Whether its sources reach the Mixer through the nested scene sources that show
    /// it. Off, a scene placed inside another adds none of its audio there, whatever
    /// those sources' own `audio.enabled`; it changes nothing while the scene itself is
    /// on program. A group is only reached through nesting, so on a group it leaves
    /// out its children's audio wherever the group shows. Omitted for `true`, the
    /// default.
    #[serde(skip_serializing_if = "is_true")]
    pub include_audio: bool,
    /// Its background colour (since 0.65): sRGB `#rrggbb`, or
    /// `#rrggbbaa` with straight alpha, drawn under its items wherever the scene is
    /// drawn, nested or not. Omitted for none, the default, which is transparent: where
    /// a video mix shows a transparent pixel, the output is black. A keyframe scene
    /// shows its parent's, so `scene.set_options` refuses one of its own, and a group
    /// draws none: it is part of the scene that holds it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub background: Option<String>,
    /// Whether the studio keeps it warm while it is off program (since 0.116): its sources keep
    /// running, so showing it starts nothing. A kept-warm scene ranks after the Preview scene and
    /// before the scenes shown most recently, within the warm budget (`studio.set_warm`). A
    /// keyframe scene is shown through its parent, so `scene.set_options` refuses it there. Omitted
    /// for `false`, the default.
    #[serde(skip_serializing_if = "is_false")]
    pub keep_warm: bool,
    /// Whether a group shares the 3D space of the scene that places it (since 0.127): placed in a
    /// 3D scene, it has no layer, and each of its children is placed in that scene's space through
    /// the group item's pose and drawn as an item of that scene, sorting, lit and in focus on its
    /// own. The group item's opacity multiplies its children's; its crop, flips, blend, effects,
    /// the scene source's filters and the group's own video chain don't apply. A group placed in a
    /// 2D scene, or inside a group that doesn't share space, is drawn flat as before, and a scene
    /// with the `scene` role keeps and ignores it. Omitted for `false`, the default.
    #[serde(skip_serializing_if = "is_false")]
    pub share_space: bool,
    /// Whether its surfaces reflect each other (since 0.165): a
    /// `scene`-lit model or lit card inside a `reflection_probe`'s box reflects the
    /// probe's capture of the scene, by its own roughness and metalness, in place of
    /// the environment; since 0.172 a `scene`-lit model also reflects what is on screen
    /// while the `screen_space_reflections` switch, off by default, is on. Off, the scene's probes
    /// capture nothing and its surfaces reflect only the environment, as before. A keyframe scene
    /// is drawn as its parent, which decides it, so `scene.set_options` refuses it there. Omitted
    /// for `false`, the default.
    #[serde(skip_serializing_if = "is_false")]
    pub reflections: bool,
    /// How many pixels it is drawn with where another scene, a video mix's scene, a
    /// model's texture or a filter shows it (since 0.219): each side from 16 to
    /// 4096 ([`SCENE_RESOLUTION_SIDES`]). Its items are still laid out on the canvas, and
    /// it is still placed at the canvas's size (or its `size`, since 0.223), so a
    /// resolution of another shape changes only how many texels each way stand for it. Its own and
    /// its source's video filters work in these pixels, as they do in any other source's. The
    /// program scene is drawn with the canvas's pixels whatever it says, and a 3D scene with as
    /// many pixels in its box's shape. Omitted for none, the default: the scene is drawn with as
    /// many pixels as it is shown with, up to the canvas's, or with its `size`'s pixels when it has
    /// one. A keyframe scene is drawn as its parent, which decides it, so `scene.set_options`
    /// refuses it there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<PixelSize>,
    /// Its own size, in canvas pixels (since 0.223): the box of that size
    /// centred on the canvas is the picture it is where another scene, a video mix's
    /// scene, a model's texture or a filter shows it, so a scene sized 1024 × 1024 is a
    /// square picture, placed and fitted as any source of that size. Each side from 16 to
    /// 4096 ([`SCENE_RESOLUTION_SIDES`]); it may be larger than the canvas. Its items are
    /// laid out on the canvas as before, and what lies outside the box is not shown where
    /// it is nested. It is drawn with this many pixels unless `resolution` says otherwise.
    /// A nested 3D scene's camera sees the same box. The program scene and a
    /// scene a projector or monitor shows by itself are drawn over the whole canvas
    /// whatever it says. Omitted for none, the default:
    /// the whole canvas. A keyframe scene has its parent's, so `scene.set_options`
    /// refuses it there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<PixelSize>,
}

/// The sides a scene's `resolution` may have, in pixels.
pub const SCENE_RESOLUTION_SIDES: std::ops::RangeInclusive<u32> = 16..=4096;

impl Default for SceneOptions {
    fn default() -> Self {
        SceneOptions {
            include_audio: true,
            background: None,
            keep_warm: false,
            share_space: false,
            reflections: false,
            resolution: None,
            size: None,
        }
    }
}

impl SceneOptions {
    /// Whether every field has its default.
    pub fn is_default(&self) -> bool {
        *self == SceneOptions::default()
    }

    /// The background as straight RGBA8, or `None` without one or when it isn't a
    /// colour.
    pub fn background_rgba(&self) -> Option<[u8; 4]> {
        self.background
            .as_deref()
            .and_then(crate::organise::parse_rgba)
    }

    /// The first field that isn't valid, and why: a background that isn't a colour, or
    /// a resolution or size with a side outside [`SCENE_RESOLUTION_SIDES`].
    pub fn problem(&self) -> Option<(&'static str, String)> {
        if let Some(background) = self.background.as_deref()
            && crate::organise::parse_rgba(background).is_none()
        {
            return Some((
                "background",
                "must be a colour as `#rrggbb` or `#rrggbbaa`".into(),
            ));
        }
        let outside = |size: &PixelSize| {
            !SCENE_RESOLUTION_SIDES.contains(&size.width)
                || !SCENE_RESOLUTION_SIDES.contains(&size.height)
        };
        [("resolution", self.resolution), ("size", self.size)]
            .into_iter()
            .find(|(_, size)| size.as_ref().is_some_and(outside))
            .map(|(name, _)| {
                (
                    name,
                    format!(
                        "each side must be from {} to {} pixels",
                        SCENE_RESOLUTION_SIDES.start(),
                        SCENE_RESOLUTION_SIDES.end()
                    ),
                )
            })
    }
}

fn is_true(value: &bool) -> bool {
    *value
}

fn is_false(value: &bool) -> bool {
    !*value
}

/// One item, a placement of a source in a scene, as `item.list` and `state.get` report
/// it. It carries every property an edit can set.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ItemInfo {
    /// The item's ID.
    pub item_id: ItemId,
    /// The source it places.
    pub source_id: SourceId,
    /// Which form its placement is stored in. Missing (from a server older than 0.11)
    /// parses as `legacy`.
    #[serde(default)]
    pub placement: PlacementForm,
    /// **Deprecated** since 0.11, removed in 1.0: read `geometry`. For a
    /// legacy item, the stored transform exactly as written. For a geometry item, a
    /// view computed from the geometry alone: the box's rotated top-left corner, its
    /// rotation, and scale (1, 1).
    pub transform: ItemTransform,
    /// The stored geometry. Absent for a legacy item, whose box depends on the source's
    /// runtime size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub geometry: Option<ItemGeometry>,
    /// How much of the source it cuts off.
    pub crop: Crop,
    /// Whether it is drawn.
    pub visible: bool,
    /// Its opacity, from 0 to `MAX_OPACITY` (4): up to 1 an alpha multiplier, and above 1
    /// (since 0.83) a gain on its light, as `item.set_opacity` sets it. Missing
    /// (from a server older than this field) parses as 1.
    #[serde(default = "opaque")]
    pub opacity: Finite32,
    /// How it composites onto what is below it. Missing parses as `normal`.
    #[serde(default)]
    pub blend: BlendMode,
    /// Its transition settings. Omitted while they are the defaults it
    /// was added with.
    #[serde(default, skip_serializing_if = "ItemTransition::is_default")]
    pub transition: ItemTransition,
    /// Its effects (since 0.43): a video chain, first filter first, which
    /// `filter.*` edits with the owner `{"type":"item","item_id":…}`. They run on this
    /// placement's cropped, fitted box, before its opacity and blend. Omitted while
    /// empty, so missing (also from an older server) parses as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<FilterInfo>,
    /// Whether its canvas box is locked (since 0.71): see
    /// [`Edit::ItemSetLocked`](crate::Edit::ItemSetLocked). Omitted while unlocked, so missing
    /// (also from an older server) parses as unlocked.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub locked: bool,
    /// Its motion modifiers (since 0.81), first first, which move it on the
    /// engine's animation clock as each frame is drawn: see [`MotionModifier`]. Written
    /// whole by `item.set_motion`. Omitted while empty, so missing (also from an older
    /// server) parses as none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub motion: Vec<MotionModifier>,
    /// Where its effects run (since 0.76): see
    /// [`Edit::ItemSetEffectsSpace`](crate::Edit::ItemSetEffectsSpace). Omitted while `box`, so
    /// missing (also from an older server) parses as `box`.
    #[serde(default, skip_serializing_if = "EffectsSpace::is_box")]
    pub effects_space: EffectsSpace,
}

fn opaque() -> Finite32 {
    Finite32::ONE
}

/// The most changes a `state.preview` lists; `omitted` counts the rest.
pub const MAX_PREVIEW_CHANGES: usize = 256;

/// One field a `state.preview` would change.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct StateChange {
    /// Where, in `state.get`'s result: field names joined by `.`, and a list element by
    /// its ID in brackets (`scenes[main].items[logo].geometry.x`), or by its position
    /// (`[2]`) in a list whose elements carry no ID. A list whose length changes and
    /// whose elements carry no ID is one change, the whole list.
    pub path: String,
    /// The value now. Omitted when the change adds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<serde_json::Value>,
    /// The value after the edits. Omitted when the change removes it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<serde_json::Value>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}
