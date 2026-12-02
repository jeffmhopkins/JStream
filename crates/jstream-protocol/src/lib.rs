//! The JStream control API: the messages that the engine, the web UI, the CLI and MCP
//! agents all speak. Commands are edits (undoable, batched, revision-checked) or actions
//! (side effects); queries read; events push changes; errors carry stable codes. The JSON
//! Schema is generated from these types. Layer 1: plain data, WASM-safe, no I/O.
//!
//! Docs: docs/ARCHITECTURE.md#crate-map, docs/ARCHITECTURE.md#protocol, crates/jstream-protocol/README.md#purpose, crates/jstream-protocol/README.md#contents-commands, crates/jstream-protocol/README.md#contents-state, crates/jstream-protocol/README.md#contents-calls, crates/jstream-protocol/README.md#contents-errors, crates/jstream-protocol/README.md#contents-geometry, crates/jstream-protocol/README.md#versions, crates/jstream-protocol/README.md#contents-schema, crates/jstream-protocol/README.md#design, crates/jstream-protocol/README.md#calls, crates/jstream-protocol/README.md#placement, crates/jstream-protocol/README.md#audio, crates/jstream-protocol/README.md#kinds, crates/jstream-protocol/README.md#filters, crates/jstream-protocol/README.md#outputs, crates/jstream-protocol/README.md#encoder-profiles, crates/jstream-protocol/README.md#hotkeys, crates/jstream-protocol/README.md#bindings, crates/jstream-protocol/README.md#ptz, crates/jstream-protocol/README.md#camera-aim, crates/jstream-protocol/README.md#agent-approval, crates/jstream-protocol/README.md#organisation, crates/jstream-protocol/README.md#video-mixes, crates/jstream-protocol/README.md#transitions, crates/jstream-protocol/README.md#batches, crates/jstream-protocol/README.md#queries, crates/jstream-protocol/README.md#undo, crates/jstream-protocol/README.md#live-values, crates/jstream-protocol/README.md#events, crates/jstream-protocol/README.md#youtube, crates/jstream-protocol/README.md#plugins, crates/jstream-protocol/README.md#quarantine, crates/jstream-protocol/README.md#errors, crates/jstream-protocol/README.md#compatibility, crates/jstream-protocol/README.md#geometry, crates/jstream-protocol/README.md#binary-streams, docs/adr/0013-command-model.md, docs/adr/0022-item-transform-and-canvas.md, docs/adr/0025-typed-settings-kind-descriptors.md, docs/adr/0058-youtube-sign-in-with-a-jstream-client.md, crates/jstream-protocol/README.md#shared-values, crates/jstream-protocol/README.md#motion, crates/jstream-protocol/README.md#codec-downloads, crates/jstream-protocol/README.md#timelines, docs/adr/0115-timelines-on-the-wire.md, crates/jstream-protocol/README.md#shows, docs/adr/0210-shows-a-run-order-with-bookmarks.md

#![forbid(unsafe_code)]

mod activity;
mod agent;
mod audio;
mod binding;
mod camera;
mod camera_aim;
mod camera_motion;
mod channel;
mod clap;
mod command;
mod data;
mod encoder;
mod envelope;
mod error;
mod event;
mod filter;
mod finite;
mod frames;
mod geometry;
mod history;
mod hotkey;
mod id;
mod keyframe;
mod kind;
mod live;
mod mix;
mod motion;
mod organise;
mod output;
mod pack;
mod pairing_ask;
#[cfg(feature = "fixtures")]
pub mod parity;
mod plugin;
mod preview;
mod profile;
mod ptz;
mod quality;
mod query;
mod rendering;
mod schema;
mod settings;
mod show;
mod timeline;
mod transition;
mod values;
mod version;
mod warm;
mod youtube;

pub use activity::{
    ActivityEntry, HOTKEYS_CLIENT_NAME, MAX_ACTIVITY_ENTRIES, MAX_ACTIVITY_SUMMARY_CHARS,
};
pub use agent::{AgentApproval, AgentTransport, ApprovalDecision, ApprovalOutcome, ApprovedAgent};
pub use audio::{
    AudioFollow, BusInfo, BusMeter, BusMonitor, Loudness, MAX_BUSES, MAX_GAIN_DB,
    MAX_MONITOR_DEVICE_LEN, MIN_GAIN_DB, MonitorTap, MuteTo, SendInfo, SourceAudio, SourceMeter,
    gain_db_problem,
};
pub use binding::{
    Binding, DataOn, MAX_DATA_VALUE_LEN, MAX_INPUT_NAME_LEN, MAX_VALUE_BINDINGS, MidiControlInfo,
    MidiNoteInfo, PtzAxis, Trigger, ValueBinding, ValueTarget,
};
pub use camera::{CAMERA_AUDIO_RATE, CameraFacing, CameraFormat, MAX_CAMERA_FRAME_BYTES};
pub use camera_aim::{
    CameraAim, CameraAimInfo, MAX_AIM_PAN_DEG, MAX_AIM_TILT_DEG, MAX_AIM_ZOOM, camera_aim_check,
    camera_aim_scene,
};
pub use camera_motion::{
    CameraFollow, CameraMotionModifier, CameraProperty, FOLLOW_POINTER_KIND, FOLLOW_ZOOM_RANGE,
    FOLLOW_ZOOM_STEP, MAX_FOLLOW_MARGIN_PCT, check_camera_motion, follow_pointer_descriptor,
};
pub use channel::{
    ChannelCombine, ChannelDriver, ChannelInfo, ChannelSwitch, ChannelValueInfo,
    MAX_CHANNEL_AVERAGE_MS, MAX_CHANNEL_FADE_MS, MAX_CHANNEL_ID_LEN, MAX_CHANNEL_INPUTS,
    MAX_CHANNEL_NAME_LEN, MAX_CHANNELS, check_channel_id,
};
pub use clap::{ClapFailed, ClapFolder, ClapFound, ClapScanInfo};
pub use command::{
    Action, Batch, BlendMode, Blending, Command, CommandClass, Crop, DEFAULT_WARM_SCENES, Edit,
    EffectsSpace, ItemTransform, MAX_LEGACY_SCALE, MAX_OPACITY, MAX_WARM_GPU_MIB, MAX_WARM_SCENES,
    SceneRole, SourceKind, Vec2,
};
pub use data::DataInputInfo;
pub use encoder::{
    AudioCodec, AudioEncoding, CodecDownloadInfo, EncoderProfile, EncoderProfileInfo,
    EncoderSessionInfo, HardwarePreference, RateControl, VideoCodec, VideoEncoding,
};
pub use envelope::{
    ActionResult, Call, CallResult, ClientMessage, ErrorResponse, EventMessage, Hello,
    NetworkAccess, Request, Response, ServerMessage, Welcome,
};
pub use error::{Blocker, EntityKind, ProtocolError, WireError};
pub use event::{
    ChainCost, CollectionCause, DropCounts, EngineLoad, Event, KindsCause, OutputHealth,
    OutputState, OutputStatsInfo,
};
pub use filter::{FilterChain, FilterChains, FilterInfo, FilterOwner, MAX_CHAIN_FILTERS};
pub use finite::Finite32;
pub use frames::{
    FrameSheet, FrameStrip, MAX_SHEET_FRAMES, MAX_SHEET_SPAN_MS, MIN_SHEET_INTERVAL_MS, SheetFrame,
};
pub use geometry::{
    CameraView, Canvas, CanvasPoint, CardBack, ContentRect, DEFAULT_FOV_DEG, DrawnPolygon,
    DrawnVertex, FitMode, Focus, GeometryError, GroupPose, ItemGeometry, LegacyBox, LegacyQuad,
    LocalPoint, MAX_BLUR_PX, MAX_DRAWN_PX, MAX_FOV_DEG, MIN_CAMERA_DISTANCE, MIN_FOV_DEG, NEAR_W,
    Placed, PlacementForm, ProjectedQuad, SceneCamera, Size, Solid, SolidBounds, Surface, Vec3,
    legacy_quad, lens_blur, outline_contains,
};
pub use history::{HistoryCall, HistoryDirection, HistoryOp};
pub use hotkey::{Chord, HotkeyBinding};
pub use id::{
    BusId, ClientId, DeviceId, EncoderProfileId, FilterId, FolderId, GestureId, IdempotencyKey,
    ItemId, LabelId, OutputId, PluginId, RequestId, Rev, SceneId, ShowId, SourceId, TimelineId,
    TransitionPresetId, VideoMixId,
};
pub use keyframe::{DroppedOverride, ItemOverride, OverrideField, PlacedKeyframe};
pub use kind::{
    CAMERA_CONTROL_AUTO, CaptureFormatPart, EnumOption, KindCategory, KindDescriptor, KindSummary,
    LOOK_ABSENT, LOOK_CELL_COLOR, MAX_BLINK_HZ, MAX_CAMERA_CONTROL_NAME, MAX_CAMERA_CONTROLS,
    MAX_CAPTURE_FPS, MAX_CAPTURE_SIDE, MAX_LOOK_NAME, MAX_LOOKS, MAX_OBJECT_NAME,
    MAX_OBJECT_OFFSET, MAX_OBJECT_POSES, MAX_OBJECT_ROTATION, Media, PIXEL_FORMATS,
    ParamDescriptor, ParamType, VisibleIf, check_asset_path, not_a_reference, parse_resolution,
};
pub use live::{
    GestureInfo, LiveOutcome, MAX_GESTURES_PER_CLIENT, MAX_LIVE_VALUES, is_live_adjustable,
    live_problem,
};
pub use mix::{
    DEFAULT_BASE_FPS, FAST_BASE_FPS, MixInput, MixResolution, VideoMix, VideoMixInfo,
    allowed_base_fps,
};
pub use motion::{
    MAX_DATA_FIELD_LEN, MAX_DATA_KEY_LEN, MAX_DATA_STATE_LEN, MAX_DATA_STATES, MAX_MOTION_ID_LEN,
    MAX_MOTION_MATERIAL_LEN, MAX_MOTION_MODIFIERS, MAX_MOTION_PARAM_LEN, MappingMode, MotionClock,
    MotionColorFrom, MotionCurve, MotionEffect, MotionKind, MotionMeasure, MotionMidiControl,
    MotionModifier, MotionProblem, MotionProperty, MotionSetting, MotionShape, check_motion,
    check_motion_id,
};
pub use organise::{
    FolderInfo, LabelInfo, LabelMembers, LabelledScene, LabelledTimeline, MAX_ICON_LEN, SceneMeta,
    SourceMeta, check_color, check_icon, parse_rgba,
};
pub use output::{
    CastDeviceInfo, MAX_CAST_TEXT, MAX_OUTPUT_FAILURE_CHARS, OutputInfo, OutputKind,
    RecordContainer, RtmpTarget, SecretString, rtmp_url_sends_key_in_cleartext,
};
pub use pack::{
    MAX_PACK_FILES, MAX_PACK_IMAGE_BYTES, MAX_PACK_WRITE_BYTES, PackContent, PackFile,
    PackFileInfo, PackInfo,
};
pub use pairing_ask::{PairingAsk, PairingAskOutcome};
pub use plugin::{
    PLUGIN_SCOPES, PluginClass, PluginDenial, PluginDisabledReason, PluginGrant, PluginInfo,
    PluginRequest, PluginScope, PluginState, Reach, plugin_classes, plugin_may_bind, plugin_scope,
    settings_reach,
};
pub use preview::{
    BINARY_HEADER_LEN, BINARY_VERSION, BinaryError, BinaryFrame, BinaryHeader, KeyframeGate,
    MAX_SESSION_VIEWS, MAX_VIEW_LABEL_CHARS, PreviewCodec, PreviewDraft, PreviewSettings,
    StreamKind, ViewCounts, check_view_label,
};
pub use profile::{
    DEFAULT_PROFILE_SECONDS, DEFAULT_PROFILE_TOP, Drawer, DrawerProfile, GPU_PART_FILTERS, GpuPart,
    GpuPartProfile, JtunnelSenderInfo, MAX_PROFILE_SECONDS, MAX_PROFILE_TOP, MixerProfile,
    NetworkInputProfile, NetworkProfile, PhaseProfile, PlanProfile, ProfileInfo, ProfileStream,
    ProfileUnit, PtzCameraProfile, PtzControllerProfile, SourceProfile, StreamProfile,
    ThreadProfile, UnitProfile, ViewProfile, WarmSceneProfile,
};
pub use ptz::{
    MAX_PTZ_CAMERA_NAME, MAX_PTZ_PAN, MAX_PTZ_PAN_SPEED, MAX_PTZ_PRESET, MAX_PTZ_SHOTS,
    MAX_PTZ_TILT, MAX_PTZ_TILT_SPEED, MAX_PTZ_ZOOM_SPEED, PtzCameraInfo, PtzFocus, PtzPose,
    PtzShot, PtzTransport, camera_name_problem as ptz_camera_name_problem, check_ptz_shots,
    ptz_action_check,
};
pub use quality::{
    DEFAULT_PROBE_FRAMES, FrameQuality, MAX_PROBE_FRAMES, MAX_PSNR_DB, ProbeStream,
    QualityProbeInfo, probe_frames,
};
pub use query::{
    AssetLoad, CameraControlInfo, CaptureFormatInfo, CaptureTargetInfo, CaptureTargetKind,
    DeleteTarget, DeviceInfo, FilterAsset, FontInfo, ItemInfo, MasterInfo, MaterialTexture,
    ModelObject, PixelSize, Query, QueryResult, SCENE_RESOLUTION_SIDES, SceneInfo, SceneOptions,
    SceneSummary, SourceInfo, SourceSize, TextureMap,
};
pub use rendering::{
    MODEL_ANTIALIASING, MODEL_MEMORY_MIB, MODEL_RESOLUTION_RANGE, MODEL_RESOLUTIONS,
    MODEL_TEXTURE_COUNTS, MODEL_TEXTURE_SIDES, MODEL_TRIANGLES, PROBE_RESOLUTIONS,
    PostAntialiasing, RenderFeatures, RenderFeaturesChange, SCREEN_SPACE_STEPS, TEMPORAL_HISTORY,
};
pub use schema::json_schema;
pub use settings::{AssetRoot, Reference, Settings};
pub use show::{
    AudioClip, AudioTrack, DEFAULT_IMAGE_MS, KeyframeMarker, LoopLeave, MAX_PROGRAM_CLIPS,
    MAX_SHOW_BOOKMARKS, MAX_SHOW_FADE_MS, MAX_SHOW_LOOPS, MAX_SHOW_MS, MAX_SHOW_NAME_LEN,
    MAX_SHOW_NOTE_LEN, MAX_SHOW_TRACKS, MAX_SHOW_WAIT_MS, MAX_SHOWS, MAX_TRACK_ENTRIES,
    MIN_SHOW_LOOP_MS, NextMonitor, OverlayClip, OverlayTrack, ProgramClip, RunningShow,
    SHOW_NUMBERED_BOOKMARKS, SequenceTrack, ShowBookmark, ShowChange, ShowCue, ShowEnd, ShowInfo,
    ShowLoop, ShowState,
};
pub use timeline::{
    ChannelEdge, KeyframeEdge, LaneCurve, LanePoint, LaneTarget, MAX_CUES, MAX_LANE_POINTS,
    MAX_LANES, MAX_TIMELINE_ID_LEN, MAX_TIMELINE_MS, MAX_TIMELINE_NAME_LEN, MAX_TIMELINES,
    MAX_TRIGGER_DELAY_MS, MAX_TRIGGERS, MIN_LOOP_MS, PlayingTimeline, SceneEdge, TimelineChange,
    TimelineCue, TimelineEdge, TimelineInfo, TimelineLane, TimelineLoop, TimelineTrigger,
    WaitingTimeline, check_timeline_id,
};
pub use transition::{
    Bezier, CAMERA_ORBIT, CUT, Easing, FADE, Glide, INITIAL_PRESET, ItemEasing, ItemTransition,
    KeyframeTiming, MAX_BEZIER_OVERSHOOT, MAX_DELAY_MS, MAX_DURATION_MS, MAX_STAGGER_MS, MAX_VIA,
    MOVE, STINGER, TransitionEffect, TransitionPresetInfo, TransitionStarted, TransitionsInfo,
    builtin_kinds as builtin_transition_kinds, check_preset_timing, initial_preset,
};
pub use values::{
    MAX_VALUE_BYTES, MAX_VALUE_NAME_BYTES, MAX_VALUES, SharedValue, check_value_name,
    check_value_size, prefix_covers,
};
pub use version::{PROTOCOL_VERSION, ProtocolVersion};
pub use warm::{WarmBy, WarmScene};
pub use youtube::{
    AudienceStatsInfo, BroadcastInfo, BroadcastLifeCycle, BroadcastListStatus, BroadcastPrivacy,
    BroadcastTransition, BroadcastType, HealthIssue, IssueSeverity, QuotaInfo, StatsPolling,
    StreamHealth, StreamInfo, StreamStatus, YoutubeAuth,
};

#[cfg(test)]
mod fixtures;

// The two tests below sit at the crate root because RULES.md names them by path:
// `jstream_protocol::names_are_valid` (R-API-002) and
// `jstream_protocol::every_command_is_classified` (R-ARCH-006).

/// R-API-002: every command, query and event is named `noun.verb` in snake_case, names
/// are unique, and the derived MCP tool names are valid.
#[cfg(test)]
#[test]
fn names_are_valid() {
    fixtures::check_names_are_valid();
}

/// ADR-0069: every command has a place in the plugin capability table, in a class or
/// under "never", so no new command is granted to plugins without a PR deciding it.
#[cfg(test)]
#[test]
fn every_command_has_a_plugin_scope() {
    fixtures::check_every_command_has_a_plugin_scope();
}

/// R-ARCH-006: every command in the schema is classified as exactly one of edit or
/// action, and every edit is batchable and undoable while no action is.
#[cfg(test)]
#[test]
fn every_command_is_classified() {
    fixtures::check_every_command_is_classified();
}
