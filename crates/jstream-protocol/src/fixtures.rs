//! Test fixtures: one value of every message, command, query, event and error variant,
//! and the checks the crate-root tests run over them.
//!
//! The fixtures are checked against the generated schema, so a variant added without a
//! fixture fails `fixtures_cover_every_variant_in_the_schema`, and through it the
//! naming and classification checks see every variant.

use crate::ActivityEntry;
use crate::NetworkAccess;
use crate::PlacedKeyframe;
use crate::SceneOptions;
use crate::TextureMap;
use crate::{
    Action, Batch, BlendMode, Blocker, Call, CallResult, Canvas, ChainCost, ClientId,
    ClientMessage, Command, CommandClass, Crop, DeleteTarget, DropCounts, Edit, EngineLoad,
    EntityKind, ErrorResponse, Event, EventMessage, FilterChain, FilterChains, FilterId,
    FilterInfo, FilterOwner, Finite32, FitMode, Hello, IdempotencyKey, ItemGeometry, ItemId,
    ItemInfo, ItemTransform, MasterInfo, MaterialTexture, ModelObject, MotionCurve, MotionMeasure,
    MotionMidiControl, OutputHealth, OutputId, OutputInfo, OutputKind, OutputState,
    OutputStatsInfo, PROTOCOL_VERSION, PlacementForm, ProtocolError, Query, QueryResult,
    RecordContainer, Request, RequestId, Response, Rev, RtmpTarget, SceneId, SceneInfo, SceneRole,
    SceneSummary, SecretString, ServerMessage, Settings, Size, SourceId, SourceInfo, SourceKind,
    Vec2, Welcome, json_schema,
};
use crate::{
    ActionResult, AudioCodec, AudioEncoding, BroadcastInfo, BroadcastLifeCycle,
    BroadcastListStatus, BroadcastPrivacy, BroadcastTransition, BroadcastType, EncoderProfile,
    EncoderProfileId, EncoderProfileInfo, EncoderSessionInfo, HardwarePreference, HealthIssue,
    IssueSeverity, RateControl, StreamHealth, StreamInfo, StreamStatus, VideoCodec, VideoEncoding,
    YoutubeAuth,
};
use crate::{AssetLoad, AssetRoot, FilterAsset};
use crate::{AudienceStatsInfo, QuotaInfo, StatsPolling};
use crate::{GpuPart, GpuPartProfile};

/// A certificate fingerprint as `NetworkAccess` writes it: 32 bytes, colon-separated.
const FINGERPRINT: &str = "3F:A1:07:C2:9B:44:E8:15:6D:0A:B3:72:C9:5E:21:8F:\
                           D4:66:0B:E7:13:A9:5C:F0:28:7D:B1:4E:93:C6:0F:52";
use crate::{
    AudioFollow, BusId, BusInfo, BusMeter, BusMonitor, Loudness, MonitorTap, SendInfo, SourceAudio,
    SourceMeter, ValueBinding, ValueTarget,
};
use crate::{Bezier, DroppedOverride, ItemOverride, KeyframeTiming, OverrideField};
use crate::{Binding, Chord, DeviceId, DeviceInfo, HotkeyBinding, Trigger};
use crate::{
    CameraControlInfo, CaptureFormatInfo, CaptureFormatPart, CaptureTargetInfo, CaptureTargetKind,
    FontInfo, PixelSize, SourceSize,
};
use crate::{Canvas as CameraCanvas, SceneCamera};
use crate::{
    Drawer, DrawerProfile, MixerProfile, PhaseProfile, PlanProfile, ProfileInfo, ProfileStream,
    ProfileUnit, SourceProfile, StreamProfile, ThreadProfile, UnitProfile,
};
use crate::{
    Easing, Glide, ItemEasing, ItemTransition, TransitionEffect, TransitionPresetId,
    TransitionPresetInfo, TransitionStarted, TransitionsInfo,
};
use crate::{
    EnumOption, KindCategory, KindDescriptor, KindSummary, Media, ParamDescriptor, ParamType,
    VisibleIf,
};
use crate::{
    FolderId, FolderInfo, LabelId, LabelInfo, LabelMembers, LabelledScene, LabelledTimeline,
    SceneMeta, SourceMeta,
};
use crate::{FrameSheet, FrameStrip, SheetFrame};
use crate::{GestureId, GestureInfo, LiveOutcome};
use crate::{HistoryCall, HistoryDirection, HistoryOp, PreviewCodec, PreviewDraft};
use crate::{MixInput, MixResolution, VideoMix, VideoMixId, VideoMixInfo};
use crate::{MotionClock, MotionKind, MotionModifier, MotionProperty, MotionShape};
use crate::{PackContent, PackFile, PackFileInfo, PackInfo};
use crate::{PlayingTimeline, TimelineChange, TimelineCue, TimelineId, TimelineInfo, TimelineLoop};
use crate::{PluginClass, PluginDisabledReason, PluginGrant, PluginId, PluginState};
use serde_json::{Value, json};
use std::collections::BTreeSet;

pub(crate) fn edits() -> Vec<Edit> {
    let mut edits = vec![
        Edit::SceneCreate {
            scene_id: SceneId::new("scn_1"),
            name: "Main".into(),
            role: None,
        },
        Edit::SceneCreate {
            scene_id: SceneId::new("scn_grp"),
            name: "Lower third".into(),
            role: Some(SceneRole::Group),
        },
        Edit::SceneRename {
            scene_id: SceneId::new("scn_1"),
            name: "Intro".into(),
        },
        Edit::SceneDelete {
            scene_id: SceneId::new("scn_1"),
        },
        Edit::SceneSetRole {
            scene_id: SceneId::new("scn_grp"),
            role: SceneRole::Group,
        },
        Edit::ItemMove {
            item_id: ItemId::new("itm_2"),
            scene_id: SceneId::new("scn_grp"),
            index: 0,
        },
        Edit::ItemAdd {
            scene_id: SceneId::new("scn_1"),
            item_id: ItemId::new("itm_1"),
            source_id: SourceId::new("src_cam"),
            transform: None,
            geometry: None,
            opacity: None,
            blend: None,
        },
        Edit::ItemAdd {
            scene_id: SceneId::new("scn_1"),
            item_id: ItemId::new("itm_2"),
            source_id: SourceId::new("src_cam"),
            transform: Some(ItemTransform::IDENTITY),
            geometry: None,
            opacity: None,
            blend: None,
        },
        Edit::ItemAdd {
            scene_id: SceneId::new("scn_1"),
            item_id: ItemId::new("itm_3"),
            source_id: SourceId::new("src_cam"),
            transform: None,
            geometry: Some(corner_box()),
            opacity: Finite32::new(0.75),
            blend: Some(BlendMode::Normal),
        },
        Edit::ItemSetOpacity {
            item_id: ItemId::new("itm_3"),
            scene_id: None,
            opacity: Finite32::new(0.5).expect("finite"),
        },
        Edit::ItemRemove {
            item_id: ItemId::new("itm_1"),
        },
        Edit::ItemSetTransform {
            item_id: ItemId::new("itm_2"),
            scene_id: None,
            transform: ItemTransform {
                position: Vec2::new(1280.0, 0.5).expect("finite"),
                scale: Vec2::new(0.25, f32::MAX).expect("finite"),
                rotation_deg: Finite32::new(-90.0).expect("finite"),
            },
        },
        Edit::ItemSetGeometry {
            item_id: ItemId::new("itm_2"),
            scene_id: None,
            geometry: ItemGeometry {
                fit_mode: FitMode::Fill,
                rotation_deg: Finite32::new(12.5).expect("finite"),
                flip_h: true,
                ..ItemGeometry::covering_canvas(1920, 1080).expect("positive")
            },
        },
        // A lit card with its back hidden, and one whose back shows.
        //
        Edit::ItemSetGeometry {
            item_id: ItemId::new("itm_3"),
            scene_id: None,
            geometry: ItemGeometry {
                surface: Some(crate::geometry::Surface {
                    lit: true,
                    roughness: Finite32::new(0.4).expect("finite"),
                    metalness: Finite32::ZERO,
                    emissive: Finite32::new(0.5).expect("finite"),
                    back: crate::geometry::CardBack::Hide,
                    shadows: false,
                }),
                ..ItemGeometry::covering_canvas(1920, 1080).expect("positive")
            },
        },
        Edit::ItemSetGeometry {
            item_id: ItemId::new("itm_4"),
            scene_id: None,
            geometry: ItemGeometry {
                surface: Some(crate::geometry::Surface::DEFAULT),
                ..ItemGeometry::covering_canvas(1920, 1080).expect("positive")
            },
        },
        Edit::CanvasSetSize {
            width: 3840,
            height: 2160,
        },
        Edit::CanvasSetFrameRate { fps: 60 },
        Edit::CanvasSetBlending {
            blending: crate::Blending::Linear,
        },
        Edit::ItemSetVisible {
            item_id: ItemId::new("itm_2"),
            scene_id: None,
            visible: false,
        },
        Edit::ItemSetVisible {
            item_id: ItemId::new("itm_2"),
            scene_id: Some(SceneId::new("scn_1")),
            visible: true,
        },
        Edit::ItemReorder {
            item_id: ItemId::new("itm_2"),
            index: 0,
        },
        Edit::SceneReorder {
            scene_id: SceneId::new("scn_1"),
            index: 2,
        },
        Edit::ItemSetCrop {
            item_id: ItemId::new("itm_2"),
            scene_id: None,
            crop: Crop {
                left: 8,
                top: 0,
                right: 8,
                bottom: 120,
            },
        },
        Edit::SourceCreate {
            source_id: SourceId::new("src_cam"),
            name: "Camera".into(),
            kind: SourceKind::Builtin {
                kind: "webcam".into(),
            },
            settings: Settings::new(),
            duplicated_from: None,
        },
        Edit::SourceCreate {
            source_id: SourceId::new("src_bg"),
            name: "Background".into(),
            kind: SourceKind::Builtin {
                kind: "color".into(),
            },
            settings: color_settings(),
            duplicated_from: None,
        },
        Edit::SourceCreate {
            source_id: SourceId::new("src_intro"),
            name: "Intro scene".into(),
            kind: SourceKind::Scene {
                scene_id: SceneId::new("scn_1"),
            },
            settings: Settings::new(),
            duplicated_from: None,
        },
        Edit::SourceRename {
            source_id: SourceId::new("src_bg"),
            name: "Backdrop".into(),
        },
        Edit::SourceSetSettings {
            source_id: SourceId::new("src_logo"),
            patch: [
                (
                    "file",
                    json!({"type": "asset", "root": "collection", "path": "img/logo.png"}),
                ),
                ("mask", json!({"type": "scene", "scene_id": "scn_mask"})),
                ("tint", Value::Null),
            ]
            .into_iter()
            .collect(),
        },
        Edit::SourceDuplicate {
            source_id: SourceId::new("src_cam"),
            new_source_id: SourceId::new("src_cam_2"),
            name: "Camera 2".into(),
        },
        Edit::SourceCreate {
            source_id: SourceId::new("src_cam_2"),
            name: "Camera 2".into(),
            kind: SourceKind::Builtin {
                kind: "webcam".into(),
            },
            settings: Settings::new(),
            duplicated_from: Some(SourceId::new("src_cam")),
        },
        Edit::ItemSetSource {
            item_id: ItemId::new("itm_2"),
            source_id: SourceId::new("src_cam_2"),
        },
        Edit::SourceDelete {
            source_id: SourceId::new("src_cam_2"),
        },
        Edit::OutputCreate {
            output_id: OutputId::new("out_yt"),
            kind: rtmp("rtmp://a.rtmp.youtube.com/live2"),
        },
        Edit::OutputSetTarget {
            output_id: OutputId::new("out_yt"),
            target: RtmpTarget::Generic {
                url: "rtmps://a.rtmps.youtube.com:443/live2".into(),
            },
        },
        Edit::OutputDelete {
            output_id: OutputId::new("out_yt"),
        },
        Edit::OutputCreate {
            output_id: OutputId::new("out_rec"),
            kind: OutputKind::Record {
                path: "/home/me/Videos/show.mp4".into(),
                container: RecordContainer::Mp4,
                folder: false,
            },
        },
        Edit::OutputSetPath {
            output_id: OutputId::new("out_rec"),
            path: "/home/me/Videos/show-take2.mp4".into(),
        },
        Edit::OutputCreate {
            output_id: OutputId::new("out_live"),
            kind: OutputKind::Rtmp {
                target: RtmpTarget::YouTube {
                    broadcast_id: "dQw4w9WgXcQ".into(),
                },
            },
        },
        Edit::OutputCreate {
            output_id: OutputId::new("out_cam"),
            kind: OutputKind::VirtualCam,
        },
        Edit::OutputCreate {
            output_id: OutputId::new("out_tv"),
            kind: OutputKind::Cast {
                device_id: "4f1e9c2a7b3d".into(),
                remote_device_name: "Living Room TV".into(),
            },
        },
        Edit::EncoderCreate {
            profile_id: EncoderProfileId::new("enc_rec"),
            name: "Recording".into(),
            profile: recording_profile(),
        },
        Edit::EncoderUpdate {
            profile_id: EncoderProfileId::new("enc_rec"),
            name: "Recording (hardware)".into(),
            profile: EncoderProfile {
                video: VideoEncoding {
                    hardware: HardwarePreference::Require,
                    ..EncoderProfile::DEFAULT.video
                },
                ..EncoderProfile::DEFAULT
            },
        },
        Edit::OutputSetEncoder {
            output_id: OutputId::new("out_rec"),
            profile_id: Some(EncoderProfileId::new("enc_rec")),
        },
        Edit::EncoderDelete {
            profile_id: EncoderProfileId::new("enc_old"),
        },
        Edit::TransitionCreate {
            preset_id: TransitionPresetId::new("tr_move"),
            name: "Smooth move".into(),
            kind: "move".into(),
            duration_ms: 600,
            easing: Easing::EaseInOut,
            settings: [("unmatched", json!("slide"))].into_iter().collect(),
        },
        Edit::TransitionUpdate {
            preset_id: TransitionPresetId::new("tr_move"),
            name: Some("Springy move".into()),
            kind: None,
            duration_ms: Some(800),
            easing: Some(Easing::Spring),
            patch: [("stagger_ms", json!(40))].into_iter().collect(),
        },
        Edit::TransitionUpdate {
            preset_id: TransitionPresetId::new("tr_fade"),
            name: None,
            kind: Some("fade".into()),
            duration_ms: None,
            easing: Some(Easing::EaseOut),
            patch: Settings::new(),
        },
        Edit::TransitionUpdate {
            preset_id: TransitionPresetId::new("tr_fade"),
            name: None,
            kind: None,
            duration_ms: None,
            easing: Some(Easing::Linear),
            patch: Settings::new(),
        },
        Edit::TransitionSetDefault {
            preset_id: TransitionPresetId::new("tr_move"),
        },
        Edit::TransitionDelete {
            preset_id: TransitionPresetId::new("tr_old"),
        },
        Edit::SceneSetTransitions {
            scene_id: SceneId::new("scn_1"),
            transition_in: Some(TransitionPresetId::new("tr_fade")),
            transition_out: None,
        },
        Edit::ItemSetTransition {
            item_id: ItemId::new("itm_1"),
            transition: ItemTransition {
                delay_ms: 120,
                easing: ItemEasing::Spring,
                glide: Glide::Never,
                appear: TransitionEffect::Scale,
                disappear: TransitionEffect::None,
            },
        },
        Edit::ItemSetTransition {
            item_id: ItemId::new("itm_2"),
            transition: ItemTransition {
                easing: ItemEasing::EaseOut,
                appear: TransitionEffect::Slide,
                disappear: TransitionEffect::Fade,
                ..ItemTransition::default()
            },
        },
        Edit::ItemSetTransition {
            item_id: ItemId::new("itm_3"),
            transition: ItemTransition {
                easing: ItemEasing::Linear,
                ..ItemTransition::default()
            },
        },
        Edit::ItemSetTransition {
            item_id: ItemId::new("itm_4"),
            transition: ItemTransition {
                easing: ItemEasing::EaseInOut,
                ..ItemTransition::default()
            },
        },
        Edit::ItemSetLocked {
            item_id: ItemId::new("itm_1"),
            locked: true,
        },
        Edit::ItemSetEffectsSpace {
            item_id: ItemId::new("itm_1"),
            space: crate::EffectsSpace::Canvas,
        },
        Edit::ItemSetEffectsSpace {
            item_id: ItemId::new("itm_2"),
            space: crate::EffectsSpace::Box,
        },
        Edit::VideoMixCreate {
            mix_id: VideoMixId::new("mix_cam"),
            name: "Camera".into(),
            mix: camera_mix(),
        },
        Edit::VideoMixUpdate {
            mix_id: VideoMixId::new("mix_cam"),
            name: "Program 720p".into(),
            mix: program_mix(),
        },
        Edit::OutputSetVideoMix {
            output_id: OutputId::new("out_rec"),
            mix_id: Some(VideoMixId::new("mix_cam")),
        },
        Edit::OutputSetVideoMix {
            output_id: OutputId::new("out_yt"),
            mix_id: None,
        },
        Edit::OutputSetAudioBuses {
            output_id: OutputId::new("out_rec"),
            audio_buses: vec![BusId::new("bus_vod")],
        },
        Edit::VideoMixDelete {
            mix_id: VideoMixId::new("mix_old"),
        },
        Edit::FolderCreate {
            scene_id: None,
            folder_id: FolderId::new("fld_shows"),
            name: "Shows".into(),
            parent: None,
        },
        Edit::FolderCreate {
            scene_id: None,
            folder_id: FolderId::new("fld_intro"),
            name: "Intros".into(),
            parent: Some(FolderId::new("fld_shows")),
        },
        // A folder under one scene for its keyframes and sequences.
        Edit::FolderCreate {
            scene_id: Some(SceneId::new("scn_main")),
            folder_id: FolderId::new("fld_looks"),
            name: "Looks".into(),
            parent: None,
        },
        Edit::FolderRename {
            folder_id: FolderId::new("fld_intro"),
            name: "Openers".into(),
        },
        Edit::FolderSetParent {
            folder_id: FolderId::new("fld_intro"),
            parent: None,
        },
        Edit::FolderReorder {
            folder_id: FolderId::new("fld_intro"),
            index: 0,
        },
        Edit::FolderDelete {
            folder_id: FolderId::new("fld_old"),
        },
        Edit::SceneSetFolder {
            scene_id: SceneId::new("scn_1"),
            folder_id: Some(FolderId::new("fld_shows")),
        },
        Edit::SceneSetMeta {
            scene_id: SceneId::new("scn_1"),
            meta: scene_meta(),
        },
        Edit::SceneSetOptions {
            scene_id: SceneId::new("scn_1"),
            options: SceneOptions {
                include_audio: false,
                background: Some("#0f1115".into()),
                keep_warm: true,
                share_space: true,
                reflections: false,
                resolution: Some(PixelSize {
                    width: 512,
                    height: 512,
                }),
                size: Some(PixelSize {
                    width: 1024,
                    height: 1024,
                }),
            },
        },
        Edit::SceneSetCamera {
            scene_id: SceneId::new("scn_1"),
            camera: Some(SceneCamera::framing(CameraCanvas::DEFAULT)),
        },
        Edit::SceneSetCamera {
            scene_id: SceneId::new("scn_1"),
            camera: Some(SceneCamera {
                focus_px: crate::Finite32::new(800.0),
                blur_px: crate::Finite32::new(6.0).unwrap_or(crate::Finite32::ZERO),
                ..SceneCamera::framing(CameraCanvas::DEFAULT)
            }),
        },
        // A camera that rides with a 3D group, and one that stops.
        Edit::SceneSetCameraAnchor {
            scene_id: SceneId::new("scn_1"),
            anchor: Some(ItemId::new("itm_rig")),
        },
        Edit::SceneSetCameraAnchor {
            scene_id: SceneId::new("scn_1"),
            anchor: None,
        },
        // A camera's motion, every property, and a follow camera on and off.
        Edit::SceneSetCameraMotion {
            scene_id: SceneId::new("scn_1"),
            motion: camera_motion(&crate::CameraProperty::ALL[..8]),
        },
        Edit::SceneSetCameraMotion {
            scene_id: SceneId::new("scn_1"),
            motion: camera_motion(&crate::CameraProperty::ALL[8..]),
        },
        Edit::SceneSetCameraFollow {
            scene_id: SceneId::new("scn_1"),
            follow: Some(crate::CameraFollow {
                zoom: Finite32::new(1.5).expect("finite"),
                ..crate::CameraFollow::of(ItemId::new("itm_1"))
            }),
        },
        Edit::SceneSetCameraFollow {
            scene_id: SceneId::new("scn_1"),
            follow: None,
        },
        // PTZ shots: a preset, and a pose.
        Edit::SceneSetPtzShots {
            scene_id: SceneId::new("scn_1"),
            shots: vec![
                crate::PtzShot {
                    camera: "wide".into(),
                    preset: Some(2),
                    pose: crate::PtzPose::default(),
                },
                crate::PtzShot {
                    camera: "close".into(),
                    preset: None,
                    pose: crate::PtzPose {
                        pan: Some(-1200),
                        tilt: Some(300),
                        zoom: Some(0x2000),
                        focus: Some(0x1000),
                    },
                },
            ],
        },
        Edit::LabelCreate {
            label_id: LabelId::new("lbl_sponsor"),
            name: "Sponsor".into(),
            color: "#ff8800".into(),
            icon: Some("megaphone".into()),
        },
        Edit::LabelUpdate {
            label_id: LabelId::new("lbl_sponsor"),
            name: "Sponsors".into(),
            color: "#ffaa00".into(),
            icon: None,
        },
        Edit::LabelReorder {
            label_id: LabelId::new("lbl_sponsor"),
            index: 0,
        },
        Edit::LabelDelete {
            label_id: LabelId::new("lbl_old"),
        },
        Edit::SourceSetMeta {
            source_id: SourceId::new("src_cam"),
            meta: SourceMeta {
                labels: vec![LabelId::new("lbl_sponsor")],
                favourite: true,
            },
        },
        Edit::SourceSetAudio {
            source_id: SourceId::new("src_mic"),
            enabled: Some(true),
            follow: Some(AudioFollow::Always),
            gain_db: Some(db(-6.0)),
            muted: Some(false),
        },
        Edit::SourceSetAudio {
            source_id: SourceId::new("src_intro"),
            enabled: None,
            follow: Some(AudioFollow::WhenShown),
            gain_db: None,
            muted: None,
        },
        Edit::BusCreate {
            bus_id: BusId::new("bus_vod"),
            name: "VOD".into(),
        },
        Edit::BusRename {
            bus_id: BusId::new("bus_vod"),
            name: "VOD track".into(),
        },
        Edit::BusSetFader {
            bus_id: BusId::master(),
            gain_db: Some(db(-3.0)),
            muted: Some(false),
        },
        Edit::BusSetMonitor {
            bus_id: BusId::new("bus_vod"),
            monitor: Some(BusMonitor {
                device: String::new(),
                tap: MonitorTap::PreFilters,
            }),
        },
        Edit::BusSetMonitor {
            bus_id: BusId::master(),
            monitor: None,
        },
        Edit::SendSet {
            source_id: SourceId::new("src_mic"),
            bus_id: BusId::new("bus_vod"),
            gain_db: db(0.0),
        },
        Edit::SendRemove {
            source_id: SourceId::new("src_music"),
            bus_id: BusId::new("bus_vod"),
        },
        Edit::BusDelete {
            bus_id: BusId::new("bus_old"),
        },
        Edit::HotkeySet {
            chord: Chord::new("Ctrl+Digit1"),
            action: Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            },
        },
        Edit::HotkeySetLabels {
            chord: Chord::new("Ctrl+Digit1"),
            labels: vec![LabelId::new("lbl_sponsor")],
        },
        // A second action on the same chord, then clearing just it, then the chord.
        Edit::HotkeySet {
            chord: Chord::new("Ctrl+Digit1"),
            action: Action::OutputToggle {
                output_id: OutputId::new("out_yt"),
            },
        },
        Edit::HotkeyClear {
            chord: Chord::new("Ctrl+Digit1"),
            action: Some(Action::OutputToggle {
                output_id: OutputId::new("out_yt"),
            }),
        },
        Edit::HotkeyClear {
            chord: Chord::new("Ctrl+Digit1"),
            action: None,
        },
        Edit::BindingSet {
            trigger: pad_trigger(),
            action: Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            },
        },
        Edit::BindingClear {
            trigger: pad_trigger(),
            action: Some(Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            }),
        },
        // A value binding, then its removal.
        Edit::BindingSetValue {
            binding: value_bindings().remove(0),
        },
        Edit::BindingClearValue {
            binding_id: "grade_fader".into(),
        },
        // Value bindings on a source's setting, its fader and a send.
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "glow_knob".into(),
                target: ValueTarget::SourceSetting {
                    source_id: SourceId::new("src_cam"),
                    param: "brightness".into(),
                },
                ..value_bindings().remove(0)
            },
        },
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "mic_fader".into(),
                target: ValueTarget::SourceGain {
                    source_id: SourceId::new("src_mic"),
                },
                ..value_bindings().remove(0)
            },
        },
        // A value binding aiming a PTZ camera's zoom.
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "wide_zoom".into(),
                target: ValueTarget::PtzAxis {
                    camera: "wide".into(),
                    axis: crate::PtzAxis::Zoom,
                },
                ..value_bindings().remove(0)
            },
        },
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "mic_send".into(),
                target: ValueTarget::SendGain {
                    source_id: SourceId::new("src_mic"),
                    bus_id: BusId::new("bus_music"),
                },
                ..value_bindings().remove(0)
            },
        },
        // A show, then its delete.
        Edit::ShowSet { show: show() },
        Edit::ShowDelete {
            show_id: crate::ShowId::new("evening"),
        },
        // A bare show, then its other ends, loop leaves and Next monitors.
        Edit::ShowSet {
            show: crate::ShowInfo::new("blank"),
        },
        Edit::ShowSet {
            show: crate::ShowInfo {
                end: crate::ShowEnd::Loop,
                next_monitor: crate::NextMonitor::Live,
                ..show()
            },
        },
        Edit::ShowSet {
            show: crate::ShowInfo {
                end: crate::ShowEnd::Stop,
                next_monitor: crate::NextMonitor::Off,
                loops: vec![crate::ShowLoop {
                    leave: crate::LoopLeave::FinishPass,
                    ..show().loops.remove(0)
                }],
                ..show()
            },
        },
        // Switches a binding drives, on at one half.
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "mic_mute".into(),
                target: ValueTarget::SourceMute {
                    source_id: SourceId::new("src_mic"),
                },
                ..value_bindings().remove(0)
            },
        },
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "music_mute".into(),
                target: ValueTarget::BusMute {
                    bus_id: BusId::new("bus_music"),
                },
                ..value_bindings().remove(0)
            },
        },
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "logo_shown".into(),
                target: ValueTarget::ItemVisible {
                    item_id: ItemId::new("itm_1"),
                    scene_id: Some(SceneId::new("scn_1")),
                },
                ..value_bindings().remove(0)
            },
        },
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "blur_on".into(),
                target: ValueTarget::FilterEnabled {
                    owner: FilterOwner::Source {
                        source_id: SourceId::new("src_cam"),
                    },
                    filter_id: FilterId::new("flt_blur"),
                },
                ..value_bindings().remove(0)
            },
        },
        // A channel, then its delete.
        Edit::ChannelSet {
            channel: channels().remove(0),
        },
        Edit::ChannelDelete {
            channel_id: "lights".into(),
        },
        // Every other way a channel combines its inputs.
        Edit::ChannelSet {
            channel: crate::ChannelInfo {
                combine: crate::ChannelCombine::Min,
                ..channels().remove(0)
            },
        },
        Edit::ChannelSet {
            channel: crate::ChannelInfo {
                combine: crate::ChannelCombine::Sum,
                ..channels().remove(0)
            },
        },
        Edit::ChannelSet {
            channel: crate::ChannelInfo {
                combine: crate::ChannelCombine::Product,
                ..channels().remove(0)
            },
        },
        Edit::ChannelSet {
            channel: crate::ChannelInfo {
                combine: crate::ChannelCombine::Average,
                ..channels().remove(0)
            },
        },
        // A value binding that follows a channel, scaled by another.
        Edit::BindingSetValue {
            binding: ValueBinding {
                binding_id: "master_follows_power".into(),
                input: MotionKind::Channel {
                    channel_id: "power".into(),
                    smoothing_ms: 0,
                    curve: MotionCurve::Linear,
                    from: Finite32::new(-60.0).expect("finite"),
                    to: Finite32::ZERO,
                },
                amount: Some("lean".into()),
                ..value_bindings().remove(0)
            },
        },
        // A timeline, then its delete.
        Edit::TimelineSet {
            scene_id: SceneId::new("scn_1"),
            timeline: volley(),
        },
        Edit::TimelineDelete {
            timeline_id: TimelineId::new("tl_volley"),
        },
    ];
    // Every blend mode, each of which the engine draws.
    edits.extend(BlendMode::ALL.map(|blend| Edit::ItemSetBlend {
        item_id: ItemId::new("itm_3"),
        blend,
    }));
    edits.extend(filter_edits());
    edits.extend(keyframe_edits());
    edits
}

/// A keyframe scene's edits (protocol 0.39): creating one, writing an override through
/// a placement edit's `scene_id`, and clearing it; and since 0.63 its effects, whole and
/// one at a time.
fn keyframe_edits() -> Vec<Edit> {
    let mut edits = vec![
        Edit::SceneCreateVariant {
            scene_id: SceneId::new("scn_1_wide"),
            variant_of: SceneId::new("scn_1"),
            name: "Main, wide".into(),
        },
        Edit::ItemSetOpacity {
            item_id: ItemId::new("itm_2"),
            scene_id: Some(SceneId::new("scn_1_wide")),
            opacity: Finite32::new(0.5).expect("finite"),
        },
        Edit::ItemClearOverride {
            scene_id: SceneId::new("scn_1_wide"),
            item_id: ItemId::new("itm_2"),
            field: OverrideField::Opacity,
        },
        // A keyframe's own effects for the item, whole (protocol 0.63).
        Edit::ItemSetEffects {
            scene_id: SceneId::new("scn_1_wide"),
            item_id: ItemId::new("itm_2"),
            effects: keyframe_effects(),
        },
        // One effect of the keyframe's, through the `keyframe` owner.
        Edit::FilterSetEnabled {
            owner: FilterOwner::Keyframe {
                scene_id: SceneId::new("scn_1_wide"),
                item_id: ItemId::new("itm_2"),
            },
            filter_id: FilterId::new("flt_frame"),
            enabled: false,
        },
        // An item's motion modifiers, and a keyframe's own.
        Edit::ItemSetMotion {
            item_id: ItemId::new("itm_1"),
            scene_id: None,
            motion: sway(),
        },
        Edit::ItemSetMotion {
            item_id: ItemId::new("itm_2"),
            scene_id: Some(SceneId::new("scn_1_wide")),
            motion: keyframe_motion(),
        },
        // A keyframe's timing for an item in moves into it, every field, then one
        // field, then none, which clears it.
        Edit::ItemSetTiming {
            scene_id: SceneId::new("scn_1_wide"),
            item_id: ItemId::new("itm_2"),
            timing: keyframe_timing(),
        },
        Edit::ItemSetTiming {
            scene_id: SceneId::new("scn_1_wide"),
            item_id: ItemId::new("itm_3"),
            timing: KeyframeTiming {
                easing: Some(ItemEasing::Hold),
                ..KeyframeTiming::default()
            },
        },
        Edit::ItemSetTiming {
            scene_id: SceneId::new("scn_1_wide"),
            item_id: ItemId::new("itm_3"),
            timing: KeyframeTiming::default(),
        },
        // The easings `ease_in`, `hold` and `cubic_bezier`, on a preset and an item.
        Edit::TransitionUpdate {
            preset_id: TransitionPresetId::new("tr_move"),
            name: None,
            kind: None,
            duration_ms: None,
            easing: Some(Easing::EaseIn),
            patch: Settings::new(),
        },
        Edit::TransitionUpdate {
            preset_id: TransitionPresetId::new("tr_move"),
            name: None,
            kind: None,
            duration_ms: None,
            easing: Some(Easing::Hold),
            patch: Settings::new(),
        },
        Edit::TransitionUpdate {
            preset_id: TransitionPresetId::new("tr_move"),
            name: None,
            kind: None,
            duration_ms: None,
            easing: Some(Easing::CubicBezier(Bezier {
                x1: Finite32::new(0.68).expect("finite"),
                y1: Finite32::new(-0.6).expect("finite"),
                x2: Finite32::new(0.32).expect("finite"),
                y2: Finite32::new(1.6).expect("finite"),
            })),
            patch: Settings::new(),
        },
        Edit::ItemSetTransition {
            item_id: ItemId::new("itm_4"),
            transition: ItemTransition {
                easing: ItemEasing::EaseIn,
                ..ItemTransition::default()
            },
        },
    ];
    // Every property and every shape, in lists of at most 8.
    let every: Vec<MotionModifier> = MotionProperty::ALL
        .into_iter()
        .zip(MotionShape::ALL.into_iter().cycle())
        .map(|(property, shape)| MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: format!(
                "every-{}",
                serde_json::to_value(property)
                    .expect("serialises")
                    .as_str()
                    .expect("a string")
            ),
            property,
            effect: None,
            source: None,
            kind: MotionKind::Oscillate {
                shape,
                amplitude: Finite32::new(1.0).expect("finite"),
                period_ms: 2000,
                phase: Finite32::ZERO,
            },
            clock: MotionClock::Engine,
            enabled: true,
            amount: None,
        })
        .collect();
    edits.extend(
        every
            .chunks(crate::MAX_MOTION_MODIFIERS)
            .map(|motion| Edit::ItemSetMotion {
                item_id: ItemId::new("itm_3"),
                scene_id: None,
                motion: motion.to_vec(),
            }),
    );
    // A border's width pulsing on a sine.
    edits.push(Edit::ItemSetMotion {
        item_id: ItemId::new("itm_3"),
        scene_id: None,
        motion: vec![MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: "pulse-border".into(),
            property: MotionProperty::Effect,
            effect: Some(crate::MotionEffect {
                filter_id: FilterId::new("border"),
                param: "width".into(),
            }),
            source: None,
            kind: MotionKind::Oscillate {
                shape: MotionShape::Sine,
                amplitude: Finite32::new(2.0).expect("finite"),
                period_ms: 500,
                phase: Finite32::ZERO,
            },
            clock: MotionClock::Engine,
            enabled: true,
            amount: None,
        }],
    });
    // A modifier on its source's settings: one material's glow.
    edits.push(Edit::ItemSetMotion {
        item_id: ItemId::new("itm_3"),
        scene_id: None,
        motion: vec![MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: "glow".into(),
            property: MotionProperty::Source,
            effect: None,
            source: Some(crate::MotionSetting {
                param: "emissive_strength".into(),
                material: Some("led_red".into()),
            }),
            kind: MotionKind::Oscillate {
                shape: MotionShape::Square,
                amplitude: Finite32::new(1.0).expect("finite"),
                period_ms: 1000,
                phase: Finite32::ZERO,
            },
            clock: MotionClock::Engine,
            enabled: true,
            amount: None,
        }],
    });
    // A light coloured by a track's colour and by its clip's state.
    //
    edits.push(Edit::ItemSetMotion {
        item_id: ItemId::new("itm_3"),
        scene_id: None,
        motion: vec![
            MotionModifier {
                mode: crate::MappingMode::Add,
                modifier_id: "track-color".into(),
                property: MotionProperty::Source,
                effect: None,
                source: Some(crate::MotionSetting {
                    param: "color".into(),
                    material: None,
                }),
                kind: MotionKind::Data {
                    input: None,
                    key: "track/1".into(),
                    field: "color".into(),
                    range: [Finite32::ZERO, Finite32::ONE],
                    states: std::collections::BTreeMap::new(),
                    smoothing_ms: 100,
                    curve: MotionCurve::Linear,
                    from: Finite32::ZERO,
                    to: Finite32::ONE,
                    color_from: Some(crate::MotionColorFrom::Field),
                    palette: std::collections::BTreeMap::new(),
                },
                clock: MotionClock::Engine,
                enabled: true,
                amount: None,
            },
            MotionModifier {
                mode: crate::MappingMode::Add,
                modifier_id: "clip-color".into(),
                property: MotionProperty::Source,
                effect: None,
                source: Some(crate::MotionSetting {
                    param: "color".into(),
                    material: None,
                }),
                kind: MotionKind::Data {
                    input: None,
                    key: "track/1".into(),
                    field: "slots.0.state".into(),
                    range: [Finite32::ZERO, Finite32::ONE],
                    states: std::collections::BTreeMap::new(),
                    smoothing_ms: 100,
                    curve: MotionCurve::Linear,
                    from: Finite32::ZERO,
                    to: Finite32::ONE,
                    color_from: Some(crate::MotionColorFrom::Palette),
                    palette: [
                        ("recording".to_owned(), "#ff2020".to_owned()),
                        ("playing".to_owned(), "#20ff40".to_owned()),
                    ]
                    .into_iter()
                    .collect(),
                },
                clock: MotionClock::Engine,
                enabled: true,
                amount: None,
            },
        ],
    });
    // Every audio measure and curve, hearing the program mix, a bus and a
    // source.
    edits.push(Edit::ItemSetMotion {
        item_id: ItemId::new("itm_3"),
        scene_id: None,
        motion: reactive(),
    });
    // Every field, as "reset keyframe" clears them.
    edits.extend(
        [
            OverrideField::Geometry,
            OverrideField::Crop,
            OverrideField::Visible,
            OverrideField::Effects,
            OverrideField::Motion,
            OverrideField::Timing,
        ]
        .map(|field| Edit::ItemClearOverride {
            scene_id: SceneId::new("scn_1_wide"),
            item_id: ItemId::new("itm_2"),
            field,
        }),
    );
    edits
}

/// A camera motion modifier on each of `properties`: a hand-held sway.
fn camera_motion(properties: &[crate::CameraProperty]) -> Vec<crate::CameraMotionModifier> {
    properties
        .iter()
        .enumerate()
        .map(|(n, property)| crate::CameraMotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: format!("cam-{n}"),
            property: *property,
            kind: MotionKind::Wiggle {
                amplitude: Finite32::new(4.0).expect("finite"),
                frequency_hz: Finite32::new(0.4).expect("finite"),
                seed: 7,
                octaves: 2,
            },
            clock: MotionClock::Engine,
            enabled: n % 2 == 0,
            // The first sways as far as the lean knob says.
            amount: (n == 0).then(|| "lean".into()),
        })
        .collect()
}

/// What the keyframe scene `scn_1_wide` overrides.
fn item_overrides() -> Vec<ItemOverride> {
    vec![ItemOverride {
        transform: None,
        item_id: ItemId::new("itm_2"),
        geometry: Some(corner_box()),
        crop: None,
        visible: Some(false),
        opacity: Some(Finite32::new(0.5).expect("finite")),
        effects: Some(keyframe_effects()),
        motion: Some(keyframe_motion()),
        timing: Some(keyframe_timing()),
    }]
}

/// A keyframe's timing for one item: every field, the easing a curve.
fn keyframe_timing() -> KeyframeTiming {
    let f = |v: f32| Finite32::new(v).expect("finite");
    KeyframeTiming {
        delay_ms: Some(150),
        easing: Some(ItemEasing::CubicBezier(Bezier {
            x1: f(0.3),
            y1: f(-0.5),
            x2: f(0.2),
            y2: f(1.5),
        })),
        duration_ms: Some(800),
    }
}

/// A gentle sway: every kind, every option, on the properties a sway moves.
fn sway() -> Vec<MotionModifier> {
    let f = |v: f32| Finite32::new(v).expect("finite");
    vec![
        MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: "sway-x".into(),
            property: MotionProperty::X,
            effect: None,
            source: None,
            kind: MotionKind::Wiggle {
                amplitude: f(3.0),
                frequency_hz: f(0.4),
                seed: 7,
                octaves: 2,
            },
            clock: MotionClock::Engine,
            enabled: true,
            amount: None,
        },
        MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: "sway-roll".into(),
            property: MotionProperty::Rotation,
            effect: None,
            source: None,
            kind: MotionKind::Oscillate {
                shape: MotionShape::Triangle,
                amplitude: f(0.1),
                period_ms: 5000,
                phase: f(0.25),
            },
            clock: MotionClock::Shown,
            enabled: true,
            amount: None,
        },
        MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: "scroll".into(),
            property: MotionProperty::CropLeft,
            effect: None,
            source: None,
            kind: MotionKind::Drift {
                rate_per_s: f(12.0),
                wrap: Some(f(480.0)),
            },
            clock: MotionClock::Engine,
            enabled: false,
            amount: None,
        },
        MotionModifier {
            mode: crate::MappingMode::Add,
            modifier_id: "jolt".into(),
            property: MotionProperty::Y,
            effect: None,
            source: None,
            kind: MotionKind::Impulse {
                amplitude: f(18.0),
                frequency_hz: f(1.5),
                decay_per_s: f(4.0),
                duration_ms: 700,
            },
            clock: MotionClock::Triggered,
            enabled: true,
            amount: None,
        },
    ]
}

/// Lights and a speaker that follow the mix, every measure and every curve,
/// and a lever, a wheel and a pad that follow MIDI.
fn reactive() -> Vec<MotionModifier> {
    let f = |v: f32| Finite32::new(v).expect("finite");
    let audio = |audio, audio_source, measure, band: Option<(f32, f32)>, curve| MotionKind::Audio {
        audio,
        audio_source,
        measure,
        low_hz: band.map(|(low, _)| f(low)),
        high_hz: band.map(|(_, high)| f(high)),
        floor_db: f(-48.0),
        ceiling_db: f(-6.0),
        attack_ms: 5,
        release_ms: 300,
        curve,
        from: f(-0.6),
        to: Finite32::ZERO,
    };
    // The lever sets its tilt outright.
    let modifier = |id: &str, property, kind| MotionModifier {
        mode: if id == "lever" {
            crate::MappingMode::Replace
        } else {
            crate::MappingMode::Add
        },
        modifier_id: id.into(),
        property,
        effect: None,
        source: None,
        kind,
        clock: MotionClock::Engine,
        enabled: true,
        amount: None,
    };
    vec![
        modifier(
            "glow",
            MotionProperty::Opacity,
            audio(None, None, MotionMeasure::Level, None, MotionCurve::Linear),
        ),
        modifier(
            "flash",
            MotionProperty::Opacity,
            audio(
                Some(BusId::new("bus_vod")),
                None,
                MotionMeasure::Peak,
                None,
                MotionCurve::EaseIn,
            ),
        ),
        modifier(
            "kick",
            MotionProperty::Y,
            audio(None, None, MotionMeasure::Onset, None, MotionCurve::EaseOut),
        ),
        modifier(
            "bass",
            MotionProperty::Scale,
            audio(
                None,
                Some(SourceId::new("src_cam")),
                MotionMeasure::Band,
                Some((40.0, 120.0)),
                MotionCurve::EaseInOut,
            ),
        ),
        // A fader tilts it like a lever, a wheel rolls it and pressure swells it:
        // every control.
        modifier(
            "lever",
            MotionProperty::Tilt,
            MotionKind::Midi {
                control: MotionMidiControl::Cc,
                controller: Some(1),
                channel: Some(1),
                input: Some("Launch Control".into()),
                smoothing_ms: 80,
                curve: MotionCurve::EaseInOut,
                from: f(-25.0),
                to: f(25.0),
            },
        ),
        modifier(
            "wheel",
            MotionProperty::Rotation,
            MotionKind::Midi {
                control: MotionMidiControl::PitchBend,
                controller: None,
                channel: None,
                input: None,
                smoothing_ms: 0,
                curve: MotionCurve::Linear,
                from: f(-10.0),
                to: f(10.0),
            },
        ),
        modifier(
            "press",
            MotionProperty::Scale,
            MotionKind::Midi {
                control: MotionMidiControl::Pressure,
                controller: None,
                channel: Some(10),
                input: None,
                smoothing_ms: 50,
                curve: MotionCurve::EaseOut,
                from: Finite32::ZERO,
                to: f(0.5),
            },
        ),
        // A clip's state from a DAW: recording full, playing half.
        modifier(
            "clip",
            MotionProperty::Opacity,
            MotionKind::Data {
                input: Some("Studio DAW".into()),
                key: "track/1".into(),
                field: "slots.0.state".into(),
                range: [Finite32::ZERO, Finite32::ONE],
                states: [
                    ("recording".to_owned(), Finite32::ONE),
                    ("playing".to_owned(), f(0.5)),
                ]
                .into_iter()
                .collect(),
                smoothing_ms: 0,
                curve: MotionCurve::Linear,
                from: f(-1.0),
                to: Finite32::ZERO,
                color_from: None,
                palette: std::collections::BTreeMap::new(),
            },
        ),
    ]
}

/// The keyframe scene `scn_1_wide`'s own motion for `itm_2`: a pulse, defaults omitted.
fn keyframe_motion() -> Vec<MotionModifier> {
    vec![MotionModifier {
        mode: crate::MappingMode::Add,
        modifier_id: "pulse".into(),
        property: MotionProperty::Opacity,
        effect: None,
        source: None,
        kind: MotionKind::Oscillate {
            shape: MotionShape::Sine,
            amplitude: Finite32::new(0.2).expect("finite"),
            period_ms: 1000,
            phase: Finite32::ZERO,
        },
        clock: MotionClock::Engine,
        enabled: true,
        amount: None,
    }]
}

/// The effects the keyframe scene `scn_1_wide` draws `itm_2` with.
fn keyframe_effects() -> Vec<FilterInfo> {
    vec![FilterInfo {
        filter_id: FilterId::new("flt_frame"),
        kind: "vignette".into(),
        enabled: true,
        settings: vignette(),
    }]
}

/// The filter edits, on both chains of a source, and on the master stage's
/// and an output's audio chains.
fn filter_edits() -> Vec<Edit> {
    let mic = || FilterOwner::Source {
        source_id: SourceId::new("src_mic"),
    };
    let mut gain = Settings::new();
    gain.insert("gain_db", serde_json::json!(-6.0));
    vec![
        Edit::FilterAdd {
            owner: mic(),
            chain: FilterChain::Audio,
            filter_id: FilterId::new("flt_gain"),
            kind: "gain".into(),
            settings: gain.clone(),
            enabled: None,
            index: None,
        },
        Edit::FilterAdd {
            owner: FilterOwner::Source {
                source_id: SourceId::new("src_cam"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("flt_lut"),
            kind: "pack.lut".into(),
            settings: Settings::new(),
            enabled: Some(false),
            index: Some(0),
        },
        Edit::FilterSetEnabled {
            owner: mic(),
            filter_id: FilterId::new("flt_gain"),
            enabled: false,
        },
        Edit::FilterSetSettings {
            owner: mic(),
            filter_id: FilterId::new("flt_gain"),
            patch: gain,
        },
        Edit::FilterReorder {
            owner: mic(),
            filter_id: FilterId::new("flt_gain"),
            index: 0,
        },
        Edit::FilterRemove {
            owner: mic(),
            filter_id: FilterId::new("flt_gain"),
        },
        Edit::FilterAdd {
            owner: FilterOwner::Master,
            chain: FilterChain::Audio,
            filter_id: FilterId::new("flt_limit"),
            kind: "limiter".into(),
            settings: Settings::new(),
            enabled: None,
            index: None,
        },
        Edit::FilterAdd {
            owner: FilterOwner::Output {
                output_id: OutputId::new("out_rec"),
            },
            chain: FilterChain::Audio,
            filter_id: FilterId::new("flt_quiet"),
            kind: "gain".into(),
            settings: quieter(),
            enabled: None,
            index: None,
        },
        Edit::FilterAdd {
            owner: FilterOwner::Scene {
                scene_id: SceneId::new("scn_1"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("flt_grade"),
            kind: "vignette".into(),
            settings: Settings::new(),
            enabled: Some(false),
            index: None,
        },
        Edit::FilterAdd {
            owner: FilterOwner::Item {
                item_id: ItemId::new("itm_1"),
            },
            chain: FilterChain::Video,
            filter_id: FilterId::new("flt_frame"),
            kind: "vignette".into(),
            settings: Settings::new(),
            enabled: None,
            index: None,
        },
    ]
}

/// A limiter's settings, complete as the engine reports them.
fn limiter() -> Settings {
    let mut settings = Settings::new();
    settings.insert("ceiling_db", serde_json::json!(-1.0));
    settings.insert("lookahead_ms", serde_json::json!(5.0));
    settings.insert("release_ms", serde_json::json!(60.0));
    settings
}

/// A gain filter's settings, 6 dB down.
fn quieter() -> Settings {
    let mut gain = Settings::new();
    gain.insert("gain_db", serde_json::json!(-6.0));
    gain
}

/// One scene at 1280×720 and half the base rate.
fn camera_mix() -> VideoMix {
    VideoMix {
        input: MixInput::Scene {
            scene_id: SceneId::new("scn_cam"),
        },
        resolution: MixResolution {
            width: 1280,
            height: 720,
        },
        fps_divisor: 2,
    }
}

/// The program at 1280×720 and the base rate.
fn program_mix() -> VideoMix {
    VideoMix {
        input: MixInput::Program,
        resolution: MixResolution {
            width: 1280,
            height: 720,
        },
        fps_divisor: 1,
    }
}

fn mix_infos() -> Vec<VideoMixInfo> {
    vec![
        VideoMixInfo {
            mix_id: VideoMixId::new("mix_cam"),
            name: "Camera".into(),
            mix: camera_mix(),
        },
        VideoMixInfo {
            mix_id: VideoMixId::new("mix_preview"),
            name: "Preview".into(),
            mix: VideoMix {
                input: MixInput::Preview,
                ..program_mix()
            },
        },
    ]
}

/// A finite gain in dB, or a finite level.
fn db(value: f32) -> Finite32 {
    Finite32::new(value).expect("finite")
}

fn bus_infos() -> Vec<BusInfo> {
    vec![
        BusInfo {
            bus_id: BusId::new("bus_vod"),
            name: "VOD track".into(),
            gain_db: db(0.0),
            muted: false,
            monitor: Some(BusMonitor {
                device: "{0.0.0.00000000}.{headphones}".into(),
                tap: MonitorTap::PostFilters,
            }),
        },
        BusInfo {
            bus_id: BusId::master(),
            name: "Master".into(),
            gain_db: db(-3.0),
            muted: false,
            monitor: None,
        },
    ]
}

fn send_infos() -> Vec<SendInfo> {
    vec![
        SendInfo {
            source_id: SourceId::new("src_mic"),
            bus_id: BusId::new("bus_vod"),
            gain_db: db(0.0),
        },
        SendInfo {
            source_id: SourceId::new("src_mic"),
            bus_id: BusId::master(),
            gain_db: db(-6.0),
        },
    ]
}

/// A scene's metadata with every field away from its default.
fn scene_meta() -> SceneMeta {
    SceneMeta {
        labels: vec![LabelId::new("lbl_sponsor")],
        icon: Some("star".into()),
        color: Some("#1e1e2e".into()),
        favourite: true,
        show_in_multiview: false,
    }
}

/// A two-picture frame sheet of 1×1 tiles. The PNG is the 1×1 black one
/// `video.snapshot`'s example carries, so the wire example stays small; a real sheet's
/// size follows from its tiles.
/// What a phone's back camera offers, as its camera page reports it.
fn phone_controls() -> Vec<CameraControlInfo> {
    vec![
        CameraControlInfo {
            name: "zoom".into(),
            min: 100,
            max: 800,
            step: 10,
            default: 100,
            value: 250,
            auto: None,
        },
        CameraControlInfo {
            name: "exposure_compensation".into(),
            min: -300,
            max: 300,
            step: 17,
            default: 0,
            value: 0,
            auto: None,
        },
        CameraControlInfo {
            name: "focus".into(),
            min: 10,
            max: 1000,
            step: 1,
            default: 10,
            value: 10,
            auto: Some(true),
        },
        CameraControlInfo {
            name: "torch".into(),
            min: 0,
            max: 1,
            step: 1,
            default: 0,
            value: 1,
            auto: None,
        },
    ]
}

fn frame_sheet() -> FrameSheet {
    FrameSheet {
        width: 1,
        height: 1,
        columns: 2,
        rows: 1,
        tile_width: 1,
        tile_height: 1,
        frames: vec![
            SheetFrame {
                at_ms: 0,
                rev: Rev(12),
            },
            SheetFrame {
                at_ms: 101,
                rev: Rev(12),
            },
        ],
        png: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=".into(),
    }
}

/// The bindings the fixtures report: a scene switch and an output start.
fn hotkey_bindings() -> Vec<HotkeyBinding> {
    vec![
        HotkeyBinding::new(
            Chord::new("Ctrl+Digit1"),
            &Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            },
        )
        .with_labels(vec![LabelId::new("lbl_sponsor")]),
        HotkeyBinding::new(
            Chord::new("F9"),
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
    ]
}

/// The value bindings the fixtures report: a fader on a scene filter's
/// strength, and a DAW's track volume on a bus fader.
/// A channel of lights a fader and a pad drive, fading, and a power switch.
fn channels() -> Vec<crate::ChannelInfo> {
    vec![
        crate::ChannelInfo {
            name: "Cabin lights".into(),
            scene_id: Some(SceneId::new("scn_1")),
            default: Finite32::new(0.2).expect("finite"),
            inputs: vec![
                MotionKind::Midi {
                    control: MotionMidiControl::Cc,
                    controller: Some(21),
                    channel: None,
                    input: Some("Bitwig".into()),
                    smoothing_ms: 50,
                    curve: MotionCurve::Linear,
                    from: Finite32::ZERO,
                    to: Finite32::ONE,
                },
                MotionKind::Midi {
                    control: MotionMidiControl::Note,
                    controller: Some(36),
                    channel: Some(10),
                    input: None,
                    smoothing_ms: 0,
                    curve: MotionCurve::Linear,
                    from: Finite32::ZERO,
                    to: Finite32::ONE,
                },
            ],
            combine: crate::ChannelCombine::Max,
            average_ms: 100,
            rise_ms: 800,
            fall_ms: 1200,
            curve: MotionCurve::EaseIn,
            ..crate::ChannelInfo::new("lights")
        },
        crate::ChannelInfo {
            name: "Vehicle power".into(),
            on: false,
            ..crate::ChannelInfo::new("power")
        },
    ]
}

fn value_bindings() -> Vec<ValueBinding> {
    let f = |v: f32| Finite32::new(v).expect("finite");
    vec![
        ValueBinding {
            enabled: true,
            mode: crate::MappingMode::Replace,
            binding_id: "grade_fader".into(),
            input: MotionKind::Midi {
                control: MotionMidiControl::Cc,
                controller: Some(7),
                channel: Some(1),
                input: Some("Launch Control".into()),
                smoothing_ms: 50,
                curve: MotionCurve::Linear,
                from: Finite32::ZERO,
                to: Finite32::ONE,
            },
            target: ValueTarget::FilterSetting {
                owner: FilterOwner::Scene {
                    scene_id: SceneId::new("scn_1"),
                },
                filter_id: FilterId::new("flt_grade"),
                param: "strength".into(),
            },
            amount: None,
        },
        // A trim on the music bus, added to its fader and bypassed for now.
        ValueBinding {
            enabled: false,
            mode: crate::MappingMode::Add,
            binding_id: "music_volume".into(),
            input: MotionKind::Data {
                input: Some("Studio DAW".into()),
                key: "track/2".into(),
                field: "volume".into(),
                range: [Finite32::ZERO, Finite32::ONE],
                states: Default::default(),
                smoothing_ms: 50,
                curve: MotionCurve::Linear,
                from: f(-12.0),
                to: Finite32::ZERO,
                color_from: None,
                palette: std::collections::BTreeMap::new(),
            },
            target: ValueTarget::BusGain {
                bus_id: BusId::new("bus_music"),
            },
            amount: None,
        },
    ]
}

/// The controller bindings the fixtures report: a pad's note switching scene, a
/// footswitch's CC starting the stream, data triggers and an audio level.
fn controller_bindings() -> Vec<Binding> {
    vec![
        Binding::new(
            pad_trigger(),
            &Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            },
        ),
        Binding::new(
            Trigger::MidiCc {
                controller: 64,
                channel: None,
                input: None,
            },
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
        // A walker using a lever it looks at, and walking into and out of a doorway.
        Binding::new(
            Trigger::Pilot {
                item_id: ItemId::new("itm_1"),
                on: crate::PilotOn::Use,
            },
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
        Binding::new(
            Trigger::Pilot {
                item_id: ItemId::new("itm_2"),
                on: crate::PilotOn::Enter,
            },
            &Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            },
        ),
        Binding::new(
            Trigger::Pilot {
                item_id: ItemId::new("itm_2"),
                on: crate::PilotOn::Exit,
            },
            &Action::OutputStop {
                output_id: OutputId::new("out_yt"),
            },
        ),
        // Bitwig's scene 3 selected, any track's playing scene changing, and a Mod
        // crossing up and down.
        Binding::new(
            Trigger::Data {
                input: Some("Bitwig".into()),
                key: "grid".into(),
                field: "selectedScene".into(),
                on: crate::DataOn::Equals { value: "3".into() },
            },
            &Action::SceneSwitch {
                scene_id: SceneId::new("scn_1"),
                preset_id: None,
                via: Vec::new(),
            },
        ),
        Binding::new(
            Trigger::Data {
                input: None,
                key: "track/*".into(),
                field: "playing".into(),
                on: crate::DataOn::Changes,
            },
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
        Binding::new(
            Trigger::Data {
                input: None,
                key: "params".into(),
                field: "values.19".into(),
                on: crate::DataOn::Rises {
                    level: Finite32::new(0.5).expect("finite"),
                },
            },
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
        Binding::new(
            Trigger::Data {
                input: None,
                key: "params".into(),
                field: "values.20".into(),
                on: crate::DataOn::Falls {
                    level: Finite32::new(0.25).expect("finite"),
                },
            },
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
        // The music bus getting loud.
        Binding::new(
            Trigger::Audio {
                audio: Some(BusId::new("bus_music")),
                audio_source: None,
                measure: crate::MotionMeasure::Level,
                low_hz: None,
                high_hz: None,
                on: crate::DataOn::Rises {
                    level: Finite32::new(-12.0).expect("finite"),
                },
            },
            &Action::OutputStart {
                output_id: OutputId::new("out_yt"),
            },
        ),
    ]
}

/// Note 36 on channel 10 from the "Pads" input: a drum pad.
fn pad_trigger() -> Trigger {
    Trigger::MidiNote {
        note: 36,
        channel: Some(10),
        input: Some("Pads".into()),
    }
}

/// A recording profile: 12000 kbit/s VBR peaking at 20000, hardware preferred.
fn recording_profile() -> EncoderProfile {
    EncoderProfile {
        video: VideoEncoding {
            codec: VideoCodec::H264,
            rate_control: RateControl::Vbr {
                kbps: 12000,
                max_kbps: 20000,
            },
            keyframe_interval_s: 2,
            hardware: HardwarePreference::Prefer,
        },
        audio: AudioEncoding {
            codec: AudioCodec::Aac,
            kbps: 320,
        },
    }
}

fn encoder_infos() -> Vec<EncoderProfileInfo> {
    vec![
        EncoderProfileInfo {
            profile_id: EncoderProfileId::new("enc_rec"),
            name: "Recording".into(),
            profile: recording_profile(),
        },
        EncoderProfileInfo {
            profile_id: EncoderProfileId::new("enc_stream"),
            name: "Stream".into(),
            // The default on the software encoder, so a fixture uses `avoid`.
            profile: EncoderProfile {
                video: VideoEncoding {
                    hardware: HardwarePreference::Avoid,
                    ..EncoderProfile::DEFAULT.video
                },
                ..EncoderProfile::DEFAULT
            },
        },
        // HEVC and AV1 (0.41), for enhanced RTMP.
        EncoderProfileInfo {
            profile_id: EncoderProfileId::new("enc_hevc"),
            name: "HEVC stream".into(),
            profile: EncoderProfile {
                video: VideoEncoding {
                    codec: VideoCodec::Hevc,
                    hardware: HardwarePreference::Require,
                    ..EncoderProfile::DEFAULT.video
                },
                ..EncoderProfile::DEFAULT
            },
        },
        EncoderProfileInfo {
            profile_id: EncoderProfileId::new("enc_av1"),
            name: "AV1 stream".into(),
            profile: EncoderProfile {
                video: VideoEncoding {
                    codec: VideoCodec::Av1,
                    ..EncoderProfile::DEFAULT.video
                },
                ..EncoderProfile::DEFAULT
            },
        },
    ]
}

/// An RTMP output kind publishing to `url`.
fn rtmp(url: &str) -> OutputKind {
    OutputKind::Rtmp {
        target: RtmpTarget::Generic { url: url.into() },
    }
}

fn output_infos() -> Vec<OutputInfo> {
    vec![
        OutputInfo {
            output_id: OutputId::new("out_rec"),
            kind: OutputKind::Record {
                path: "/home/me/Videos/show.mp4".into(),
                container: RecordContainer::Mp4,
                folder: false,
            },
            encoder_profile: Some(EncoderProfileId::new("enc_rec")),
            filters: FilterChains {
                video: vec![],
                audio: vec![FilterInfo {
                    filter_id: FilterId::new("flt_quiet"),
                    kind: "gain".into(),
                    enabled: true,
                    settings: quieter(),
                }],
            },
            video_mix: Some(VideoMixId::new("mix_cam")),
            audio_buses: vec![BusId::new("bus_vod")],
        },
        OutputInfo {
            output_id: OutputId::new("out_yt"),
            kind: rtmp("rtmp://a.rtmp.youtube.com/live2"),
            encoder_profile: None,
            filters: FilterChains::default(),
            video_mix: None,
            audio_buses: vec![BusId::master()],
        },
    ]
}

pub(crate) fn actions() -> Vec<Action> {
    vec![
        Action::OutputStart {
            output_id: OutputId::new("out_yt"),
        },
        Action::OutputStop {
            output_id: OutputId::new("out_yt"),
        },
        Action::OutputToggle {
            output_id: OutputId::new("out_yt"),
        },
        Action::OutputSetKey {
            output_id: OutputId::new("out_yt"),
            key: SecretString::new("fixture-key-0000"),
        },
        Action::OutputClearKey {
            output_id: OutputId::new("out_yt"),
        },
        Action::LiveSet {
            gesture_id: GestureId::new("drag_1"),
            values: live_values(),
        },
        Action::LiveCancel {
            gesture_id: GestureId::new("drag_1"),
        },
        Action::YoutubeSignIn,
        Action::YoutubeSignOut,
        Action::YoutubeCreateBroadcast {
            title: "Friday stream".into(),
            description: "Building JStream live.".into(),
            scheduled_start_time: "2026-10-16T19:00:00Z".into(),
            privacy: BroadcastPrivacy::Unlisted,
            made_for_kids: false,
        },
        Action::YoutubeBindBroadcast {
            broadcast_id: "dQw4w9WgXcQ".into(),
            stream_id: Some("UCfixturechannelfixturestream1".into()),
        },
        Action::YoutubeBindBroadcast {
            broadcast_id: "dQw4w9WgXcQ".into(),
            stream_id: None,
        },
        Action::YoutubeTransitionBroadcast {
            broadcast_id: "dQw4w9WgXcQ".into(),
            to: BroadcastTransition::Testing,
        },
        Action::YoutubeTransitionBroadcast {
            broadcast_id: "dQw4w9WgXcQ".into(),
            to: BroadcastTransition::Live,
        },
        Action::YoutubeTransitionBroadcast {
            broadcast_id: "dQw4w9WgXcQ".into(),
            to: BroadcastTransition::Complete,
        },
        Action::AudioResetLoudness {},
        Action::PreviewSubscribe {
            channel: 1,
            max_width: Some(960),
            max_height: None,
            fps: Some(30),
            codecs: vec![PreviewCodec::H264, PreviewCodec::Jpeg],
            scene_id: None,
            source: None,
            source_id: None,
        },
        Action::PreviewUnsubscribe { channel: 1 },
        Action::PreviewShow {
            channel: 1,
            scene_id: Some(SceneId::new("scn_2")),
        },
        Action::PreviewShow {
            channel: 1,
            scene_id: None,
        },
        Action::PreviewRequestKeyframe { channel: 1 },
        Action::PreviewSetView {
            channel: 1,
            view: Some(SceneCamera::framing(CameraCanvas::DEFAULT)),
        },
        Action::PreviewSetView {
            channel: 1,
            view: None,
        },
        Action::CameraAttach {
            source_id: SourceId::new("src_phone"),
            audio_channels: 1,
        },
        Action::CameraDetach {
            source_id: SourceId::new("src_phone"),
        },
        Action::CameraReportControls {
            source_id: SourceId::new("src_phone"),
            controls: phone_controls(),
        },
        Action::CameraReportControls {
            source_id: SourceId::new("src_phone"),
            controls: Vec::new(),
        },
        Action::PreviewReport {
            view: "projector:program".into(),
            counts: crate::ViewCounts {
                received: 300,
                shown: 299,
                skipped: 1,
                placeholders: 1,
                ..crate::ViewCounts::default()
            },
        },
        Action::SceneSwitch {
            scene_id: SceneId::new("scn_2"),
            preset_id: None,
            via: Vec::new(),
        },
        Action::SceneSwitch {
            scene_id: SceneId::new("scn_1"),
            preset_id: Some(TransitionPresetId::new("tr_move")),
            via: Vec::new(),
        },
        // A Move through two keyframes on its way.
        Action::SceneSwitch {
            scene_id: SceneId::new("scn_1_close"),
            preset_id: Some(TransitionPresetId::new("tr_move")),
            via: vec![SceneId::new("scn_1_wide"), SceneId::new("scn_1_side")],
        },
        Action::StudioSetPreview {
            scene_id: SceneId::new("scn_1"),
        },
        // Warming a scene ahead of a switch, and letting it go.
        Action::SceneWarm {
            scene_id: SceneId::new("scn_2"),
        },
        Action::SceneCool {
            scene_id: SceneId::new("scn_2"),
        },
        Action::StudioSetWarm {
            scenes: 2,
            gpu_mib: Some(1024),
        },
        Action::StudioSetWarm {
            scenes: 3,
            gpu_mib: None,
        },
        // The 3D rendering switches.
        Action::StudioSetRendering {
            change: crate::RenderFeaturesChange {
                shadows: Some(false),
                volumetric_fog: Some(true),
                model_post_antialiasing: Some(crate::PostAntialiasing::Fxaa),
                model_temporal_history: Some(80),
                ..crate::RenderFeaturesChange::default()
            },
        },
        Action::SceneZoomCamera {
            scene_id: SceneId::new("scn_1"),
            steps: -2,
        },
        // A scene camera's live aim.
        Action::SceneDriveCamera {
            scene_id: SceneId::new("scn_1"),
            pan: Some(8),
            tilt: Some(-3),
            zoom: None,
        },
        Action::SceneAimCamera {
            scene_id: SceneId::new("scn_1"),
            aim: crate::CameraAim {
                pan_deg: crate::Finite32::new(-20.0),
                tilt_deg: crate::Finite32::new(5.0),
                zoom: crate::Finite32::new(2.0),
            },
            speed: Some(12),
        },
        // Pilot mode.
        Action::PilotSetEnabled {
            scene_id: None,
            enabled: crate::PilotSwitch::Toggle,
            mode: None,
            vehicle: None,
        },
        Action::PilotSetEnabled {
            scene_id: Some(SceneId::new("scn_1")),
            enabled: crate::PilotSwitch::On,
            mode: Some(crate::PilotMode::Fly),
            vehicle: None,
        },
        Action::PilotSetEnabled {
            scene_id: Some(SceneId::new("scn_1")),
            enabled: crate::PilotSwitch::On,
            mode: Some(crate::PilotMode::Vehicle),
            vehicle: Some(crate::PilotVehicle {
                item_id: ItemId::new("itm_ship"),
                handling: crate::PilotHandling::FreeFlight,
                max_speed_mps: Some(crate::Finite32::new(40.0).expect("finite")),
                nose_deg: crate::Finite32::new(180.0).expect("finite"),
            }),
        },
        Action::PilotSetEnabled {
            scene_id: None,
            enabled: crate::PilotSwitch::On,
            mode: None,
            vehicle: Some(crate::PilotVehicle {
                item_id: ItemId::new("itm_cart"),
                handling: crate::PilotHandling::Ground,
                max_speed_mps: None,
                nose_deg: crate::Finite32::ZERO,
            }),
        },
        Action::PilotInput {
            scene_id: SceneId::new("scn_1"),
            controls: crate::PilotControls {
                moves: [
                    crate::Finite32::ZERO,
                    crate::Finite32::ZERO,
                    crate::Finite32::ONE,
                ],
                look: [
                    crate::Finite32::new(2.5).expect("finite"),
                    crate::Finite32::new(-1.0).expect("finite"),
                ],
                run: true,
                jump: true,
                roll: crate::Finite32::new(-0.5).expect("finite"),
                use_item: true,
            },
        },
        // PTZ heads.
        Action::PtzDrive {
            camera: "close".into(),
            pan: -12,
            tilt: 4,
            zoom: 0,
        },
        Action::PtzAim {
            camera: "close".into(),
            pose: crate::PtzPose {
                pan: Some(-1200),
                tilt: Some(300),
                zoom: Some(0x2000),
                focus: None,
            },
            speed: Some(12),
        },
        Action::PtzHome {
            camera: "wide".into(),
        },
        Action::PtzRecall {
            camera: "wide".into(),
            preset: 2,
        },
        Action::PtzStore {
            camera: "wide".into(),
            preset: 3,
        },
        Action::PtzFocus {
            camera: "close".into(),
            focus: crate::PtzFocus::Auto,
            speed: None,
        },
        Action::PtzFocus {
            camera: "close".into(),
            focus: crate::PtzFocus::Manual,
            speed: None,
        },
        Action::PtzFocus {
            camera: "close".into(),
            focus: crate::PtzFocus::OnePush,
            speed: None,
        },
        Action::PtzFocus {
            camera: "close".into(),
            focus: crate::PtzFocus::Near,
            speed: Some(3),
        },
        Action::PtzFocus {
            camera: "close".into(),
            focus: crate::PtzFocus::Far,
            speed: None,
        },
        Action::PtzFocus {
            camera: "close".into(),
            focus: crate::PtzFocus::Stop,
            speed: None,
        },
        Action::SceneSetKeyframe {
            scene_id: SceneId::new("scn_panels"),
            keyframe_id: Some(SceneId::new("scn_panels_wide")),
            preset_id: Some(TransitionPresetId::new("tr_move")),
        },
        Action::SceneSetKeyframe {
            scene_id: SceneId::new("scn_panels"),
            keyframe_id: None,
            preset_id: None,
        },
        Action::PairingStart,
        Action::PairingAnswer {
            ask_id: "ask_1".into(),
            allow: true,
        },
        Action::PairingAnswer {
            ask_id: "ask_2".into(),
            allow: false,
        },
        Action::DeviceRevoke {
            device_id: DeviceId::new("dev_1"),
        },
        Action::AgentApprove {
            approval_id: "apr_1".into(),
            decision: crate::ApprovalDecision::AllowOnce,
        },
        Action::AgentApprove {
            approval_id: "apr_2".into(),
            decision: crate::ApprovalDecision::AlwaysAllow,
        },
        Action::AgentApprove {
            approval_id: "apr_3".into(),
            decision: crate::ApprovalDecision::Deny,
        },
        Action::AgentForget {
            client_name: "claude-code".into(),
            transport: crate::AgentTransport::Websocket,
        },
        Action::UiSettingsSet {
            key: "workspace.dock".into(),
            value: Some(serde_json::json!({"version": 1, "current": "Live"})),
        },
        Action::PluginInstall {
            plugin_id: PluginId::new("plg_1"),
            path: "/home/me/plugins/chat-scenes".into(),
            grant: PluginGrant {
                classes: BTreeSet::from([PluginClass::Read, PluginClass::Edit, PluginClass::Live]),
                hosts: vec!["https://api.example.com:443".into()],
                folders: vec!["/home/me/clips".into()],
            },
        },
        Action::PluginGrant {
            plugin_id: PluginId::new("plg_1"),
            grant: PluginGrant {
                classes: BTreeSet::from([PluginClass::Outputs]),
                ..PluginGrant::default()
            },
        },
        Action::PluginEnable {
            plugin_id: PluginId::new("plg_1"),
        },
        Action::PluginUninstall {
            plugin_id: PluginId::new("plg_1"),
        },
        Action::EffectEnable {
            kind_id: "fx/blur".into(),
        },
        Action::PluginClapRescan,
        Action::CodecDownload {
            download_id: "openh264".into(),
        },
        Action::CodecDelete {
            download_id: "openh264".into(),
        },
        Action::PackWrite {
            pack: "glow".into(),
            files: vec![
                PackFile {
                    path: "effect.toml".into(),
                    content: PackContent::Text("[pack]\nid = \"glow\"\nname = \"Glow\"\n".into()),
                },
                PackFile {
                    path: "images/noise.png".into(),
                    content: PackContent::Base64("iVBORw0KGgo=".into()),
                },
            ],
        },
        Action::PackDelete {
            pack: "glow".into(),
        },
        Action::ValuesSet {
            name: "status.text".into(),
            value: Some(json!({ "label": "On air", "count": 3, "note": null })),
        },
        Action::ValuesSet {
            name: "counter.a".into(),
            value: None,
        },
        Action::PrivacySet { on: true },
        Action::CollectionOpen {
            path: "C:/Users/me/Videos/Show/show.json".into(),
            discard_unsaved: false,
        },
        Action::CollectionOpen {
            path: "/home/me/shows/talk.json".into(),
            discard_unsaved: true,
        },
        Action::CollectionNew {
            path: "/home/me/shows/talk.json".into(),
            discard_unsaved: false,
        },
        Action::CollectionSaveAs {
            path: "D:/Projects/show copy.json".into(),
        },
        Action::CollectionSave,
        Action::CollectionRevert,
        Action::PreviewSubscribe {
            channel: 2,
            max_width: None,
            max_height: None,
            fps: None,
            codecs: Vec::new(),
            scene_id: Some(SceneId::new("scn_2")),
            source: None,
            source_id: None,
        },
        Action::PreviewSubscribe {
            channel: 3,
            max_width: Some(480),
            max_height: Some(270),
            fps: None,
            codecs: Vec::new(),
            scene_id: None,
            source: Some(PreviewDraft {
                kind: "webcam".into(),
                settings: Settings(std::collections::BTreeMap::from([(
                    "device".to_owned(),
                    serde_json::json!("usb-cam-1"),
                )])),
            }),
            source_id: None,
        },
        Action::PreviewSubscribe {
            channel: 4,
            max_width: None,
            max_height: None,
            fps: None,
            codecs: Vec::new(),
            scene_id: None,
            source: None,
            source_id: Some(SourceId::new("src_cam")),
        },
        Action::SceneSwitchAndWatch {
            scene_id: SceneId::new("scn_1"),
            preset_id: None,
            strip: FrameStrip::new(7, 100),
            via: Vec::new(),
        },
        Action::ItemShow {
            item_id: ItemId::new("itm_1"),
            scene_id: None,
        },
        Action::ItemHide {
            item_id: ItemId::new("itm_1"),
            scene_id: Some(SceneId::new("scn_1")),
        },
        Action::ItemToggle {
            item_id: ItemId::new("itm_1"),
            scene_id: None,
        },
        // Fires an item's triggered motion: one modifier, then all of them.
        Action::ItemTriggerMotion {
            item_id: ItemId::new("itm_1"),
            modifier_id: Some("jolt".into()),
        },
        Action::ItemTriggerMotion {
            item_id: ItemId::new("itm_1"),
            modifier_id: None,
        },
        // Timelines.
        Action::TimelinePlay {
            delay_ms: None,
            timeline_id: TimelineId::new("tl_volley"),
        },
        Action::TimelineSeek {
            timeline_id: TimelineId::new("tl_volley"),
            at_ms: 1500,
        },
        Action::TimelineStop {
            timeline_id: TimelineId::new("tl_volley"),
        },
        // Channels.
        Action::ChannelSetValue {
            channel_id: "lights".into(),
            value: Finite32::new(0.75).expect("finite"),
            fade_ms: Some(800),
        },
        Action::ChannelSwitch {
            channel_id: "power".into(),
            to: crate::ChannelSwitch::Toggle,
        },
        Action::ChannelSwitch {
            channel_id: "power".into(),
            to: crate::ChannelSwitch::On,
        },
        Action::ChannelSwitch {
            channel_id: "power".into(),
            to: crate::ChannelSwitch::Off,
        },
        Action::ChannelNudge {
            channel_id: "lights".into(),
            by: Finite32::new(-0.1).expect("finite"),
            fade_ms: None,
        },
        Action::ChannelSwitch {
            channel_id: "power".into(),
            to: crate::ChannelSwitch::HoldOn,
        },
        Action::ChannelSwitch {
            channel_id: "power".into(),
            to: crate::ChannelSwitch::HoldOff,
        },
        Action::SourceRestart {
            source_id: SourceId::new("src_1"),
        },
        // Mutes: every way, on a source and on a bus.
        Action::SourceMute {
            source_id: SourceId::new("src_mic"),
            to: crate::MuteTo::Muted,
        },
        Action::SourceMute {
            source_id: SourceId::new("src_mic"),
            to: crate::MuteTo::Unmuted,
        },
        Action::SourceMute {
            source_id: SourceId::new("src_mic"),
            to: crate::MuteTo::PushToTalk,
        },
        Action::BusMute {
            bus_id: BusId::new("bus_music"),
            to: crate::MuteTo::Toggle,
        },
        Action::BusMute {
            bus_id: BusId::master(),
            to: crate::MuteTo::PushToMute,
        },
        Action::SourceSeek {
            source_id: SourceId::new("src_1"),
            at_ms: 90_000,
        },
        // The media clock, held and stepped to render frame by frame.
        Action::ClockHold,
        Action::ClockStep { ms: 33 },
        Action::ClockRelease,
        // Running a show.
        Action::ShowPlay {
            show_id: crate::ShowId::new("evening"),
            bookmark_id: None,
            rehearse: false,
        },
        Action::ShowPlay {
            show_id: crate::ShowId::new("evening"),
            bookmark_id: Some("demo".into()),
            rehearse: true,
        },
        Action::ShowContinue,
        Action::ShowBack,
        Action::ShowSkip,
        Action::ShowGoTo {
            show_id: crate::ShowId::new("evening"),
            bookmark_id: "demo".into(),
        },
        Action::ShowGoToNumber { number: 2 },
        Action::ShowSeek { at_ms: 95_000 },
        Action::ShowArm {
            at_ms: Some(120_000),
        },
        Action::ShowArm { at_ms: None },
        Action::ShowPause,
        Action::ShowStop,
        // Overlays over program, with or without a show.
        Action::OverlayShow {
            scene_id: SceneId::new("scn_panels"),
        },
        Action::OverlayHide {
            scene_id: SceneId::new("scn_panels"),
        },
        Action::OverlayToggle {
            scene_id: SceneId::new("scn_panels"),
        },
    ]
}

/// A show with every track, two bookmarks, a loop, and an end that goes to a bookmark.
fn show() -> crate::ShowInfo {
    crate::ShowInfo {
        name: "Evening show".into(),
        program: vec![
            crate::ProgramClip {
                clip_id: "intro".into(),
                scene_id: SceneId::new("scn_1"),
                length_ms: 30_000,
                preset_id: None,
            },
            crate::ProgramClip {
                clip_id: "main".into(),
                scene_id: SceneId::new("scn_2"),
                length_ms: 90_000,
                preset_id: Some(crate::TransitionPresetId::new("fade")),
            },
        ],
        overlays: vec![crate::OverlayTrack {
            muted: false,
            track_id: "v2".into(),
            name: "Lower thirds".into(),
            clips: vec![crate::OverlayClip {
                clip_id: "logo".into(),
                scene_id: SceneId::new("scn_panels"),
                start_ms: 10_000,
                length_ms: 60_000,
                fade_in_ms: 500,
                fade_out_ms: 0,
            }],
        }],
        keyframes: vec![crate::KeyframeMarker {
            marker_id: "wide".into(),
            at_ms: 45_000,
            keyframe_id: Some(SceneId::new("scn_panels_wide")),
            preset_id: None,
        }],
        sequences: vec![crate::SequenceTrack {
            muted: false,
            track_id: "s1".into(),
            name: String::new(),
            cues: vec![
                crate::ShowCue::new(
                    "volley",
                    30_000,
                    &Action::TimelinePlay {
                        timeline_id: TimelineId::new("tl_volley"),
                        delay_ms: None,
                    },
                ),
                crate::ShowCue::new(
                    "lights_on",
                    31_000,
                    &Action::ChannelSwitch {
                        channel_id: "power".into(),
                        to: crate::ChannelSwitch::On,
                    },
                ),
            ],
        }],
        audio: vec![crate::AudioTrack {
            muted: false,
            track_id: "a1".into(),
            name: "Music".into(),
            clips: vec![crate::AudioClip {
                clip_id: "bed".into(),
                source_id: SourceId::new("src_music"),
                start_ms: 0,
                length_ms: 30_000,
                fade_in_ms: 2000,
                fade_out_ms: 3000,
                gain_db: Finite32::new(-6.0).expect("finite"),
            }],
        }],
        bookmarks: vec![
            crate::ShowBookmark {
                bookmark_id: "start".into(),
                name: "Start".into(),
                at_ms: 30_000,
                pausing: true,
                preset_id: None,
                continue_after_ms: Some(60_000),
                note: "Wait for the host's cue".into(),
            },
            crate::ShowBookmark {
                bookmark_id: "demo".into(),
                name: "Demo".into(),
                at_ms: 60_000,
                pausing: false,
                preset_id: Some(crate::TransitionPresetId::new("fade")),
                continue_after_ms: None,
                note: String::new(),
            },
        ],
        loops: vec![crate::ShowLoop {
            loop_id: "waiting_room".into(),
            name: "Waiting room".into(),
            start_ms: 0,
            end_ms: 30_000,
            preset_id: None,
            leave: crate::LoopLeave::AtOnce,
        }],
        end: crate::ShowEnd::GoTo {
            bookmark_id: "start".into(),
        },
        preset_id: Some(crate::TransitionPresetId::new("fade")),
        image_ms: 8000,
        next_monitor: crate::NextMonitor::Still,
        planned_ms: Some(3_600_000),
        ..crate::ShowInfo::new("evening")
    }
}

/// A timeline that runs a sequence of cues and loops a range of it.
fn volley() -> TimelineInfo {
    let show = |at_ms: u32, item: &str| {
        TimelineCue::new(
            at_ms,
            &Action::ItemShow {
                item_id: ItemId::new(item),
                scene_id: None,
            },
        )
    };
    let point = |at_ms: u32, value: f32, curve: crate::LaneCurve| crate::LanePoint {
        at_ms,
        value: Finite32::new(value).expect("finite"),
        curve,
    };
    TimelineInfo {
        folder: None,
        lanes: vec![
            crate::TimelineLane {
                target: crate::LaneTarget {
                    channel: "lights".into(),
                },
                points: vec![
                    point(500, 1.0, crate::LaneCurve::EaseOut),
                    point(1500, 0.6, crate::LaneCurve::EaseIn),
                    point(2400, 0.8, crate::LaneCurve::EaseInOut),
                    point(3000, 0.2, crate::LaneCurve::Linear),
                ],
                on: true,
            },
            crate::TimelineLane {
                target: crate::LaneTarget {
                    channel: "strobe".into(),
                },
                points: vec![
                    point(0, 0.0, crate::LaneCurve::Linear),
                    point(1500, 1.0, crate::LaneCurve::Hold),
                    point(1950, 0.0, crate::LaneCurve::Hold),
                ],
                on: false,
            },
        ],
        starts: vec![
            crate::TimelineTrigger::Channel {
                channel_id: "power".into(),
                edge: crate::ChannelEdge::Rises,
                level: Some(Finite32::new(0.75).expect("finite")),
                delay_ms: 0,
            },
            crate::TimelineTrigger::Channel {
                channel_id: "power".into(),
                edge: crate::ChannelEdge::On,
                level: None,
                delay_ms: 250,
            },
            crate::TimelineTrigger::Scene {
                scene_id: SceneId::new("scn_1"),
                edge: crate::SceneEdge::Shown,
                delay_ms: 0,
            },
            crate::TimelineTrigger::Keyframe {
                scene_id: SceneId::new("scn_1"),
                keyframe_id: Some(SceneId::new("scn_1_wide")),
                edge: crate::KeyframeEdge::Loads,
                delay_ms: 500,
            },
            crate::TimelineTrigger::Timeline {
                timeline_id: TimelineId::new("tl_once"),
                edge: crate::TimelineEdge::Ends,
                delay_ms: 0,
            },
            crate::TimelineTrigger::Timeline {
                timeline_id: TimelineId::new("tl_pulse"),
                edge: crate::TimelineEdge::Loops,
                delay_ms: 0,
            },
        ],
        stops: vec![
            crate::TimelineTrigger::Channel {
                channel_id: "power".into(),
                edge: crate::ChannelEdge::Falls,
                level: None,
                delay_ms: 0,
            },
            crate::TimelineTrigger::Channel {
                channel_id: "power".into(),
                edge: crate::ChannelEdge::Off,
                level: None,
                delay_ms: 0,
            },
            crate::TimelineTrigger::Scene {
                scene_id: SceneId::new("scn_1"),
                edge: crate::SceneEdge::Hidden,
                delay_ms: 0,
            },
            crate::TimelineTrigger::Keyframe {
                scene_id: SceneId::new("scn_1"),
                keyframe_id: None,
                edge: crate::KeyframeEdge::Leaves,
                delay_ms: 0,
            },
            crate::TimelineTrigger::Timeline {
                timeline_id: TimelineId::new("tl_other"),
                edge: crate::TimelineEdge::Starts,
                delay_ms: 0,
            },
        ],
        labels: vec![LabelId::new("lbl_sponsor")],
        timeline_id: TimelineId::new("tl_volley"),
        name: "Volley".into(),
        duration_ms: 4000,
        looping: TimelineLoop::Range {
            from_ms: 1500,
            to_ms: 3300,
        },
        cues: vec![
            TimelineCue::new(
                0,
                &Action::SceneSwitch {
                    scene_id: SceneId::new("scn_2"),
                    preset_id: None,
                    via: Vec::new(),
                },
            ),
            show(1500, "itm_1"),
            TimelineCue::new(
                1950,
                &Action::ItemTriggerMotion {
                    item_id: ItemId::new("itm_1"),
                    modifier_id: None,
                },
            ),
            TimelineCue::new(
                2400,
                &Action::SourceRestart {
                    source_id: SourceId::new("src_1"),
                },
            ),
            TimelineCue::new(
                2850,
                &Action::ValuesSet {
                    name: "status.text".into(),
                    value: Some(json!("Fire")),
                },
            ),
            TimelineCue::new(
                3000,
                &Action::TimelinePlay {
                    delay_ms: Some(1500),
                    timeline_id: TimelineId::new("tl_other"),
                },
            ),
        ],
    }
}

/// A short timeline that toggles an item, repeating as `looping` says.
fn pulse(looping: TimelineLoop) -> TimelineInfo {
    TimelineInfo {
        folder: None,
        lanes: Vec::new(),
        starts: Vec::new(),
        stops: Vec::new(),
        labels: Vec::new(),
        timeline_id: TimelineId::new(match looping {
            TimelineLoop::Loop => "tl_pulse",
            _ => "tl_once",
        }),
        name: String::new(),
        duration_ms: 500,
        looping,
        cues: vec![
            TimelineCue::new(
                0,
                &Action::ItemToggle {
                    item_id: ItemId::new("itm_1"),
                    scene_id: None,
                },
            ),
            TimelineCue::new(
                250,
                &Action::TimelineStop {
                    timeline_id: TimelineId::new("tl_volley"),
                },
            ),
        ],
    }
}

/// A two-item drag: one item moved, the other cropped.
fn live_values() -> Vec<Edit> {
    vec![
        Edit::ItemSetGeometry {
            item_id: ItemId::new("itm_1"),
            scene_id: None,
            geometry: corner_box(),
        },
        Edit::ItemSetCrop {
            item_id: ItemId::new("itm_2"),
            scene_id: None,
            crop: Crop {
                left: 4,
                top: 0,
                right: 4,
                bottom: 0,
            },
        },
    ]
}

pub(crate) fn queries() -> Vec<Query> {
    vec![
        Query::SceneList,
        Query::OutputStatus {
            output_id: OutputId::new("out_yt"),
        },
        Query::SourceList,
        Query::ItemList {
            scene_id: SceneId::new("scn_1"),
        },
        Query::StateGet,
        Query::StatePreview {
            edits: vec![Edit::SceneRename {
                scene_id: SceneId::new("scn_1"),
                name: "Wide".into(),
            }],
            expected_rev: Some(Rev(12)),
        },
        Query::LabelMembers {
            label_id: LabelId::new("lbl_sponsor"),
        },
        Query::VideoSnapshot,
        Query::KindList,
        Query::KindDescribe {
            kind_id: "color".into(),
            source_id: None,
        },
        Query::KindDescribe {
            kind_id: "model".into(),
            source_id: Some(SourceId::new("src_robot")),
        },
        Query::OutputList,
        Query::StudioGet,
        Query::PrivacyGet,
        Query::EncoderList,
        Query::VideoMixList,
        Query::CaptureTargets,
        Query::PtzList,
        Query::SceneCameraAim {
            scene_id: SceneId::new("scn_1"),
        },
        Query::SceneDrawnCamera {
            scene_id: SceneId::new("scn_1"),
        },
        Query::ScenePilot {
            scene_id: SceneId::new("scn_1"),
        },
        Query::JtunnelSenders,
        Query::CastDevices,
        Query::CameraControls {
            source_id: SourceId::new("src_phone"),
        },
        Query::FontList,
        Query::ValuesList { prefix: None },
        Query::ValuesList {
            prefix: Some("status".into()),
        },
        Query::PackList,
        Query::PackRead {
            pack: "glow".into(),
            path: None,
        },
        Query::PackRead {
            pack: "glow".into(),
            path: Some("images/noise.png".into()),
        },
        Query::ProfileGet {
            seconds: None,
            top: None,
        },
        Query::ProfileGet {
            seconds: Some(10),
            top: Some(5),
        },
        Query::QualityProbe {
            stream: crate::ProbeStream::Output {
                output_id: OutputId::new("out_1"),
            },
            frames: None,
        },
        Query::QualityProbe {
            stream: crate::ProbeStream::Output {
                output_id: OutputId::new("out_1"),
            },
            frames: Some(5),
        },
        Query::LiveList,
        Query::YoutubeStatus,
        Query::YoutubeListBroadcasts {
            status: BroadcastListStatus::All,
            broadcast_type: BroadcastType::All,
            page_token: None,
        },
        Query::YoutubeListBroadcasts {
            status: BroadcastListStatus::Upcoming,
            broadcast_type: BroadcastType::Event,
            page_token: Some("CAEQAA".into()),
        },
        Query::YoutubeListBroadcasts {
            status: BroadcastListStatus::Active,
            broadcast_type: BroadcastType::Persistent,
            page_token: None,
        },
        Query::YoutubeListBroadcasts {
            status: BroadcastListStatus::Completed,
            broadcast_type: BroadcastType::All,
            page_token: None,
        },
        Query::YoutubeListStreams {
            page_token: Some("CAEQAA".into()),
        },
        Query::BusList,
        Query::DeletePlan {
            target: DeleteTarget::Scene {
                scene_id: SceneId::new("scn_mask"),
            },
        },
        Query::DeletePlan {
            target: DeleteTarget::Source {
                source_id: SourceId::new("src_cam"),
            },
        },
        Query::DeletePlan {
            target: DeleteTarget::Folder {
                folder_id: FolderId::new("fld_shows"),
            },
        },
        Query::DeletePlan {
            target: DeleteTarget::Label {
                label_id: LabelId::new("lbl_sponsor"),
            },
        },
        Query::DeletePlan {
            target: DeleteTarget::Bus {
                bus_id: BusId::new("bus_vod"),
            },
        },
        Query::DeviceList,
        Query::AgentApproved,
        Query::ActivityList {
            after_seq: None,
            limit: None,
        },
        Query::ActivityList {
            after_seq: Some(41),
            limit: Some(20),
        },
        Query::UiSettingsGet {
            key: "workspace.dock".into(),
        },
        Query::PluginList,
        Query::PluginClapScan,
        Query::CodecDownloads,
        Query::CollectionInfo,
        Query::YoutubeStats,
        Query::SourceSizes,
        Query::FilterAssets,
        Query::VideoFrames {
            strip: FrameStrip {
                count: 4,
                interval_ms: 150,
                delay_ms: 300,
            },
            scene_id: Some(SceneId::new("scn_1")),
        },
        Query::DataList,
        Query::DataGet {
            input: "Bitwig".into(),
            key: "track/0".into(),
        },
        Query::MidiLastControls,
        Query::MidiLastNotes,
        Query::ChannelValues,
    ]
}

/// A live broadcast's audience, every count reported.
fn quality_probe() -> crate::QualityProbeInfo {
    let db = |v: f32| Finite32::new(v).expect("finite");
    let frame = |pts_us, psnr_y, psnr, ssim_y| crate::FrameQuality {
        pts_us,
        psnr_y: db(psnr_y),
        psnr: db(psnr),
        ssim_y: db(ssim_y),
    };
    crate::QualityProbeInfo {
        encoder: "OpenH264 (Cisco Systems, software)".into(),
        hardware: false,
        decoder: "OpenH264 decoder (Cisco Systems, software)".into(),
        width: 1280,
        height: 720,
        frames: vec![
            frame(2_000_000, 42.5, 44.0, 0.985),
            frame(2_033_333, 41.5, 43.0, 0.975),
        ],
        psnr_y: db(42.0),
        psnr: db(43.5),
        ssim_y: db(0.98),
    }
}

fn profile_info() -> ProfileInfo {
    let ms = |value: f32| Finite32::new(value).expect("finite");
    ProfileInfo {
        seconds: ms(5.0),
        frame_budget_ms: ms(33.333),
        gpu_timing: false,
        thread_cpu: true,
        drawers: vec![DrawerProfile {
            drawer: Drawer::Program,
            frames: 300,
            frame_ms: ms(9.5),
            frame_p95_ms: ms(12.25),
            frame_max_ms: ms(21.0),
            over_budget: 2,
            skipped: 1,
            model_resolution: 85,
            model_frames_reduced: 120,
            preview_skipped: 4,
            submits: ms(42.5),
            phases: PhaseProfile {
                uploads_ms: ms(1.25),
                captures_ms: ms(0.5),
                chains_ms: ms(5.5),
                passes_ms: ms(1.0),
                finish_ms: ms(1.25),
            },
        }],
        units: vec![
            UnitProfile {
                drawer: Drawer::Program,
                unit: ProfileUnit::ItemEffects {
                    scene_id: SceneId::new("scn_1"),
                    item_id: ItemId::new("itm_1"),
                },
                frames: 300,
                ms: ms(4.0),
                recent_max_ms: ms(6.5),
                share: ms(0.42),
                gpu_ms: Some(ms(3.5)),
                gpu_parts: vec![
                    GpuPartProfile {
                        part: GpuPart::ShadowMaps,
                        gpu_ms: ms(0.5),
                    },
                    GpuPartProfile {
                        part: GpuPart::Model,
                        gpu_ms: ms(2.0),
                    },
                    GpuPartProfile {
                        part: GpuPart::ViewDepth,
                        gpu_ms: ms(0.25),
                    },
                    GpuPartProfile {
                        part: GpuPart::Surface,
                        gpu_ms: ms(0.25),
                    },
                    GpuPartProfile {
                        part: GpuPart::Filter { index: 0 },
                        gpu_ms: ms(0.75),
                    },
                ],
            },
            UnitProfile {
                drawer: Drawer::Program,
                unit: ProfileUnit::Upload {
                    source_id: SourceId::new("src_browser"),
                },
                frames: 150,
                ms: ms(1.5),
                recent_max_ms: ms(2.0),
                share: ms(0.08),
                gpu_ms: None,
                gpu_parts: Vec::new(),
            },
        ]
        .into_iter()
        .chain(
            [
                ProfileUnit::Capture {
                    source_id: Some(SourceId::new("src_display")),
                },
                ProfileUnit::SourceChain {
                    source_id: SourceId::new("src_shader"),
                },
                ProfileUnit::SceneChain {
                    scene_id: SceneId::new("scn_2"),
                },
                ProfileUnit::PlacedChain {
                    source_id: SourceId::new("src_scene"),
                    scene_id: SceneId::new("scn_2"),
                },
                ProfileUnit::ScenePass {
                    scene_id: SceneId::new("scn_2"),
                },
                ProfileUnit::Composite,
                ProfileUnit::MasterChain { mix_id: None },
                ProfileUnit::OutputChain {
                    output_id: OutputId::new("out_yt"),
                },
            ]
            .into_iter()
            .map(|unit| UnitProfile {
                drawer: Drawer::Preview,
                unit,
                frames: 30,
                ms: ms(0.25),
                recent_max_ms: ms(0.5),
                share: ms(0.01),
                gpu_ms: Some(ms(0.125)),
                gpu_parts: Vec::new(),
            }),
        )
        .collect(),
        sources: vec![SourceProfile {
            source_id: SourceId::new("src_wave"),
            paints: 300,
            paint_ms: ms(0.75),
            looks: 300,
            look_ms: ms(0.01),
            build_ms: Some(ms(3.0)),
        }],
        plan: PlanProfile {
            plans: 310,
            ms: ms(0.2),
            recent_max_ms: ms(1.5),
        },
        process_cpu_pct: Some(ms(85.0)),
        threads: vec![
            ThreadProfile {
                name: Some("jstream-render".into()),
                remote_name: None,
                count: 1,
                cpu_pct: ms(48.0),
            },
            ThreadProfile {
                name: None,
                remote_name: Some("GPU driver worker".into()),
                count: 2,
                cpu_pct: ms(6.5),
            },
        ],
        streams: vec![
            StreamProfile {
                stream: ProfileStream::Output {
                    output_id: OutputId::new("out_yt"),
                },
                fps: ms(30.0),
                frames_in: 150,
                encoded: 149,
                frames_out: 148,
                dropped: 2,
                late: 3,
                encode_ms: ms(4.5),
                kbps: 6_210,
                target_kbps: 6_160,
                encoder: "H264 Encoder MFT (hardware)".into(),
                hardware: true,
            },
            StreamProfile {
                stream: ProfileStream::Preview {
                    channel: 1,
                    scene_id: Some(SceneId::new("scn_2")),
                    source_id: None,
                },
                fps: ms(15.0),
                frames_in: 75,
                encoded: 75,
                frames_out: 75,
                dropped: 0,
                late: 0,
                encode_ms: ms(2.0),
                kbps: 1_700,
                target_kbps: 1_728,
                encoder: "H264 Encoder MFT".into(),
                hardware: false,
            },
        ],
        mixer: Some(MixerProfile {
            blocks: 234,
            late_blocks: 1,
            block_max_ms: ms(22.5),
            block_ms: ms(21.333),
            skipped_frames: 0,
            underrun_frames: 480,
            dropped_frames: 0,
        }),
        views: vec![crate::ViewProfile {
            client: "jstream-ui".into(),
            view: "canvas".into(),
            counts: crate::ViewCounts {
                received: 150,
                shown: 148,
                skipped: 2,
                decode_errors: 0,
                placeholders: 1,
                blanks: 0,
                reopens: 1,
            },
            received_fps: ms(30.0),
            shown_fps: ms(29.6),
        }],
        network: Some(crate::NetworkProfile {
            inputs: vec![crate::NetworkInputProfile {
                sender: "Bitwig".into(),
                sample_rate: 48_000,
                recording: true,
                latency_ms: ms(21.5),
                lead_ms: ms(20.0),
                drift_ppm: Some(ms(-12.5)),
                played: 12_000,
                concealed: 3,
                late: 1,
                repeats: 11_990,
                restarts: 0,
            }],
            outside_lan: 0,
            unaccepted: 2,
            malformed: 0,
            unsupported: 0,
            midi: 640,
            state: 1_800,
            state_off: 0,
            state_dropped: 1,
        }),
        warm: vec![
            crate::WarmSceneProfile {
                scene_id: SceneId::new("scn_brb"),
                gpu_bytes: 8_294_400,
                cold: false,
            },
            crate::WarmSceneProfile {
                scene_id: SceneId::new("scn_panels"),
                gpu_bytes: 33_177_600,
                cold: true,
            },
        ],
        ptz_controllers: vec![crate::PtzControllerProfile {
            address: "192.168.1.20:52381".into(),
            transport: "visca_ip".into(),
            target: "program".into(),
            answered: 1_240,
            unallowed: 3,
            malformed: 0,
            refused: 0,
            idle_stops: 1,
        }],
        ptz_cameras: vec![crate::PtzCameraProfile {
            camera: "Stage left".into(),
            address: "192.168.1.30:52381".into(),
            transport: "visca_ip".into(),
            reachable: true,
            sent: 2_410,
            replies: 4_790,
            dropped: 0,
            resent: 2,
            unanswered: 0,
            refused: 1,
            busy: 3,
        }],
    }
}

fn audience_stats() -> AudienceStatsInfo {
    AudienceStatsInfo {
        output_id: OutputId::new("out_live"),
        broadcast_id: "dQw4w9WgXcQ".into(),
        concurrent_viewers: Some(1520),
        likes: Some(3400),
        views: Some(98_765),
    }
}

/// A broadcast in every lifecycle state and privacy, the first with every field.
fn broadcasts() -> Vec<BroadcastInfo> {
    let lifecycles = [
        BroadcastLifeCycle::Created,
        BroadcastLifeCycle::Ready,
        BroadcastLifeCycle::TestStarting,
        BroadcastLifeCycle::Testing,
        BroadcastLifeCycle::LiveStarting,
        BroadcastLifeCycle::Live,
        BroadcastLifeCycle::Complete,
        BroadcastLifeCycle::Revoked,
        BroadcastLifeCycle::Other,
    ];
    let privacies = [
        BroadcastPrivacy::Unlisted,
        BroadcastPrivacy::Private,
        BroadcastPrivacy::Public,
        BroadcastPrivacy::Other,
    ];
    lifecycles
        .into_iter()
        .enumerate()
        .map(|(i, life_cycle)| BroadcastInfo {
            broadcast_id: format!("bc{i}"),
            title: "Friday stream".into(),
            description: if i == 0 {
                "Building JStream live.".into()
            } else {
                String::new()
            },
            scheduled_start_time: (i == 0).then(|| "2026-10-16T19:00:00Z".into()),
            life_cycle,
            privacy: privacies[i % privacies.len()],
            bound_stream_id: (i == 0).then(|| "UCfixturechannelfixturestream1".into()),
        })
        .collect()
}

fn color_settings() -> Settings {
    [("color", json!("#1e1e2eff")), ("width", json!(1920))]
        .into_iter()
        .collect()
}

/// A descriptor using every parameter type and hint.
fn color_kind() -> KindDescriptor {
    let param = |id: &str, ty: ParamType, default: Value| ParamDescriptor {
        warning: None,
        id: id.into(),
        ty,
        default,
        label: id.into(),
        description: None,
        group: None,
        advanced: false,
        visible_if: None,
        live: true,
    };
    KindDescriptor {
        kind_id: "color".into(),
        category: KindCategory::Source,
        name: "Colour".into(),
        version: 1,
        video: true,
        audio: false,
        max_outset_px: None,
        params: vec![
            ParamDescriptor {
                description: Some("Fill colour.".into()),
                group: Some("Look".into()),
                ..param(
                    "color",
                    ParamType::Color { alpha: true },
                    json!("#000000ff"),
                )
            },
            ParamDescriptor {
                live: false,
                ..param(
                    "width",
                    ParamType::Int {
                        min: Some(1),
                        max: Some(16384),
                        step: Some(1),
                        unit: Some("px".into()),
                    },
                    json!(1920),
                )
            },
            param(
                "opacity",
                ParamType::Float {
                    min: Some(0.0),
                    max: Some(1.0),
                    step: Some(0.01),
                    unit: None,
                },
                json!(1.0),
            ),
            param("dither", ParamType::Bool, json!(false)),
            ParamDescriptor {
                advanced: true,
                ..param(
                    "pattern",
                    ParamType::Enum {
                        options: vec![
                            EnumOption {
                                value: "solid".into(),
                                label: "Solid".into(),
                            },
                            EnumOption {
                                value: "checker".into(),
                                label: "Checker".into(),
                            },
                        ],
                    },
                    json!("solid"),
                )
            },
            ParamDescriptor {
                visible_if: Some(VisibleIf {
                    param: "pattern".into(),
                    equals: json!("checker"),
                }),
                ..param(
                    "caption",
                    ParamType::String {
                        multiline: false,
                        max_len: 64,
                    },
                    json!(""),
                )
            },
            param(
                "texture",
                ParamType::Asset {
                    accept: vec!["png".into()],
                },
                Value::Null,
            ),
            param("mask", ParamType::Scene, Value::Null),
            param(
                "follow",
                ParamType::Source {
                    media: Some(Media::Audio),
                },
                Value::Null,
            ),
            param(
                "key",
                ParamType::Source {
                    media: Some(Media::Video),
                },
                Value::Null,
            ),
            param("any", ParamType::Source { media: None }, Value::Null),
            param("audio", ParamType::Bus, Value::Null),
            param(
                "window",
                ParamType::CaptureTarget {
                    kind: CaptureTargetKind::Window,
                    max_len: 512,
                },
                json!(""),
            ),
            param(
                "camera",
                ParamType::CaptureTarget {
                    kind: CaptureTargetKind::Device,
                    max_len: 1024,
                },
                json!(""),
            ),
            param(
                "speakers",
                ParamType::CaptureTarget {
                    kind: CaptureTargetKind::AudioOutput,
                    max_len: 512,
                },
                json!(""),
            ),
            param(
                "sender",
                ParamType::CaptureTarget {
                    kind: CaptureTargetKind::Spout,
                    max_len: 1024,
                },
                json!(""),
            ),
            param(
                "resolution",
                ParamType::CaptureFormat {
                    part: CaptureFormatPart::Resolution,
                    target: "camera".into(),
                },
                json!(""),
            ),
            param(
                "fps",
                ParamType::CaptureFormat {
                    part: CaptureFormatPart::Fps,
                    target: "camera".into(),
                },
                json!(0),
            ),
            param(
                "pixel_format",
                ParamType::CaptureFormat {
                    part: CaptureFormatPart::PixelFormat,
                    target: "camera".into(),
                },
                json!(""),
            ),
            param(
                "camera_controls",
                ParamType::CameraControls {
                    target: "camera".into(),
                },
                json!({"exposure": -6, "white_balance": "auto"}),
            ),
            param(
                "phone_controls",
                ParamType::RemoteCameraControls,
                json!({"zoom": 250, "focus": "auto", "torch": 1}),
            ),
            param(
                "looks",
                ParamType::Looks,
                json!({
                    "absent": {"color": "#141414"},
                    "playing": {"color": "cell", "brightness": 1.0},
                    "play": {"color": "cell", "blink_hz": 4.0},
                }),
            ),
            param(
                "object_poses",
                ParamType::ObjectPoses,
                json!({"Door": {"offset": [0.0, 0.0, 40.0], "rotation": [0.0, 75.0, 0.0]}}),
            ),
        ],
    }
}

fn source_infos() -> Vec<SourceInfo> {
    vec![
        SourceInfo {
            source_id: SourceId::new("src_bg"),
            name: "Background".into(),
            kind: SourceKind::Builtin {
                kind: "color".into(),
            },
            settings: color_settings(),
            duplicated_from: None,
            filters: Default::default(),
            meta: Default::default(),
            audio: None,
        },
        SourceInfo {
            source_id: SourceId::new("src_cam"),
            name: "Camera".into(),
            kind: SourceKind::Builtin {
                kind: "webcam".into(),
            },
            settings: Settings::new(),
            duplicated_from: None,
            filters: Default::default(),
            meta: SourceMeta {
                labels: vec![LabelId::new("lbl_sponsor")],
                favourite: true,
            },
            audio: None,
        },
        SourceInfo {
            source_id: SourceId::new("src_cam_2"),
            name: "Camera 2".into(),
            kind: SourceKind::Builtin {
                kind: "webcam".into(),
            },
            settings: Settings::new(),
            duplicated_from: Some(SourceId::new("src_cam")),
            filters: FilterChains {
                video: vec![FilterInfo {
                    filter_id: FilterId::new("flt_lut"),
                    kind: "pack.lut".into(),
                    enabled: false,
                    settings: Settings::new(),
                }],
                audio: vec![],
            },
            meta: Default::default(),
            audio: Some(SourceAudio {
                enabled: false,
                ..SourceAudio::new(AudioFollow::WhenShown)
            }),
        },
        SourceInfo {
            source_id: SourceId::new("src_intro"),
            name: "Intro scene".into(),
            kind: SourceKind::Scene {
                scene_id: SceneId::new("scn_intro"),
            },
            settings: Settings::new(),
            duplicated_from: None,
            filters: Default::default(),
            meta: Default::default(),
            audio: Some(SourceAudio::new(AudioFollow::WhenShown)),
        },
        SourceInfo {
            source_id: SourceId::new("src_mic"),
            name: "Microphone".into(),
            kind: SourceKind::Builtin {
                kind: "audio_input".into(),
            },
            settings: Settings::new(),
            duplicated_from: None,
            audio: Some(SourceAudio {
                gain_db: db(-6.0),
                muted: true,
                ..SourceAudio::new(AudioFollow::Always)
            }),
            filters: Default::default(),
            meta: Default::default(),
        },
    ]
}

/// A 480×270 box in the bottom-right quarter of a 1920×1080 canvas.
fn corner_box() -> ItemGeometry {
    ItemGeometry::try_new(
        Vec2::new(1600.0, 900.0).expect("finite"),
        Size::try_new(480.0, 270.0).expect("positive"),
    )
    .expect("positive")
}

fn item_infos() -> Vec<ItemInfo> {
    vec![
        ItemInfo {
            item_id: ItemId::new("itm_1"),
            source_id: SourceId::new("src_intro"),
            placement: PlacementForm::Geometry,
            transform: corner_box().transform_view().expect("finite"),
            geometry: Some(ItemGeometry {
                fit_mode: FitMode::Stretch,
                flip_v: true,
                ..corner_box()
            }),
            crop: Crop::NONE,
            visible: true,
            opacity: Finite32::new(0.5).expect("finite"),
            blend: BlendMode::Normal,
            transition: ItemTransition::default(),
            effects: vec![FilterInfo {
                filter_id: FilterId::new("flt_frame"),
                kind: "vignette".into(),
                enabled: true,
                settings: vignette(),
            }],
            locked: false,
            motion: sway(),
            effects_space: crate::EffectsSpace::Box,
        },
        ItemInfo {
            item_id: ItemId::new("itm_2"),
            source_id: SourceId::new("src_cam"),
            placement: PlacementForm::Legacy,
            geometry: None,
            transform: ItemTransform {
                position: Vec2::new(1280.0, 720.0).expect("finite"),
                scale: Vec2::new(0.25, 0.25).expect("finite"),
                rotation_deg: Finite32::ZERO,
            },
            crop: Crop {
                left: 8,
                top: 0,
                right: 8,
                bottom: 0,
            },
            visible: false,
            opacity: Finite32::ONE,
            blend: BlendMode::Normal,
            transition: ItemTransition {
                delay_ms: 80,
                glide: Glide::Never,
                ..ItemTransition::default()
            },
            effects: Vec::new(),
            locked: false,
            motion: Vec::new(),
            effects_space: crate::EffectsSpace::Box,
        },
    ]
}

/// A vignette's settings, complete as the engine reports them.
fn vignette() -> Settings {
    let mut settings = Settings::new();
    settings.insert("strength", json!(0.5));
    settings.insert("radius", json!(0.5));
    settings.insert("softness", json!(0.5));
    settings.insert("color", json!("#000000ff"));
    settings
}

fn transitions_info() -> TransitionsInfo {
    TransitionsInfo {
        presets: vec![
            crate::initial_preset(),
            TransitionPresetInfo {
                preset_id: TransitionPresetId::new("tr_move"),
                name: "Smooth move".into(),
                kind: "move".into(),
                duration_ms: 600,
                easing: Easing::EaseInOut,
                settings: [("stagger_ms", json!(0)), ("unmatched", json!("fade"))]
                    .into_iter()
                    .collect(),
            },
        ],
        default: TransitionPresetId::new("tr_move"),
    }
}

pub(crate) fn query_results() -> Vec<QueryResult> {
    vec![
        QueryResult::SceneList {
            rev: Rev(12),
            scenes: vec![SceneSummary {
                scene_id: SceneId::new("scn_1"),
                name: "Main".into(),
                role: SceneRole::Scene,
                item_count: 2,
                folder: None,
                meta: Default::default(),
            }],
        },
        QueryResult::OutputStatus {
            output_id: OutputId::new("out_yt"),
            state: OutputState::Active,
            key_set: true,
            key_unencrypted_file: Some("/home/me/.config/jstream/secrets".into()),
            encoder: Some(EncoderSessionInfo {
                profile_id: None,
                shared_with: vec![OutputId::new("out_tw")],
                hardware: false,
                dedicated: false,
            }),
            encoder_sessions: 2,
            hardware_sessions: 1,
            cleartext: false,
            recording_file: None,
            recordings_folder: None,
            reason: None,
        },
        QueryResult::OutputStatus {
            output_id: OutputId::new("out_rec"),
            state: OutputState::Active,
            key_set: false,
            key_unencrypted_file: None,
            encoder: Some(EncoderSessionInfo {
                profile_id: None,
                shared_with: vec![],
                hardware: true,
                dedicated: true,
            }),
            encoder_sessions: 2,
            hardware_sessions: 1,
            cleartext: false,
            recording_file: Some("/home/me/Videos/JStream/JStream_2026-11-28_10-17-30.mp4".into()),
            recordings_folder: Some("/home/me/Videos/JStream".into()),
            reason: None,
        },
        QueryResult::OutputStatus {
            output_id: OutputId::new("out_tv"),
            state: OutputState::Failed,
            key_set: false,
            key_unencrypted_file: None,
            encoder: None,
            encoder_sessions: 1,
            hardware_sessions: 0,
            cleartext: true,
            recording_file: None,
            recordings_folder: None,
            reason: Some("the device closed the cast".into()),
        },
        QueryResult::SourceList {
            rev: Rev(12),
            sources: source_infos(),
        },
        QueryResult::ItemList {
            rev: Rev(12),
            scene_id: SceneId::new("scn_1"),
            items: item_infos(),
        },
        QueryResult::StateGet {
            rev: Rev(12),
            canvas: Canvas::DEFAULT,
            base_fps: 30,
            blending: crate::Blending::Srgb,
            sources: source_infos(),
            scenes: vec![
                SceneInfo {
                    overrides: Vec::new(),
                    filters: FilterChains {
                        video: vec![FilterInfo {
                            filter_id: FilterId::new("flt_grade"),
                            kind: "vignette".into(),
                            enabled: false,
                            settings: vignette(),
                        }],
                        audio: Vec::new(),
                    },
                    variant_of: None,
                    scene_id: SceneId::new("scn_1"),
                    name: "Main".into(),
                    role: SceneRole::Scene,
                    transition_in: Some(TransitionPresetId::new("tr_move")),
                    transition_out: None,
                    camera_anchor: None,
                    camera_motion: Vec::new(),
                    ptz_shots: Vec::new(),
                    camera_follow: None,
                    timelines: vec![volley(), pulse(TimelineLoop::Loop), pulse(TimelineLoop::Once)],
                    items: item_infos(),
                    folder: Some(FolderId::new("fld_shows")),
                    meta: scene_meta(),
                    options: SceneOptions {
                        include_audio: false,
                        background: Some("#0f1115".into()),
                        keep_warm: true,
                        share_space: false,
                        reflections: false,
                        resolution: None,
                        size: None,
                    },
                    camera: None,
                },
                SceneInfo {
                    overrides: item_overrides(),
                    filters: Default::default(),
                    variant_of: Some(SceneId::new("scn_1")),
                    scene_id: SceneId::new("scn_1_wide"),
                    name: "Main, wide".into(),
                    role: SceneRole::Scene,
                    transition_in: None,
                    transition_out: None,
                    camera_anchor: None,
                    camera_motion: Vec::new(),
                    ptz_shots: Vec::new(),
                    camera_follow: None,
                    timelines: Vec::new(),
                    items: vec![],
                    folder: None,
                    meta: Default::default(),
                    options: Default::default(),
                    camera: None,
                },
                SceneInfo {
                    overrides: Vec::new(),
                    filters: Default::default(),
                    variant_of: None,
                    scene_id: SceneId::new("scn_intro"),
                    name: "Intro".into(),
                    role: SceneRole::Group,
                    transition_in: None,
                    transition_out: Some(TransitionPresetId::new("cut")),
                    camera_anchor: None,
                    camera_motion: Vec::new(),
                    ptz_shots: Vec::new(),
                    camera_follow: None,
                    timelines: Vec::new(),
                    items: vec![],
                    folder: None,
                    meta: Default::default(),
                    options: Default::default(),
                    camera: None,
                },
            ],
            outputs: output_infos(),
            encoders: encoder_infos(),
            transitions: Box::new(transitions_info()),
            video_mixes: mix_infos(),
            folders: vec![
                FolderInfo {
                    scene_id: None,
                    folder_id: FolderId::new("fld_shows"),
                    name: "Shows".into(),
                    parent: None,
                },
                FolderInfo {
                    scene_id: None,
                    folder_id: FolderId::new("fld_intro"),
                    name: "Intros".into(),
                    parent: Some(FolderId::new("fld_shows")),
                },
                FolderInfo {
                    scene_id: Some(SceneId::new("scn_main")),
                    folder_id: FolderId::new("fld_looks"),
                    name: "Looks".into(),
                    parent: None,
                },
            ],
            labels: vec![LabelInfo {
                label_id: LabelId::new("lbl_sponsor"),
                name: "Sponsor".into(),
                color: "#ff8800".into(),
                icon: Some("megaphone".into()),
            }],
            buses: bus_infos(),
            sends: send_infos(),
            master: Box::new(MasterInfo {
                filters: FilterChains {
                    video: vec![],
                    audio: vec![FilterInfo {
                        filter_id: FilterId::new("flt_limit"),
                        kind: "limiter".into(),
                        enabled: true,
                        settings: limiter(),
                    }],
                },
            }),
            hotkeys: hotkey_bindings(),
            bindings: controller_bindings(),
            value_bindings: Box::new(value_bindings()),
            channels: Box::new(channels()),
            shows: Box::new(vec![show()]),
        },
        // A 1×1 opaque black PNG, so the wire example stays small. The engine's
        // encoder may produce different bytes for the same pixels.
        QueryResult::VideoSnapshot {
            rev: Rev(12),
            width: 1,
            height: 1,
            png: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAAC0lEQVR4nGNgAAIAAAUAAXpeqz8AAAAASUVORK5CYII=".into(),
        },
        QueryResult::VideoFrames {
            sheet: frame_sheet(),
        },
        QueryResult::KindList {
            kinds: vec![
                color_kind().summary(),
                KindSummary {
                    kind_id: "fx/blur".into(),
                    category: KindCategory::VideoFilter,
                    name: "Blur".into(),
                    version: 2,
                    quarantined: true,
                },
                KindSummary {
                    kind_id: "gain".into(),
                    category: KindCategory::AudioFilter,
                    name: "Gain".into(),
                    version: 1,
                    quarantined: false,
                },
                KindSummary {
                    kind_id: "move".into(),
                    category: KindCategory::Transition,
                    name: "Move".into(),
                    version: 1,
                    quarantined: false,
                },
            ],
        },
        QueryResult::KindDescribe {
            settings_schema: color_kind().settings_schema(),
            kind: color_kind(),
        },
        QueryResult::OutputList {
            rev: Rev(12),
            outputs: output_infos(),
        },
        QueryResult::StudioGet {
            waiting: vec![crate::WaitingTimeline {
                timeline_id: TimelineId::new("tl_other"),
                scene_id: SceneId::new("scn_1"),
                due_in_ms: 1200,
            }],
            program_scene: Some(SceneId::new("scn_2")),
            preview_scene: Some(SceneId::new("scn_1")),
            timelines: vec![PlayingTimeline {
                timeline_id: TimelineId::new("tl_volley"),
                scene_id: SceneId::new("scn_1"),
                position_ms: 2100,
                pass: 1,
            }],
            keyframes: vec![PlacedKeyframe {
                scene_id: SceneId::new("scn_panels"),
                keyframe_id: SceneId::new("scn_panels_wide"),
            }],
            warm_scenes: Some(3),
            warm_gpu_mib: Some(2048),
            warm: vec![
                crate::WarmScene {
                    scene_id: SceneId::new("scn_1"),
                    by: crate::WarmBy::Preview,
                    ready: true,
                    cold: false,
                },
                crate::WarmScene {
                    scene_id: SceneId::new("scn_panels"),
                    by: crate::WarmBy::Request,
                    ready: false,
                    cold: false,
                },
                crate::WarmScene {
                    scene_id: SceneId::new("scn_show_next"),
                    by: crate::WarmBy::Upcoming,
                    ready: true,
                    cold: false,
                },
                crate::WarmScene {
                    scene_id: SceneId::new("scn_3d"),
                    by: crate::WarmBy::KeepWarm,
                    ready: true,
                    cold: false,
                },
                crate::WarmScene {
                    scene_id: SceneId::new("scn_hotkeyed"),
                    by: crate::WarmBy::Binding,
                    ready: true,
                    cold: false,
                },
                crate::WarmScene {
                    scene_id: SceneId::new("scn_brb"),
                    by: crate::WarmBy::Recent,
                    ready: false,
                    cold: true,
                },
            ],
            rendering: Some(crate::RenderFeatures {
                shadows: false,
                model_post_antialiasing: crate::PostAntialiasing::Temporal,
                ..crate::RenderFeatures::ALL
            }),
            show: Some(Box::new(crate::RunningShow {
                show_id: crate::ShowId::new("evening"),
                at_ms: 30_000,
                state: crate::ShowState::Paused,
                bookmark_id: Some("start".into()),
                waited_ms: Some(4200),
                off_script: None,
                loop_id: None,
                pass: None,
                armed_ms: Some(60_000),
                rehearse: false,
            })),
            overlays: vec![SceneId::new("scn_panels")],
        },
        QueryResult::StudioGet {
            waiting: Vec::new(),
            program_scene: Some(SceneId::new("scn_1")),
            preview_scene: None,
            timelines: Vec::new(),
            keyframes: Vec::new(),
            warm_scenes: None,
            warm_gpu_mib: None,
            warm: Vec::new(),
            rendering: None,
            show: Some(Box::new(crate::RunningShow {
                show_id: crate::ShowId::new("evening"),
                at_ms: 12_000,
                state: crate::ShowState::Playing,
                bookmark_id: None,
                waited_ms: None,
                off_script: None,
                loop_id: Some("waiting_room".into()),
                pass: Some(2),
                armed_ms: None,
                rehearse: true,
            })),
        overlays: Vec::new(),
        },
        QueryResult::StudioGet {
            waiting: Vec::new(),
            program_scene: Some(SceneId::new("scn_2")),
            preview_scene: None,
            timelines: Vec::new(),
            keyframes: Vec::new(),
            warm_scenes: None,
            warm_gpu_mib: None,
            warm: Vec::new(),
            rendering: None,
            show: Some(Box::new(crate::RunningShow {
                show_id: crate::ShowId::new("evening"),
                at_ms: 40_000,
                state: crate::ShowState::OffScript,
                bookmark_id: None,
                waited_ms: None,
                off_script: Some(SceneId::new("scn_2")),
                loop_id: None,
                pass: None,
                armed_ms: None,
                rehearse: false,
            })),
        overlays: Vec::new(),
        },
        QueryResult::StudioGet {
            waiting: Vec::new(),
            program_scene: None,
            preview_scene: None,
            timelines: Vec::new(),
            keyframes: Vec::new(),
            warm_scenes: None,
            warm_gpu_mib: None,
            warm: Vec::new(),
            rendering: None,
            show: None,
            overlays: Vec::new(),
        },
        QueryResult::PrivacyGet { on: true },
        QueryResult::EncoderList {
            rev: Rev(12),
            encoders: encoder_infos(),
        },
        QueryResult::VideoMixList {
            rev: Rev(12),
            video_mixes: mix_infos(),
        },
        QueryResult::FilterAssets {
            assets: filter_assets(),
        },
        QueryResult::SourceSizes {
            sources: vec![
                SourceSize {
                    source_id: SourceId::new("cam"),
                    size: Some(PixelSize {
                        width: 1920,
                        height: 1080,
                    }),
                    depth: None,
                    duration_ms: None,
                    objects: Vec::new(),
                    textures: Vec::new(),
                    error: None,
                    warning: None,
                },
                SourceSize {
                    source_id: SourceId::new("mic"),
                    size: None,
                    depth: None,
                    duration_ms: None,
                    objects: Vec::new(),
                    textures: Vec::new(),
                    error: None,
                    warning: None,
                },
                SourceSize {
                    source_id: SourceId::new("teapot"),
                    size: Some(PixelSize {
                        width: 512,
                        height: 256,
                    }),
                    depth: Some(320),
                    duration_ms: None,
                    objects: vec![
                        ModelObject {
                            name: "body".into(),
                            min: [0.0, 0.25, 0.0],
                            max: [0.8, 1.0, 1.0],
                        },
                        ModelObject {
                            name: "lid".into(),
                            min: [0.25, 0.0, 0.3],
                            max: [0.55, 0.25, 0.7],
                        },
                    ],
                    textures: vec![
                        MaterialTexture {
                            material: "glaze".into(),
                            map: TextureMap::BaseColor,
                            size: PixelSize {
                                width: 1024,
                                height: 1024,
                            },
                        },
                        MaterialTexture {
                            material: "glaze".into(),
                            map: TextureMap::Emissive,
                            size: PixelSize {
                                width: 512,
                                height: 512,
                            },
                        },
                    ],
                    error: None,
                    warning: None,
                },
                SourceSize {
                    source_id: SourceId::new("intro"),
                    size: Some(PixelSize {
                        width: 1920,
                        height: 1080,
                    }),
                    depth: None,
                    duration_ms: Some(12_480),
                    objects: Vec::new(),
                    textures: Vec::new(),
                    error: None,
                    warning: None,
                },
                SourceSize {
                    source_id: SourceId::new("ship"),
                    size: None,
                    depth: None,
                    duration_ms: None,
                    objects: Vec::new(),
                    textures: Vec::new(),
                    error: Some(
                        "asset `models/ship.fbx` is not a model JStream can draw: it is an \
                         FBX file, not glTF. The model source reads glTF 2.0 only: a .glb \
                         file, or a .gltf file with its .bin and image files beside it. \
                         Export or convert the model to .glb (most 3D tools, Blender among \
                         them, export glTF 2.0)."
                            .into(),
                    ),
                    warning: None,
                },
                SourceSize {
                    source_id: SourceId::new("rig"),
                    size: Some(PixelSize {
                        width: 512,
                        height: 512,
                    }),
                    depth: Some(512),
                    duration_ms: None,
                    objects: Vec::new(),
                    textures: Vec::new(),
                    error: None,
                    warning: Some(
                        "The file's morph targets are not drawn: JStream doesn't read them."
                            .into(),
                    ),
                },
            ],
        },
        QueryResult::SceneCameraAim {
            aim: crate::CameraAimInfo {
                pan_deg: crate::Finite32::new(-20.0).expect("finite"),
                tilt_deg: crate::Finite32::new(5.0).expect("finite"),
                zoom: crate::Finite32::new(2.0).expect("finite"),
                moving: false,
            },
        },
        QueryResult::SceneDrawnCamera {
            camera: Some(SceneCamera::framing(CameraCanvas::DEFAULT)),
        },
        QueryResult::SceneDrawnCamera { camera: None },
        QueryResult::ScenePilot {
            pilot: crate::PilotInfo {
                enabled: true,
                mode: Some(crate::PilotMode::Walk),
                driven: true,
                grounded: true,
                vehicle: None,
                can_use: None,
                position: crate::Vec3::new(960.0, 300.0, 1200.0),
                yaw_deg: crate::Finite32::new(30.0).expect("finite"),
                pitch_deg: crate::Finite32::new(-5.0).expect("finite"),
                speed_mps: crate::Finite32::new(1.4).expect("finite"),
                px_per_m: crate::Finite32::new(360.0).expect("finite"),
            },
        },
        QueryResult::ScenePilot {
            pilot: crate::PilotInfo {
                enabled: true,
                mode: Some(crate::PilotMode::Vehicle),
                driven: true,
                grounded: false,
                vehicle: Some(ItemId::new("itm_ship")),
                can_use: None,
                position: crate::Vec3::new(960.0, 300.0, 1200.0),
                yaw_deg: crate::Finite32::new(30.0).expect("finite"),
                pitch_deg: crate::Finite32::new(-5.0).expect("finite"),
                speed_mps: crate::Finite32::new(1.4).expect("finite"),
                px_per_m: crate::Finite32::new(360.0).expect("finite"),
            },
        },
        QueryResult::ScenePilot {
            pilot: crate::PilotInfo {
                enabled: false,
                mode: None,
                driven: false,
                grounded: false,
                vehicle: None,
                can_use: None,
                position: None,
                yaw_deg: crate::Finite32::ZERO,
                pitch_deg: crate::Finite32::ZERO,
                speed_mps: crate::Finite32::ZERO,
                px_per_m: crate::Finite32::new(360.0).expect("finite"),
            },
        },
        QueryResult::JtunnelSenders {
            on: true,
            senders: vec![
                crate::JtunnelSenderInfo {
                    remote_name: "Bitwig".into(),
                    address: "192.168.1.5:9000".into(),
                    accepted: true,
                },
                crate::JtunnelSenderInfo {
                    remote_name: "Laptop".into(),
                    address: "192.168.1.9:9000".into(),
                    accepted: false,
                },
            ],
        },
        QueryResult::JtunnelSenders {
            on: false,
            senders: Vec::new(),
        },
        QueryResult::CastDevices {
            scanning: false,
            devices: vec![crate::CastDeviceInfo {
                id: "4f1e9c2a7b3d".into(),
                remote_name: "Living Room TV".into(),
                remote_model: "Chromecast".into(),
                address: "192.168.1.40:8009".into(),
            }],
        },
        QueryResult::CastDevices {
            scanning: true,
            devices: Vec::new(),
        },
        QueryResult::CameraControls {
            controls: phone_controls(),
        },
        QueryResult::CameraControls {
            controls: Vec::new(),
        },
        QueryResult::PtzList {
            cameras: vec![
                crate::PtzCameraInfo {
                    camera: "wide".into(),
                    address: "192.168.1.40:52381".into(),
                    transport: crate::PtzTransport::ViscaIp,
                    visca_address: 1,
                    reachable: true,
                    pose: Some(crate::PtzPose {
                        pan: Some(0),
                        tilt: Some(0),
                        zoom: Some(0),
                        focus: Some(0x1000),
                    }),
                    error: None,
                    sent: 120,
                    replies: 240,
                    dropped: 0,
                },
                crate::PtzCameraInfo {
                    camera: "close".into(),
                    address: "192.168.1.41:1259".into(),
                    transport: crate::PtzTransport::Udp,
                    visca_address: 1,
                    reachable: false,
                    pose: None,
                    error: Some("no reply".into()),
                    sent: 4,
                    replies: 0,
                    dropped: 2,
                },
                crate::PtzCameraInfo {
                    camera: "bridge".into(),
                    address: "10.0.0.9:5678".into(),
                    transport: crate::PtzTransport::Tcp,
                    visca_address: 2,
                    reachable: true,
                    pose: None,
                    error: None,
                    sent: 1,
                    replies: 2,
                    dropped: 0,
                },
            ],
        },
        QueryResult::CaptureTargets {
            targets: vec![
                CaptureTargetInfo {
                    kind: CaptureTargetKind::Display,
                    target: r"monitor:\\.\DISPLAY1".into(),
                    name: "DISPLAY1".into(),
                    size: Some(PixelSize {
                        width: 2560,
                        height: 1440,
                    }),
                    primary: true,
                    formats: Vec::new(),
                    controls: Vec::new(),
                },
                CaptureTargetInfo {
                    kind: CaptureTargetKind::Window,
                    target: "hwnd:0x1a2b".into(),
                    name: "Untitled - Notepad".into(),
                    size: None,
                    primary: false,
                    formats: Vec::new(),
                    controls: Vec::new(),
                },
                CaptureTargetInfo {
                    kind: CaptureTargetKind::Device,
                    target: r"\\?\usb#vid_046d&pid_085e#0001#{e5323777}\global".into(),
                    name: "USB webcam".into(),
                    size: None,
                    primary: false,
                    formats: vec![CaptureFormatInfo {
                        width: 1920,
                        height: 1080,
                        fps: 29.97,
                        pixel_format: "mjpeg".into(),
                    }],
                    controls: vec![CameraControlInfo {
                        name: "white_balance".into(),
                        min: 2800,
                        max: 6500,
                        step: 10,
                        default: 4600,
                        value: 4600,
                        auto: Some(true),
                    }],
                },
                CaptureTargetInfo {
                    kind: CaptureTargetKind::AudioInput,
                    target: "{0.0.1.00000000}.{8a3c1e2f-55b0-4d2a-9c61-0f2e7d1b9a44}".into(),
                    name: "Microphone (USB Audio)".into(),
                    size: None,
                    primary: true,
                    formats: Vec::new(),
                    controls: Vec::new(),
                },
                CaptureTargetInfo {
                    kind: CaptureTargetKind::AudioOutput,
                    target: "{0.0.0.00000000}.{3f7d9b10-2c4e-4e8a-b1d5-6a9e0c2f8b73}".into(),
                    name: "Speakers (Realtek Audio)".into(),
                    size: None,
                    primary: false,
                    formats: Vec::new(),
                    controls: Vec::new(),
                },
                CaptureTargetInfo {
                    kind: CaptureTargetKind::Spout,
                    target: "spout:TouchDesigner".into(),
                    name: "TouchDesigner".into(),
                    size: Some(PixelSize {
                        width: 1920,
                        height: 1080,
                    }),
                    primary: true,
                    formats: Vec::new(),
                    controls: Vec::new(),
                },
            ],
        },
        QueryResult::PackList {
            packs: vec![pack_info(), broken_pack_info()],
        },
        QueryResult::ValuesList {
            values: vec![
                crate::SharedValue {
                    name: "counter.a".into(),
                    value: json!(2),
                },
                crate::SharedValue {
                    name: "status.text".into(),
                    value: json!("On air"),
                },
            ],
        },
        QueryResult::PackRead {
            files: vec![
                PackFileInfo {
                    path: "effect.toml".into(),
                    size: 32,
                    digest: "af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262".into(),
                    text: Some("[pack]\nid = \"glow\"\nname = \"Glow\"\n".into()),
                    base64: None,
                },
                PackFileInfo {
                    path: "images/noise.png".into(),
                    size: 8,
                    digest: "6c63b9b2c6b1cca5d8f7a1d2a9a7e5e6e8f8a1a2b3c4d5e6f708192a3b4c5d6e".into(),
                    text: None,
                    base64: None,
                },
            ],
        },
        QueryResult::ProfileGet {
            profile: Box::new(profile_info()),
        },
        QueryResult::QualityProbe {
            probe: quality_probe(),
        },
        QueryResult::FontList {
            fonts: vec![
                FontInfo {
                    remote_family: "Inter".into(),
                    remote_style: "Bold".into(),
                    path: "/usr/share/fonts/inter/Inter-Bold.otf".into(),
                },
                FontInfo {
                    remote_family: "Inter".into(),
                    remote_style: "Regular".into(),
                    path: "/usr/share/fonts/inter/Inter-Regular.otf".into(),
                },
            ],
        },
        QueryResult::LiveList {
            gestures: vec![GestureInfo {
                gesture_id: GestureId::new("drag_1"),
                client_id: ClientId::new("cli_7"),
                values: live_values(),
            }],
        },
        QueryResult::YoutubeStatus {
            auth: YoutubeAuth::SignedIn,
        },
        QueryResult::YoutubeListBroadcasts {
            broadcasts: broadcasts(),
            next_page_token: Some("CAEQAA".into()),
        },
        QueryResult::YoutubeStats {
            outputs: vec![audience_stats()],
            quota: QuotaInfo {
                used: 1234,
                daily: 10_000,
                exhausted: false,
                stats: StatsPolling::Normal,
            },
        },
        QueryResult::YoutubeStats {
            outputs: Vec::new(),
            quota: QuotaInfo {
                used: 10_000,
                daily: 10_000,
                exhausted: true,
                stats: StatsPolling::Stopped,
            },
        },
        QueryResult::YoutubeStats {
            outputs: Vec::new(),
            quota: QuotaInfo {
                used: 8500,
                daily: 10_000,
                exhausted: false,
                stats: StatsPolling::Slowed,
            },
        },
        QueryResult::YoutubeListStreams {
            streams: [
                (StreamStatus::Active, StreamHealth::Good),
                (StreamStatus::Created, StreamHealth::Ok),
                (StreamStatus::Error, StreamHealth::Bad),
                (StreamStatus::Inactive, StreamHealth::NoData),
                (StreamStatus::Ready, StreamHealth::Other),
                (StreamStatus::Other, StreamHealth::NoData),
            ]
            .into_iter()
            .enumerate()
            .map(|(i, (status, health))| StreamInfo {
                stream_id: format!("st{i}"),
                title: "Default stream key".into(),
                status,
                health,
            })
            .collect(),
            next_page_token: None,
        },
        QueryResult::BusList {
            rev: Rev(12),
            buses: bus_infos(),
            sends: send_infos(),
        },
        QueryResult::DeletePlan {
            rev: Rev(12),
            edits: vec![
                Edit::ItemRemove {
                    item_id: ItemId::new("itm_mask"),
                },
                Edit::SourceSetSettings {
                    source_id: SourceId::new("src_cam"),
                    patch: [("mask", Value::Null)].into_iter().collect(),
                },
                Edit::SourceDelete {
                    source_id: SourceId::new("src_mask_scene"),
                },
                Edit::SceneDelete {
                    scene_id: SceneId::new("scn_mask"),
                },
            ],
            hotkeys: vec![HotkeyBinding::new(
                Chord::new("F5"),
                &Action::SceneSwitch {
                    scene_id: SceneId::new("scn_mask"),
                    preset_id: None,
                    via: Vec::new(),
                },
            )],
            bindings: vec![Binding::new(
                Trigger::MidiProgram {
                    program: 4,
                    channel: Some(1),
                    input: None,
                },
                &Action::SceneSwitch {
                    scene_id: SceneId::new("scn_mask"),
                    preset_id: None,
                    via: Vec::new(),
                },
            )],
        },
        QueryResult::StatePreview {
            rev: Rev(12),
            changes: vec![crate::StateChange {
                path: "scenes[scn_1].name".into(),
                before: Some(serde_json::json!("Main")),
                after: Some(serde_json::json!("Wide")),
            }],
            omitted: 0,
        },
        QueryResult::LabelMembers {
            rev: Rev(12),
            members: LabelMembers {
                label: LabelInfo {
                    label_id: LabelId::new("lbl_sponsor"),
                    name: "Sponsor".into(),
                    color: "#ff8800".into(),
                    icon: Some("megaphone".into()),
                },
                scenes: vec![
                    LabelledScene {
                        scene_id: SceneId::new("scn_1"),
                        name: "Main".into(),
                        variant_of: None,
                    },
                    LabelledScene {
                        scene_id: SceneId::new("scn_wide"),
                        name: "Wide".into(),
                        variant_of: Some(SceneId::new("scn_1")),
                    },
                ],
                sources: vec![SourceId::new("src_cam")],
                hotkeys: hotkey_bindings().into_iter().take(1).collect(),
                timelines: vec![LabelledTimeline {
                    timeline_id: TimelineId::new("tl_volley"),
                    name: "Volley".into(),
                    scene_id: SceneId::new("scn_1"),
                }],
            },
        },
        QueryResult::DeviceList {
            devices: vec![DeviceInfo {
                device_id: DeviceId::new("dev_1"),
                name: "Tablet".into(),
                paired_at: 1_790_000_000,
                last_used_at: 1_790_003_600,
            }],
        },
        QueryResult::AgentApproved {
            asking: true,
            approved: vec![crate::ApprovedAgent::new(
                "claude-code",
                crate::AgentTransport::Websocket,
            )],
            pending: vec![crate::AgentApproval::new(
                "apr_4",
                "cursor",
                crate::AgentTransport::McpHttp,
            )],
        },
        QueryResult::ActivityList {
            now_ms: 1_790_000_120_000,
            entries: vec![activity_entry(42, None), activity_entry(41, Some("rev_conflict"))],
        },
        QueryResult::UiSettingsGet {
            key: "workspace.dock".into(),
            value: Some(serde_json::json!({"version": 1, "current": "Live"})),
        },
        QueryResult::PluginList {
            plugins: vec![
                crate::PluginInfo {
                    plugin_id: crate::PluginId::new("chat_switcher"),
                    state: crate::PluginState::Enabled,
                    reason: None,
                    remote_name: Some("Chat switcher".into()),
                    path: "/home/me/plugins/chat-switcher".into(),
                    request: crate::PluginRequest {
                        classes: [crate::PluginClass::Live].into(),
                        hosts: vec!["https://api.example.com:443".into()],
                        folders: false,
                    },
                    grant: crate::PluginGrant {
                        classes: [crate::PluginClass::Live].into(),
                        hosts: Vec::new(),
                        folders: Vec::new(),
                    },
                },
                crate::PluginInfo {
                    plugin_id: crate::PluginId::new("scene_timer"),
                    state: crate::PluginState::Disabled,
                    reason: Some(crate::PluginDisabledReason::NeedsGrant),
                    remote_name: None,
                    path: "/home/me/plugins/scene-timer".into(),
                    request: crate::PluginRequest {
                        classes: [crate::PluginClass::Edit, crate::PluginClass::Live].into(),
                        hosts: Vec::new(),
                        folders: true,
                    },
                    grant: crate::PluginGrant::default(),
                },
            ],
        },
        QueryResult::PluginClapScan {
            scan: crate::ClapScanInfo::available(
                vec![
                    crate::ClapFolder::new(r"C:\Program Files\Common Files\CLAP", true),
                    crate::ClapFolder::new(r"C:\Users\me\AppData\Local\Programs\Common\CLAP", false),
                ],
                false,
                true,
                vec![crate::ClapFound::new(
                    "clap/com.example.reverb",
                    "Room Reverb",
                    r"C:\Program Files\Common Files\CLAP\Reverb.clap",
                )],
                vec![crate::ClapFailed::new(
                    r"C:\Program Files\Common Files\CLAP\Broken.clap",
                    "the plugin host crashed",
                )],
            ),
        },
        QueryResult::PluginClapScan {
            scan: crate::ClapScanInfo::unavailable(Some(
                "this platform has no CLAP plugin host yet".into(),
            )),
        },
        QueryResult::CollectionInfo {
            path: "C:/Users/me/Videos/Show/show.json".into(),
            recent: vec![
                "C:/Users/me/Videos/Show/show.json".into(),
                "C:/Users/me/AppData/Roaming/JStream/collection.json".into(),
            ],
            unsaved: false,
            recovered: false,
        },
        QueryResult::CollectionInfo {
            path: "/home/me/shows/talk.json".into(),
            recent: vec!["/home/me/shows/talk.json".into()],
            unsaved: true,
            recovered: true,
        },
        QueryResult::CodecDownloads {
            downloads: vec![crate::CodecDownloadInfo {
                download_id: "openh264".into(),
                name: "Cisco's OpenH264 (software H.264)".into(),
                codec: crate::VideoCodec::H264,
                version: "2.6.0".into(),
                notice: "OpenH264 Video Codec provided by Cisco Systems, Inc.".into(),
                license_url: "https://www.openh264.org/BINARY_LICENSE.txt".into(),
                license_text: "About The Cisco-Provided Binary of OpenH264 Video Codec…".into(),
                installed: false,
                hardware_encoder: false,
            }],
        },
        QueryResult::ChannelValues {
            channels: vec![
                crate::ChannelValueInfo {
                    channel_id: "lights".into(),
                    value: Finite32::new(0.75).expect("finite"),
                    on: true,
                    driver: Some(crate::ChannelDriver::Input { index: 0 }),
                },
                crate::ChannelValueInfo {
                    channel_id: "power".into(),
                    value: Finite32::ZERO,
                    on: false,
                    driver: None,
                },
                crate::ChannelValueInfo {
                    channel_id: "strobe".into(),
                    value: Finite32::ONE,
                    on: true,
                    driver: Some(crate::ChannelDriver::Sequence {
                        timeline_id: TimelineId::new("tl_volley"),
                    }),
                },
            ],
        },
        QueryResult::MidiLastControls {
            controls: vec![crate::MidiControlInfo {
                input: "Bitwig".into(),
                channel: 1,
                controller: 7,
                value: 96,
                count: 41,
            }],
        },
        QueryResult::MidiLastNotes {
            notes: vec![crate::MidiNoteInfo {
                input: "Pads".into(),
                channel: 10,
                note: 36,
                velocity: 112,
                count: 18,
            }],
        },
        QueryResult::DataList {
            inputs: vec![crate::DataInputInfo {
                input: "Bitwig".into(),
                remote_keys: vec!["clock".into(), "track/0".into(), "transport".into()],
            }],
        },
        QueryResult::DataGet {
            remote_value: Some(serde_json::json!({
                "name": "Drums",
                "volume": 0.8,
                "slots": [{"state": "playing", "queued": false}],
            })),
        },
        QueryResult::DataGet { remote_value: None },
    ]
}

/// An agent's scene switch, or its failure.
fn activity_entry(seq: u64, error: Option<&str>) -> ActivityEntry {
    ActivityEntry {
        seq,
        time_ms: 1_790_000_000_000 + seq,
        client_id: ClientId::new("client_3"),
        client_name: "claude-desktop".into(),
        call: "scene.switch".into(),
        summary: "Switched to “Desktop + Cam”".into(),
        error: error.map(str::to_owned),
    }
}

pub(crate) fn events() -> Vec<Event> {
    let mut events = vec![
        Event::StateChanged {
            rev: Rev(13),
            client_id: ClientId::new("cli_7"),
            request_id: Some(RequestId::new("r1")),
            cause: None,
        },
        Event::StateChanged {
            rev: Rev(14),
            client_id: ClientId::new("cli_8"),
            request_id: None,
            cause: None,
        },
        Event::StateChanged {
            rev: Rev(15),
            client_id: ClientId::new("cli_7"),
            request_id: Some(RequestId::new("r30")),
            cause: Some(HistoryDirection::Undo),
        },
        Event::StateChanged {
            rev: Rev(16),
            client_id: ClientId::new("cli_7"),
            request_id: Some(RequestId::new("r31")),
            cause: Some(HistoryDirection::Redo),
        },
    ];
    for state in [
        OutputState::Stopped,
        OutputState::Starting,
        OutputState::Active,
        OutputState::Reconnecting,
        OutputState::Stopping,
        OutputState::Failed,
    ] {
        events.push(Event::OutputStateChanged {
            output_id: OutputId::new("out_yt"),
            state,
            recording_file: None,
            reason: None,
        });
    }
    events.push(Event::OutputStateChanged {
        output_id: OutputId::new("out_rec"),
        state: OutputState::Active,
        recording_file: Some("/home/me/Videos/JStream/JStream_2026-11-28_10-17-30.mp4".into()),
        reason: None,
    });
    events.push(Event::OutputStateChanged {
        output_id: OutputId::new("out_tv"),
        state: OutputState::Failed,
        recording_file: None,
        reason: Some("the device closed the cast".into()),
    });
    events.push(Event::StudioChanged {
        program_scene: Some(SceneId::new("scn_2")),
        preview_scene: Some(SceneId::new("scn_1")),
        transition: Some(TransitionStarted {
            preset_id: TransitionPresetId::new("tr_move"),
            duration_ms: 640,
        }),
        client_id: ClientId::new("cli_7"),
        request_id: Some(RequestId::new("r2")),
    });
    events.push(Event::StudioWarmChanged {
        warm: vec![
            crate::WarmScene {
                scene_id: SceneId::new("scn_1"),
                by: crate::WarmBy::Preview,
                ready: true,
                cold: false,
            },
            crate::WarmScene {
                scene_id: SceneId::new("scn_panels"),
                by: crate::WarmBy::Request,
                ready: true,
                cold: false,
            },
        ],
    });
    events.push(Event::StudioWarmChanged { warm: Vec::new() });
    events.push(Event::SceneKeyframeChanged {
        scene_id: SceneId::new("scn_panels"),
        keyframe_id: Some(SceneId::new("scn_panels_wide")),
        client_id: ClientId::new("cli_8"),
        request_id: Some(RequestId::new("req_9")),
    });
    events.push(Event::SceneKeyframeChanged {
        scene_id: SceneId::new("scn_panels"),
        keyframe_id: None,
        client_id: ClientId::new("cli_8"),
        request_id: None,
    });
    events.push(Event::StudioChanged {
        program_scene: None,
        preview_scene: None,
        transition: None,
        client_id: ClientId::new("cli_8"),
        request_id: None,
    });
    events.push(Event::PrivacyChanged {
        on: true,
        client_id: ClientId::new("cli_7"),
        request_id: Some(RequestId::new("r3")),
    });
    events.push(Event::ValuesChanged {
        name: "status.text".into(),
        value: Some(json!("On air")),
        client_id: ClientId::new("cli_2"),
        request_id: Some(RequestId::new("r9")),
    });
    events.push(Event::ValuesChanged {
        name: "counter.a".into(),
        value: None,
        client_id: ClientId::new("cli_2"),
        request_id: None,
    });
    for (change, playing, position_ms, pass) in [
        (TimelineChange::Started, true, 0, 0),
        (TimelineChange::Sought, true, 1500, 0),
        (TimelineChange::Looped, true, 1500, 1),
        (TimelineChange::Stopped, false, 2100, 1),
        (TimelineChange::Ended, false, 4000, 0),
        (TimelineChange::Removed, false, 0, 0),
    ] {
        events.push(Event::TimelineChanged {
            timeline_id: TimelineId::new("tl_volley"),
            scene_id: SceneId::new("scn_1"),
            change,
            playing,
            position_ms,
            pass,
        });
    }
    for (change, running, at_ms, bookmark, show_loop) in [
        (crate::ShowChange::Started, true, 0, None, None),
        (crate::ShowChange::Paused, true, 30_000, Some("start"), None),
        (
            crate::ShowChange::Continued,
            true,
            30_000,
            Some("start"),
            None,
        ),
        (crate::ShowChange::Jumped, true, 60_000, Some("demo"), None),
        (
            crate::ShowChange::Looped,
            true,
            0,
            None,
            Some("waiting_room"),
        ),
        (crate::ShowChange::OffScript, true, 40_000, None, None),
        (crate::ShowChange::Ended, false, 120_000, None, None),
        (crate::ShowChange::Stopped, false, 75_000, None, None),
    ] {
        events.push(Event::ShowChanged {
            show_id: crate::ShowId::new("evening"),
            change,
            running,
            at_ms,
            bookmark_id: bookmark.map(Into::into),
            loop_id: show_loop.map(Into::into),
        });
    }
    events.push(Event::TimelineCueFired {
        timeline_id: TimelineId::new("tl_volley"),
        cue: 1,
        pass: 0,
        at_ms: 1500,
        error: None,
    });
    events.push(Event::TimelineCueFired {
        timeline_id: TimelineId::new("tl_volley"),
        cue: 1,
        pass: 1,
        at_ms: 1500,
        error: Some(ProtocolError::NotFound {
            entity: EntityKind::Timeline,
            id: "tl_other".into(),
        }),
    });
    for (path, cause) in [
        (
            "C:/Users/me/Videos/Show/show.json",
            crate::CollectionCause::Open,
        ),
        ("/home/me/shows/talk.json", crate::CollectionCause::New),
        ("D:/Projects/show copy.json", crate::CollectionCause::SaveAs),
    ] {
        events.push(Event::CollectionFileChanged {
            path: path.into(),
            cause,
            client_id: ClientId::new("c1"),
            request_id: Some(RequestId::new("r7")),
        });
    }
    for unsaved in [true, false] {
        events.push(Event::CollectionUnsavedChanged { unsaved });
    }
    for cause in [crate::KindsCause::ClapScan, crate::KindsCause::EffectPacks] {
        events.push(Event::KindsChanged { cause });
    }
    events.push(Event::AgentApprovalRequested {
        approval: crate::AgentApproval::new("apr_4", "cursor", crate::AgentTransport::McpHttp),
    });
    for outcome in [
        crate::ApprovalOutcome::AllowedOnce,
        crate::ApprovalOutcome::AlwaysAllowed,
        crate::ApprovalOutcome::Denied,
        crate::ApprovalOutcome::TimedOut,
        crate::ApprovalOutcome::Closed,
    ] {
        events.push(Event::AgentApprovalResolved {
            approval_id: "apr_4".into(),
            outcome,
        });
    }
    events.push(Event::PairingAsked {
        ask: crate::PairingAsk::new("ask_1", "Stream Deck (Studio PC)", "192.168.1.57"),
    });
    for outcome in [
        crate::PairingAskOutcome::Allowed,
        crate::PairingAskOutcome::Denied,
        crate::PairingAskOutcome::TimedOut,
        crate::PairingAskOutcome::Closed,
    ] {
        events.push(Event::PairingAskEnded {
            ask_id: "ask_1".into(),
            outcome,
        });
    }
    events.push(Event::JtunnelSendersChanged {});
    events.push(Event::PilotChanged {
        scene_id: SceneId::new("scn_1"),
        enabled: true,
        driven: false,
    });
    events.push(Event::CastDevicesChanged {});
    events.push(Event::CameraKeyframe {
        source_id: SourceId::new("src_phone"),
        channel: 1,
    });
    events.push(Event::CameraDetached {
        source_id: SourceId::new("src_phone"),
        channel: 1,
        reason: "another device took over this camera".into(),
    });
    events.push(Event::CameraControlsChanged {
        source_id: SourceId::new("src_phone"),
        controls: phone_controls(),
    });
    events.push(Event::CameraControlsChanged {
        source_id: SourceId::new("src_phone"),
        controls: Vec::new(),
    });
    events.push(Event::CameraApplyControls {
        source_id: SourceId::new("src_phone"),
        channel: 1,
        controls: json!({"zoom": 250, "white_balance": "auto"})
            .as_object()
            .cloned()
            .unwrap_or_default(),
    });
    events.push(Event::EventsDropped { count: 1500 });
    events.push(Event::PluginStateChanged {
        plugin_id: PluginId::new("plg_1"),
        state: PluginState::Enabled,
        reason: None,
        remote_name: Some("Chat scenes".into()),
    });
    for reason in [
        PluginDisabledReason::CpuLimit,
        PluginDisabledReason::MemoryLimit,
        PluginDisabledReason::Trap,
        PluginDisabledReason::NeedsGrant,
    ] {
        events.push(Event::PluginStateChanged {
            plugin_id: PluginId::new("plg_1"),
            state: PluginState::Disabled,
            reason: Some(reason),
            remote_name: None,
        });
    }
    events.push(Event::PluginUninstalled {
        plugin_id: PluginId::new("plg_1"),
    });
    events.push(Event::GpuDeviceLost {
        cause: "Device lost (DXGI_ERROR_DEVICE_HUNG)".into(),
        blamed: vec!["fx/blur".into()],
        quarantined: vec!["fx/blur".into()],
        recovering: true,
    });
    events.push(Event::GpuEffectSlow {
        kind_id: "fx/blur".into(),
        took_us: 21_400,
        limit_us: 16_666,
        quarantined: vec!["fx/blur".into()],
    });
    events.push(Event::StatsTick {
        seq: 4,
        drops: DropCounts {
            capture_frames: 2,
            audio_frames: 5,
            render_ticks: 1,
            encode_frames: 4,
            encode_blocks: 6,
            output_packets: 7,
        },
        load: Some(EngineLoad {
            elapsed_ms: 2_000,
            program_frames: 120,
            cpu_ms: Some(150),
            cpus: 8,
            gpu_permille: Some(415),
        }),
        chains: Some(ChainCost {
            scene_chains: 1,
            scene_layers: 2,
            scene_passes: 2,
            item_effects: 1,
            item_layers: 3,
            item_passes: 3,
            layer_bytes: 132_710_400,
            stage_chains: 1,
            stage_layers: 2,
            stage_passes: 2,
        }),
        outputs: vec![
            OutputStatsInfo {
                output_id: OutputId::new("out_1"),
                uptime_ms: 61_000,
                bytes: 45_750_000,
                frames: 3_660,
                kbps: 6_000,
                dropped_frames: 3,
                dropped_packets: 1,
                health: OutputHealth::Fair,
            },
            OutputStatsInfo {
                output_id: OutputId::new("out_2"),
                uptime_ms: 400,
                bytes: 0,
                frames: 0,
                kbps: 0,
                dropped_frames: 0,
                dropped_packets: 0,
                health: OutputHealth::Waiting,
            },
            OutputStatsInfo {
                output_id: OutputId::new("out_3"),
                uptime_ms: 3_600_000,
                bytes: 2_700_000_000,
                frames: 216_000,
                kbps: 6_010,
                dropped_frames: 0,
                dropped_packets: 0,
                health: OutputHealth::Good,
            },
            OutputStatsInfo {
                output_id: OutputId::new("out_4"),
                uptime_ms: 90_000,
                bytes: 60_000_000,
                frames: 5_100,
                kbps: 0,
                dropped_frames: 260,
                dropped_packets: 41,
                health: OutputHealth::Poor,
            },
        ],
    });
    events.push(Event::LiveChanged {
        gesture_id: GestureId::new("drag_1"),
        client_id: ClientId::new("cli_7"),
        values: live_values(),
    });
    events.push(Event::LiveEnded {
        gesture_id: GestureId::new("drag_1"),
        client_id: ClientId::new("cli_7"),
        outcome: LiveOutcome::Committed,
        rev: Some(Rev(17)),
    });
    for outcome in [LiveOutcome::Cancelled, LiveOutcome::Expired] {
        events.push(Event::LiveEnded {
            gesture_id: GestureId::new("drag_2"),
            client_id: ClientId::new("cli_8"),
            outcome,
            rev: None,
        });
    }
    for auth in [
        YoutubeAuth::Unavailable,
        YoutubeAuth::SignedOut,
        YoutubeAuth::SigningIn,
        YoutubeAuth::SignedIn,
        YoutubeAuth::Other,
    ] {
        events.push(Event::YoutubeStatusChanged { auth });
    }
    events.push(Event::YoutubeHealthChanged {
        output_id: OutputId::new("out_live"),
        broadcast_id: "dQw4w9WgXcQ".into(),
        stream_id: "UCfixturechannelfixturestream1".into(),
        status: StreamStatus::Active,
        health: StreamHealth::Bad,
        issues: [
            IssueSeverity::Error,
            IssueSeverity::Warning,
            IssueSeverity::Info,
            IssueSeverity::Other,
        ]
        .into_iter()
        .map(|severity| HealthIssue {
            issue: "gopSizeLong".into(),
            severity,
            reason: "Check video settings".into(),
            description: "Please use a keyframe frequency of four seconds or less.".into(),
        })
        .collect(),
    });
    events.push(Event::FilterAssetsChanged {
        assets: filter_assets(),
    });
    events.push(Event::YoutubeStats {
        stats: audience_stats(),
    });
    events.push(Event::SourceSizeChanged {
        source_id: SourceId::new("window"),
        size: Some(PixelSize {
            width: 1280,
            height: 720,
        }),
        depth: None,
        duration_ms: None,
        objects: Vec::new(),
        textures: Vec::new(),
        error: None,
        warning: None,
    });
    events.push(Event::SourceSizeChanged {
        source_id: SourceId::new("window"),
        size: None,
        depth: None,
        duration_ms: None,
        objects: Vec::new(),
        textures: Vec::new(),
        error: None,
        warning: None,
    });
    events.push(Event::SourceSizeChanged {
        source_id: SourceId::new("ship"),
        size: None,
        depth: None,
        duration_ms: None,
        objects: Vec::new(),
        textures: Vec::new(),
        error: Some("asset `models/ship.glb` could not be read: no file is there (it may have been moved, renamed or deleted)".into()),
        warning: None,
    });
    events.push(Event::SourceSizeChanged {
        source_id: SourceId::new("theme"),
        size: Some(PixelSize {
            width: 1,
            height: 1,
        }),
        depth: None,
        duration_ms: Some(184_000),
        objects: Vec::new(),
        textures: Vec::new(),
        error: None,
        warning: None,
    });
    events.push(Event::SourceSizeChanged {
        source_id: SourceId::new("teapot"),
        size: Some(PixelSize {
            width: 512,
            height: 512,
        }),
        depth: Some(400),
        duration_ms: None,
        objects: vec![ModelObject {
            name: "body".into(),
            min: [0.0, 0.0, 0.0],
            max: [1.0, 1.0, 1.0],
        }],
        textures: vec![MaterialTexture {
            material: "glaze".into(),
            map: TextureMap::Normal,
            size: PixelSize {
                width: 1024,
                height: 1024,
            },
        }],
        error: None,
        warning: None,
    });
    events.push(Event::YoutubeStats {
        stats: AudienceStatsInfo {
            output_id: OutputId::new("out_live"),
            broadcast_id: "dQw4w9WgXcQ".into(),
            concurrent_viewers: None,
            likes: None,
            views: None,
        },
    });
    events.push(Event::MetersTick {
        sources: vec![SourceMeter {
            source_id: SourceId::new("src_mic"),
            peak: [db(0.5), db(0.25)],
            rms: [db(0.125), db(0.0625)],
        }],
        buses: vec![
            BusMeter {
                bus_id: BusId::new("bus_vod"),
                peak: [db(0.5), db(0.25)],
                rms: [db(0.125), db(0.0625)],
                true_peak: None,
                loudness: None,
            },
            BusMeter {
                bus_id: BusId::master(),
                peak: [db(0.5), db(0.25)],
                rms: [db(0.125), db(0.0625)],
                true_peak: Some([db(0.53125), db(0.25)]),
                loudness: Some(Loudness {
                    momentary: Some(db(-18.5)),
                    short_term: Some(db(-20.0)),
                    integrated: None,
                }),
            },
        ],
    });
    events
}

pub(crate) fn errors() -> Vec<ProtocolError> {
    let mut errors = vec![
        ProtocolError::UnsupportedVersion {
            client: crate::ProtocolVersion { major: 9, minor: 0 },
            server: PROTOCOL_VERSION,
        },
        ProtocolError::HandshakeRequired,
        ProtocolError::Malformed {
            reason: "missing field `id`".into(),
        },
        ProtocolError::EmptyBatch,
        ProtocolError::RevConflict {
            expected: Rev(4),
            current: Rev(5),
        },
        ProtocolError::invalid_argument("edits.0.name", "must not be empty"),
        ProtocolError::InvalidArgument {
            field: "edits.0.scene_id".into(),
            reason: "scene `scn_mask` is still referred to by source `src_mask_scene` \
                     (kind.scene_id), source `src_cam` (settings.mask); remove those \
                     references first, or send the batch `delete.plan` returns"
                .into(),
            blockers: vec![
                Blocker {
                    entity: EntityKind::Source,
                    id: "src_mask_scene".into(),
                    field: "kind.scene_id".into(),
                },
                Blocker {
                    entity: EntityKind::Source,
                    id: "src_cam".into(),
                    field: "settings.mask".into(),
                },
                Blocker {
                    entity: EntityKind::VideoMix,
                    id: "mix_mask".into(),
                    field: "mix.input.scene_id".into(),
                },
            ],
        },
        ProtocolError::UndoConflict {
            step_rev: Rev(9),
            client_id: ClientId::new("cli_8"),
            rev: Rev(11),
        },
        ProtocolError::HistoryEmpty {
            direction: HistoryDirection::Undo,
        },
        ProtocolError::HistoryEmpty {
            direction: HistoryDirection::Redo,
        },
        ProtocolError::ActionFailed {
            reason: "connection refused".into(),
        },
        ProtocolError::Unsupported {
            call: "pairing.start".into(),
        },
        ProtocolError::Forbidden {
            call: "output.start".into(),
            reason: "the plugin is not granted `outputs`".into(),
        },
        ProtocolError::HardwareSessionLimit {
            outputs: vec![OutputId::new("out_main"), OutputId::new("out_rec")],
            reason: "the hardware encoder refused the session".into(),
        },
        ProtocolError::TooLarge {
            size_bytes: 5_767_168,
            limit_bytes: 4_194_304,
        },
        ProtocolError::NotAllowed {
            reason: "the person declined this connection".into(),
        },
        ProtocolError::Internal {
            reason: "render thread stopped".into(),
        },
    ];
    for entity in [
        EntityKind::Scene,
        EntityKind::Item,
        EntityKind::Source,
        EntityKind::Output,
        EntityKind::Encoder,
        EntityKind::VideoMix,
        EntityKind::Filter,
        EntityKind::Bus,
        EntityKind::Device,
        EntityKind::Hotkey,
        EntityKind::Binding,
        EntityKind::Plugin,
        EntityKind::Pack,
        EntityKind::File,
        EntityKind::Approval,
        EntityKind::PairingAsk,
    ] {
        errors.push(ProtocolError::NotFound {
            entity,
            id: "x".into(),
        });
        errors.push(ProtocolError::AlreadyExists {
            entity,
            id: "x".into(),
        });
    }
    errors
}

pub(crate) fn client_messages() -> Vec<ClientMessage> {
    let mut msgs = vec![ClientMessage::Hello(Hello {
        protocol: PROTOCOL_VERSION,
        client_name: "jstream-cli".into(),
    })];
    let request = |n: usize, call| {
        ClientMessage::Request(Request {
            id: RequestId::new(format!("r{n}")),
            call,
        })
    };
    msgs.push(request(
        0,
        Call::Batch(Batch {
            edits: edits(),
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        }),
    ));
    msgs.push(request(
        2,
        Call::Batch(Batch {
            edits: live_values(),
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: Some(GestureId::new("drag_1")),
        }),
    ));
    msgs.push(request(
        1,
        Call::Batch(
            Batch::single(Edit::SceneDelete {
                scene_id: SceneId::new("scn_1"),
            })
            .expecting(Rev(12))
            .with_idempotency_key(IdempotencyKey::new("k-1")),
        ),
    ));
    for (n, action) in actions().into_iter().enumerate() {
        msgs.push(request(10 + n, Call::Action { action }));
    }
    for (n, query) in queries().into_iter().enumerate() {
        msgs.push(request(20 + n, Call::Query { query }));
    }
    msgs.push(request(
        30,
        Call::History(HistoryCall::new(HistoryOp::Undo)),
    ));
    msgs.push(request(
        31,
        Call::History(
            HistoryCall::new(HistoryOp::Redo)
                .expecting(Rev(15))
                .with_idempotency_key(IdempotencyKey::new("k-2")),
        ),
    ));
    msgs
}

pub(crate) fn server_messages() -> Vec<ServerMessage> {
    let mut msgs = vec![
        ServerMessage::Welcome(Welcome {
            protocol: PROTOCOL_VERSION,
            client_id: ClientId::new("cli_7"),
            rev: Rev(12),
            max_request_bytes: Some(4_194_304),
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r0"),
            result: CallResult::Batch {
                dropped_overrides: Vec::new(),
                rev: Rev(13),
                removed_hotkeys: vec![],
                removed_bindings: vec![],
            },
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r1"),
            result: CallResult::Batch {
                dropped_overrides: item_overrides()
                    .into_iter()
                    .map(|dropped| DroppedOverride {
                        scene_id: SceneId::new("scn_1_wide"),
                        dropped,
                    })
                    .collect(),
                rev: Rev(14),
                removed_hotkeys: hotkey_bindings(),
                removed_bindings: controller_bindings(),
            },
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r10"),
            result: CallResult::action(),
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r15"),
            result: CallResult::Action {
                result: Some(ActionResult::PairingStart {
                    code: SecretString::new("7K3M-9QXA"),
                    expires_in_secs: 120,
                    network: Some(NetworkAccess {
                        urls: vec!["https://studio.local:4456/".into()],
                        fingerprint: FINGERPRINT.into(),
                    }),
                }),
            },
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r17"),
            result: CallResult::Action {
                result: Some(ActionResult::CameraAttach {
                    channel: 1,
                    format: crate::CameraFormat::new(1280, 720, 30, 4000)
                        .facing(crate::CameraFacing::Front),
                    controls: serde_json::Map::new(),
                }),
            },
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r18"),
            result: CallResult::Action {
                result: Some(ActionResult::CameraAttach {
                    channel: 2,
                    format: crate::CameraFormat::new(1920, 1080, 60, 8000).microphone(false),
                    controls: json!({"zoom": 200, "exposure_compensation": -50})
                        .as_object()
                        .cloned()
                        .unwrap_or_default(),
                }),
            },
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r16"),
            result: CallResult::Action {
                result: Some(ActionResult::SceneSwitchAndWatch {
                    sheet: frame_sheet(),
                }),
            },
        }),
        ServerMessage::Response(Response {
            id: RequestId::new("r30"),
            result: CallResult::History {
                rev: Rev(15),
                step_rev: Rev(13),
                undo_depth: 4,
                redo_depth: 1,
            },
        }),
        ServerMessage::Error(ErrorResponse {
            id: None,
            error: ProtocolError::HandshakeRequired.into(),
        }),
    ];
    let broadcast = broadcasts().swap_remove(0);
    for result in [
        ActionResult::YoutubeSignIn {
            url: "https://accounts.google.com/o/oauth2/v2/auth?client_id=1234-fixture.apps.googleusercontent.com&redirect_uri=http%3A%2F%2F127.0.0.1%3A53682&response_type=code&scope=https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fyoutube&code_challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&code_challenge_method=S256&state=fixture-state".into(),
        },
        ActionResult::YoutubeCreateBroadcast {
            broadcast: broadcast.clone(),
        },
        ActionResult::YoutubeBindBroadcast {
            broadcast: broadcast.clone(),
        },
        ActionResult::YoutubeTransitionBroadcast { broadcast },
        ActionResult::PackWrite { pack: pack_info() },
    ] {
        msgs.push(ServerMessage::Response(Response {
            id: RequestId::new("r11"),
            result: CallResult::Action {
                result: Some(result),
            },
        }));
    }
    for result in query_results() {
        msgs.push(ServerMessage::Response(Response {
            id: RequestId::new("r20"),
            result: CallResult::Query { result },
        }));
    }
    for error in errors() {
        msgs.push(ServerMessage::Error(ErrorResponse::for_request(
            RequestId::new("r1"),
            error,
        )));
    }
    for event in events() {
        msgs.push(ServerMessage::Event(EventMessage { event }));
    }
    msgs
}

/// Every command (edit or action), as the classification view.
/// A pack as `pack.list` and `pack.write` report it.
fn pack_info() -> PackInfo {
    PackInfo {
        id: "glow".into(),
        folder: "glow".into(),
        kinds: vec!["glow/ramp".into()],
        loaded: true,
        written_by: Some("claude-desktop".into()),
        error: None,
    }
}

/// The files the video filters read, as `filter.assets` reports them (protocol 0.205):
/// one loaded, one loading and one that failed.
fn filter_assets() -> Vec<FilterAsset> {
    vec![
        FilterAsset {
            root: AssetRoot::Collection,
            path: "luts/teal.cube".into(),
            state: AssetLoad::Loaded,
            error: None,
        },
        FilterAsset {
            root: AssetRoot::Collection,
            path: "luts/warm.png".into(),
            state: AssetLoad::Loading,
            error: None,
        },
        FilterAsset {
            root: AssetRoot::Collection,
            path: "masks/vignette.psd".into(),
            state: AssetLoad::Failed,
            error: Some(
                "asset `masks/vignette.psd` could not be decoded as an image: unsupported format"
                    .into(),
            ),
        },
    ]
}

/// A pack folder whose latest load failed, as `pack.list` reports it (protocol 0.205).
fn broken_pack_info() -> PackInfo {
    PackInfo {
        id: "warp".into(),
        folder: "warp".into(),
        kinds: Vec::new(),
        loaded: false,
        written_by: None,
        error: Some(
            "warp/effect.toml: line 3: expected a string for `name`, found a number".into(),
        ),
    }
}

fn commands() -> Vec<Command> {
    let mut commands: Vec<Command> = edits().into_iter().map(Command::from).collect();
    commands.extend(actions().into_iter().map(Command::from));
    commands
}

/// The `const` values of `tag` across the `oneOf` alternatives of definition `def`.
fn schema_tags(schema: &Value, def: &str, tag: &str) -> BTreeSet<String> {
    let alternatives = schema["$defs"][def]["oneOf"]
        .as_array()
        .unwrap_or_else(|| panic!("$defs.{def} has no oneOf"));
    alternatives
        .iter()
        .map(|alt| {
            alt["properties"][tag]["const"]
                .as_str()
                .unwrap_or_else(|| panic!("an alternative of {def} has no `{tag}` const"))
                .to_owned()
        })
        .collect()
}

/// `noun.verb`, both parts snake_case.
fn is_noun_verb(name: &str) -> bool {
    let snake = |part: &str| {
        part.starts_with(|c: char| c.is_ascii_lowercase())
            && !part.ends_with('_')
            && !part.contains("__")
            && part
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
    };
    matches!(name.split_once('.'), Some((noun, verb)) if snake(noun) && snake(verb))
}

/// The MCP tool-name pattern from R-API-002: `^[a-zA-Z0-9_-]{1,128}$`.
fn is_valid_mcp_name(name: &str) -> bool {
    (1..=128).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

pub(crate) fn check_names_are_valid() {
    let schema = json_schema();
    let mut requests = BTreeSet::new();
    for name in schema_tags(&schema, "Edit", "type")
        .into_iter()
        .chain(schema_tags(&schema, "Action", "type"))
        .chain(schema_tags(&schema, "Query", "type"))
        .chain(schema_tags(&schema, "HistoryOp", "type"))
    {
        assert!(
            is_noun_verb(&name),
            "`{name}` is not noun.verb in snake_case"
        );
        let mcp = name.replace('.', "_");
        assert!(is_valid_mcp_name(&mcp), "MCP name `{mcp}` is invalid");
        assert!(requests.insert(name.clone()), "`{name}` is used twice");
    }
    for name in schema_tags(&schema, "Event", "type") {
        assert!(
            is_noun_verb(&name),
            "event `{name}` is not noun.verb in snake_case"
        );
    }
    // The Rust-side names agree with the wire tags.
    for (name, value) in edits()
        .iter()
        .map(|e| (e.name(), serde_json::to_value(e)))
        .chain(
            actions()
                .iter()
                .map(|a| (a.name(), serde_json::to_value(a))),
        )
        .chain(
            queries()
                .iter()
                .map(|q| (q.name(), serde_json::to_value(q))),
        )
        .chain(
            [HistoryOp::Undo, HistoryOp::Redo]
                .iter()
                .map(|h| (h.name(), serde_json::to_value(h))),
        )
        .chain(
            query_results()
                .iter()
                .map(|r| (r.name(), serde_json::to_value(r))),
        )
    {
        let value = value.expect("serializes");
        assert_eq!(value["type"].as_str(), Some(name));
    }
    for event in events() {
        let value = serde_json::to_value(&event).expect("serializes");
        assert_eq!(value["type"].as_str(), event.name());
    }
}

/// Every command a client can send (each edit, action, query and history op in
/// the schema) has a place in [`crate::PLUGIN_SCOPES`], and the table names nothing
/// else. A new command fails this until a PR places it in a class or under "never".
pub(crate) fn check_every_command_has_a_plugin_scope() {
    let schema = json_schema();
    let mut commands: BTreeSet<String> = ["Edit", "Action", "Query"]
        .into_iter()
        .flat_map(|def| schema_tags(&schema, def, "type"))
        .collect();
    commands.extend(
        [HistoryOp::Undo, HistoryOp::Redo]
            .into_iter()
            .map(|op| op.name().to_owned()),
    );
    let placed: BTreeSet<String> = crate::PLUGIN_SCOPES
        .iter()
        .map(|(name, _)| (*name).to_owned())
        .collect();
    let unplaced: Vec<&String> = commands.difference(&placed).collect();
    assert!(unplaced.is_empty(), "no plugin scope for {unplaced:?}");
    let unknown: Vec<&String> = placed.difference(&commands).collect();
    assert!(
        unknown.is_empty(),
        "plugin scopes for unknown commands {unknown:?}"
    );
}

pub(crate) fn check_every_command_is_classified() {
    let schema = json_schema();
    let edit_names = schema_tags(&schema, "Edit", "type");
    let action_names = schema_tags(&schema, "Action", "type");
    assert!(
        edit_names.is_disjoint(&action_names),
        "a name is both an edit and an action"
    );
    // The only ways to send a command are a batch of edits or a single action. A
    // query reads, and a history call carries no command.
    let call_kinds = schema_tags(&schema, "Call", "kind");
    assert_eq!(
        call_kinds,
        BTreeSet::from([
            "action".into(),
            "batch".into(),
            "history".into(),
            "query".into()
        ])
    );
    check_history_call_carries_no_command(&schema, &edit_names, &action_names);

    let mut seen = BTreeSet::new();
    for command in commands() {
        let name = command.name();
        seen.insert(name.to_owned());
        match command.class() {
            CommandClass::Edit => {
                assert!(edit_names.contains(name), "{name} classified as an edit");
                assert!(command.is_undoable() && command.is_batchable(), "{name}");
            }
            CommandClass::Action => {
                assert!(
                    action_names.contains(name),
                    "{name} classified as an action"
                );
                assert!(!command.is_undoable() && !command.is_batchable(), "{name}");
            }
        }
    }
    let all: BTreeSet<String> = edit_names.union(&action_names).cloned().collect();
    assert_eq!(
        seen, all,
        "every command in the schema has a classified fixture"
    );
}

/// A `history` call's fields are its op, `expected_rev` and `idempotency_key`: no
/// `edits`, no `action`, and no op that names an edit or an action.
fn check_history_call_carries_no_command(
    schema: &Value,
    edit_names: &BTreeSet<String>,
    action_names: &BTreeSet<String>,
) {
    let history = schema["$defs"]["Call"]["oneOf"]
        .as_array()
        .expect("Call has oneOf")
        .iter()
        .find(|alt| alt["properties"]["kind"]["const"] == "history")
        .expect("Call has a history alternative");
    // The alternative tags `kind` and refers to `HistoryCall` for the rest.
    let call = history["$ref"]
        .as_str()
        .and_then(|r| r.strip_prefix("#/$defs/"))
        .expect("the history alternative refers to its struct");
    let fields: BTreeSet<&str> = [&history["properties"], &schema["$defs"][call]["properties"]]
        .into_iter()
        .filter_map(Value::as_object)
        .flat_map(|props| props.keys().map(String::as_str))
        .collect();
    assert_eq!(
        fields,
        BTreeSet::from(["kind", "op", "expected_rev", "idempotency_key"]),
        "a history call carries no command"
    );
    let ops = schema_tags(schema, "HistoryOp", "type");
    assert!(
        ops.is_disjoint(edit_names) && ops.is_disjoint(action_names),
        "a history op is not a command"
    );
}

/// Every string in `value`, recursively.
fn strings_in(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::String(s) => {
            out.insert(s.clone());
        }
        Value::Array(items) => items.iter().for_each(|v| strings_in(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings_in(v, out)),
        _ => {}
    }
}

/// Every tag and enum value the schema allows: each `const` and each `enum` entry.
fn schema_literals(value: &Value, out: &mut BTreeSet<String>) {
    match value {
        Value::Array(items) => items.iter().for_each(|v| schema_literals(v, out)),
        Value::Object(map) => {
            if let Some(Value::String(c)) = map.get("const") {
                out.insert(c.clone());
            }
            if let Some(Value::Array(values)) = map.get("enum") {
                out.extend(values.iter().filter_map(|v| v.as_str().map(str::to_owned)));
            }
            map.values().for_each(|v| schema_literals(v, out));
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::{client_messages, schema_literals, server_messages, strings_in};
    use crate::{ClientMessage, ServerMessage, json_schema};
    use serde::Serialize;
    use serde::de::DeserializeOwned;
    use serde_json::Value;
    use std::collections::BTreeSet;
    use std::fmt::Debug;

    /// Whether `value` holds a `null` outside a settings value: under `settings`, `patch`,
    /// a parameter's `default` or `visible_if.equals`, or a generated `settings_schema`,
    /// `null` is data (no reference, reset to default).
    fn has_stray_null(value: &Value) -> bool {
        match value {
            Value::Null => true,
            Value::Array(items) => items.iter().any(has_stray_null),
            Value::Object(map) => map.iter().any(|(key, v)| {
                !matches!(
                    key.as_str(),
                    "settings" | "patch" | "default" | "equals" | "settings_schema" | "value"
                ) && has_stray_null(v)
            }),
            _ => false,
        }
    }

    fn round_trip<T: Serialize + DeserializeOwned + PartialEq + Debug>(value: &T) {
        let json = serde_json::to_string(value).expect("serializes");
        // No field is ever `null`: optional fields are omitted, and floats are finite.
        // Settings values are the exception: there `null` means no reference or the
        // default. So are shared values (`value`), which are any JSON a client sends.
        let tree: Value = serde_json::from_str(&json).expect("parses as JSON");
        assert!(!has_stray_null(&tree), "serialized a null: {json}");
        let back: T = serde_json::from_str(&json).expect("parses back");
        assert_eq!(&back, value, "round trip changed the value: {json}");
        let again = serde_json::to_string(&back).expect("serializes");
        assert_eq!(again, json, "serialization is not stable");
    }

    #[test]
    fn every_message_round_trips() {
        client_messages()
            .iter()
            .for_each(round_trip::<ClientMessage>);
        server_messages()
            .iter()
            .for_each(round_trip::<ServerMessage>);
    }

    #[test]
    fn fixtures_cover_every_variant_in_the_schema() {
        let mut used = BTreeSet::new();
        for msg in client_messages() {
            strings_in(&serde_json::to_value(&msg).expect("serializes"), &mut used);
        }
        for msg in server_messages() {
            strings_in(&serde_json::to_value(&msg).expect("serializes"), &mut used);
        }
        let mut allowed = BTreeSet::new();
        schema_literals(&json_schema(), &mut allowed);
        let missing: Vec<_> = allowed.difference(&used).collect();
        assert!(missing.is_empty(), "no fixture uses {missing:?}");
    }

    /// R-TEST-002: the schema snapshot is the API review. Regenerate it with
    /// `INSTA_UPDATE=always cargo test -p jstream-protocol` (or `cargo insta review`).
    #[test]
    fn schema_snapshot() {
        let schema = serde_json::to_string_pretty(&json_schema()).expect("serializes");
        insta::with_settings!({
            snapshot_path => "../schema",
            prepend_module_to_snapshot => false,
            omit_expression => true,
        }, {
            insta::assert_snapshot!("protocol", schema);
        });
    }

    /// Every fixture message, one JSON line each, so a wire-format change shows up as a
    /// readable diff next to the schema's.
    #[test]
    fn wire_examples_snapshot() {
        let mut lines = vec!["# client -> server".to_owned()];
        for msg in client_messages() {
            lines.push(serde_json::to_string(&msg).expect("serializes"));
        }
        lines.push("# server -> client".to_owned());
        for msg in server_messages() {
            lines.push(serde_json::to_string(&msg).expect("serializes"));
        }
        insta::with_settings!({
            snapshot_path => "../schema",
            prepend_module_to_snapshot => false,
            omit_expression => true,
        }, {
            insta::assert_snapshot!("examples", lines.join("\n"));
        });
    }
}
