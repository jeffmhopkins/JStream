//! A check that every field a collection saves has a place in the app that shows it,
//! so that nothing a collection holds changes what is shown without the app showing it.
//!
//! It walks the protocol schema snapshot (`crates/jstream-protocol/schema/protocol.snap`)
//! from `state.get`'s result, which carries every saved field of the collection, and
//! reads each type's fields (and each tagged variant, `[tag]`, with its fields as
//! `[tag].field`). A command (an `Action` or an `Edit`) counts by its variant only,
//! since the app reads any of them as words. [`SHOWN`] names, for each type, where the
//! app shows it and the fields it shows there. The test fails on a field the schema
//! has and [`SHOWN`] doesn't, so a new saved field, motion kind, binding target or
//! trigger can't land without saying where it is shown, and on one [`SHOWN`] names
//! that the schema no longer has.

use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// For each type `state.get` reaches: where the app shows it, and its fields there.
const SHOWN: &[(&str, &str, &str)] = &[
    (
        "Action",
        "Every action a key, trigger, cue or show runs reads as words (bindings::describe, Triggers tab, Automation tab)",
        "[agent.approve] [agent.forget] [audio.reset_loudness] [bus.mute] \
         [camera.attach] [camera.detach] [camera.report_controls] [channel.nudge] [channel.set_value] [channel.switch] [clock.hold] \
         [clock.release] [clock.step] [codec.delete] [codec.download] \
         [collection.new] [collection.open] [collection.revert] [collection.save] [collection.save_as] \
         [device.revoke] [effect.enable] [item.hide] [item.show] [item.toggle] \
         [item.trigger_motion] [live.cancel] [live.set] [output.clear_key] \
         [output.set_key] [output.start] [output.stop] [output.toggle] \
         [overlay.hide] [overlay.show] [overlay.toggle] [pack.delete] \
         [pack.write] [pairing.answer] [pairing.start] [pilot.input] [pilot.set_enabled] [plugin.clap_rescan] \
         [plugin.enable] [plugin.grant] [plugin.install] [plugin.uninstall] \
         [preview.report] [preview.request_keyframe] [preview.set_view] \
         [preview.show] \
         [preview.subscribe] [preview.unsubscribe] [privacy.set] [ptz.aim] \
         [ptz.drive] [ptz.focus] [ptz.home] [ptz.recall] [ptz.store] \
         [scene.aim_camera] [scene.cool] [scene.drive_camera] [scene.set_keyframe] \
         [scene.switch] [scene.switch_and_watch] [scene.warm] [scene.zoom_camera] [show.arm] \
         [show.back] [show.continue] [show.go_to] [show.go_to_number] \
         [show.pause] [show.play] [show.seek] [show.skip] [show.stop] \
         [source.mute] [source.restart] [source.seek] [studio.set_preview] \
         [studio.set_rendering] [studio.set_warm] [timeline.play] \
         [timeline.seek] [timeline.stop] [ui_settings.set] [values.set] \
         [youtube.bind_broadcast] [youtube.create_broadcast] [youtube.sign_in] \
         [youtube.sign_out] [youtube.transition_broadcast]",
    ),
    (
        "AudioClip",
        "Show panel: audio track clips",
        "clip_id fade_in_ms fade_out_ms gain_db length_ms source_id start_ms",
    ),
    ("AudioEncoding", "Encoders panel", "codec kbps"),
    (
        "AudioTrack",
        "Show panel: audio tracks, the mute on the head",
        "clips muted name track_id",
    ),
    (
        "Bezier",
        "Curve editor (Inspector Behaviour, transitions, lanes)",
        "x1 x2 y1 y2",
    ),
    (
        "Binding",
        "Keys & MIDI, Mappings › Triggers, Automation tab",
        "action trigger",
    ),
    (
        "BusInfo",
        "Mixer panel",
        "bus_id gain_db monitor muted name",
    ),
    ("BusMonitor", "Mixer panel: monitor", "device tap"),
    (
        "CameraFollow",
        "Filters (follow-pointer effect), Automation tab",
        "hold_zoom item_id lean_deg pitch_deg safe_margin_pct smooth_ms yaw_deg \
         zoom",
    ),
    (
        "CameraMotionModifier",
        "Scene properties › Camera motion, Automation tab",
        "[audio] [channel] [data] [drift] [impulse] [midi] [oscillate] [wiggle] \
         amount clock enabled mode modifier_id property",
    ),
    ("Canvas", "Video settings", "height width"),
    (
        "ChannelInfo",
        "Channels panel, Automation tab (its inputs)",
        "average_ms channel_id combine curve default fall_ms inputs name \
         off_value on rise_ms scene_id",
    ),
    ("Crop", "Inspector › Crop", "bottom left right top"),
    (
        "DataOn",
        "Keys & MIDI › Data and Audio trigger forms",
        "[changes] [equals] [equals].value [falls] [falls].level [rises] \
         [rises].level",
    ),
    ("Easing", "Transitions panel", "cubic_bezier"),
    ("EncoderProfile", "Encoders panel", "audio video"),
    (
        "EncoderProfileInfo",
        "Encoders panel",
        "name profile profile_id",
    ),
    (
        "FilterChains",
        "Filters panel, Properties › Filters",
        "audio video",
    ),
    (
        "FilterInfo",
        "Filters panel, Properties › Filters",
        "enabled filter_id kind settings",
    ),
    (
        "FilterOwner",
        "Filters panel (whose chain), Automation tab",
        "[item] [item].item_id [keyframe] [keyframe].item_id \
         [keyframe].scene_id [master] [output] [output].output_id [scene] \
         [scene].scene_id [source] [source].source_id",
    ),
    (
        "FolderInfo",
        "Scenes panel folders, Sequence folders",
        "folder_id name parent scene_id",
    ),
    (
        "HotkeyBinding",
        "Keys & MIDI, Inspector › Behaviour › Hotkeys, Automation tab",
        "action chord labels",
    ),
    (
        "ItemEasing",
        "Inspector › Behaviour › Scene switches",
        "cubic_bezier",
    ),
    (
        "ItemGeometry",
        "Inspector › Transform (Position and size, 3D), canvas",
        "billboard center depth_px fit_mode flip_h flip_v perspective_px \
         rotation_deg size surface tilt_deg turn_deg",
    ),
    (
        "ItemInfo",
        "Sources panel, Inspector, canvas; its motion in Inspector › Motion and the Automation tab",
        "blend crop effects effects_space geometry item_id locked motion \
         opacity placement source_id transform transition visible",
    ),
    (
        "ItemOverride",
        "Keyframe scenes: Inspector on the keyframe, Scenes panel keyframes",
        "crop effects geometry item_id motion opacity timing transform visible",
    ),
    (
        "ItemTransform",
        "Inspector › Transform",
        "position rotation_deg scale",
    ),
    (
        "ItemTransition",
        "Inspector › Behaviour › Scene switches",
        "appear delay_ms disappear easing glide",
    ),
    (
        "KeyframeMarker",
        "Show panel: keyframe markers",
        "at_ms keyframe_id marker_id preset_id",
    ),
    (
        "KeyframeTiming",
        "Inspector › Behaviour › keyframe timing",
        "delay_ms duration_ms easing",
    ),
    ("LabelInfo", "Labels manager", "color icon label_id name"),
    ("LanePoint", "Sequence panel lanes", "at_ms curve value"),
    ("LaneTarget", "Sequence panel lanes", "channel"),
    ("MasterInfo", "Filters panel: master stage", "filters"),
    (
        "MixInput",
        "Outputs panel: video mixes",
        "[preview] [program] [scene] [scene].scene_id",
    ),
    (
        "MixResolution",
        "Outputs panel: video mixes",
        "height width",
    ),
    (
        "MotionEffect",
        "Inspector › Motion (effect setting), Automation tab",
        "filter_id param",
    ),
    (
        "MotionKind",
        "Inspector › Motion, Channels inputs, Map control, Automation tab (kind_text)",
        "[audio] [audio].attack_ms [audio].audio [audio].audio_source \
         [audio].ceiling_db [audio].curve [audio].floor_db [audio].from \
         [audio].high_hz [audio].low_hz [audio].measure [audio].release_ms \
         [audio].to [channel] [channel].channel_id [channel].curve \
         [channel].from [channel].smoothing_ms [channel].to [data] \
         [data].color_from [data].curve [data].field [data].from [data].input \
         [data].key [data].palette [data].range [data].smoothing_ms \
         [data].states [data].to [drift] [drift].rate_per_s [drift].wrap \
         [impulse] [impulse].amplitude [impulse].decay_per_s \
         [impulse].duration_ms [impulse].frequency_hz [midi] [midi].channel \
         [midi].control [midi].controller [midi].curve [midi].from [midi].input \
         [midi].smoothing_ms [midi].to [oscillate] [oscillate].amplitude \
         [oscillate].period_ms [oscillate].phase [oscillate].shape [wiggle] \
         [wiggle].amplitude [wiggle].frequency_hz [wiggle].octaves \
         [wiggle].seed",
    ),
    (
        "MotionModifier",
        "Inspector › Motion, Automation tab",
        "[audio] [channel] [data] [drift] [impulse] [midi] [oscillate] [wiggle] \
         amount clock effect enabled mode modifier_id property source",
    ),
    (
        "MotionSetting",
        "Inspector › Motion (source setting), Automation tab",
        "material param",
    ),
    (
        "OutputInfo",
        "Outputs panel",
        "audio_buses encoder_profile filters kind output_id video_mix",
    ),
    (
        "OutputKind",
        "Outputs panel",
        "[cast] [cast].device_id [cast].remote_device_name [record] [record].container \
         [record].folder [record].path [rtmp] [rtmp].target [virtual_cam]",
    ),
    (
        "OverlayClip",
        "Show panel: overlays",
        "clip_id fade_in_ms fade_out_ms length_ms scene_id start_ms",
    ),
    (
        "OverlayTrack",
        "Show panel: overlay tracks, the mute on the head",
        "clips muted name track_id",
    ),
    (
        "ProgramClip",
        "Show panel: program",
        "clip_id length_ms preset_id scene_id",
    ),
    (
        "PtzShot",
        "Scene properties › PTZ shots, PTZ panel, Automation tab",
        "camera focus pan preset tilt zoom",
    ),
    (
        "RateControl",
        "Encoders panel",
        "[cbr] [cbr].kbps [vbr] [vbr].kbps [vbr].max_kbps",
    ),
    (
        "RtmpTarget",
        "Outputs panel",
        "[generic] [generic].url [youtube] [youtube].broadcast_id",
    ),
    (
        "SceneCamera",
        "Scene properties › Camera",
        "autofocus blur_px depth_sort fixed_aperture focus_px fov_deg position \
         roll_deg target",
    ),
    (
        "PixelSize",
        "Scene properties: Size and Resolution",
        "height width",
    ),
    (
        "SceneInfo",
        "Scenes panel, Inspector (scene), Scene properties, Automation tab",
        "background camera camera_anchor camera_follow camera_motion color \
         favourite filters folder icon include_audio items keep_warm labels \
         name overrides ptz_shots reflections resolution role scene_id share_space size \
         show_in_multiview timelines transition_in transition_out variant_of",
    ),
    ("SendInfo", "Mixer panel: sends", "bus_id gain_db source_id"),
    (
        "SequenceTrack",
        "Show panel: sequence tracks, the mute on the head",
        "cues muted name track_id",
    ),
    (
        "ShowBookmark",
        "Show panel: bookmarks",
        "at_ms bookmark_id continue_after_ms name note pausing preset_id",
    ),
    ("ShowCue", "Show panel: cues", "action at_ms cue_id"),
    (
        "ShowEnd",
        "Show panel: end",
        "[go_to] [go_to].bookmark_id [loop] [stop]",
    ),
    (
        "ShowInfo",
        "Show panel",
        "audio bookmarks end image_ms keyframes loops name next_monitor \
         overlays planned_ms preset_id program sequences show_id",
    ),
    (
        "ShowLoop",
        "Show panel: loops",
        "end_ms leave loop_id name preset_id start_ms",
    ),
    ("Size", "Inspector › Transform", "height width"),
    ("SourceAudio", "Mixer panel", "enabled follow gain_db muted"),
    (
        "SourceInfo",
        "Sources panel, Properties dialog, Automation tab (page grants)",
        "audio duplicated_from favourite filters kind labels name settings \
         source_id",
    ),
    (
        "SourceKind",
        "Sources panel, Properties dialog",
        "[builtin] [builtin].kind [scene] [scene].scene_id",
    ),
    (
        "StateGet",
        "The whole collection: each list below has its panel",
        "[state.get] [state.get].base_fps [state.get].bindings \
         [state.get].blending [state.get].buses [state.get].canvas \
         [state.get].channels [state.get].encoders [state.get].folders \
         [state.get].hotkeys [state.get].labels [state.get].master \
         [state.get].outputs [state.get].rev [state.get].scenes \
         [state.get].sends [state.get].shows [state.get].sources \
         [state.get].transitions [state.get].value_bindings \
         [state.get].video_mixes",
    ),
    (
        "Surface",
        "Inspector › 3D surface",
        "back emissive lit metalness roughness shadows",
    ),
    (
        "TimelineCue",
        "Sequence panel › Events lane, Automation tab",
        "action at_ms",
    ),
    (
        "TimelineInfo",
        "Sequence panel, Automation tab",
        "cues duration_ms folder labels lanes loop name starts stops \
         timeline_id",
    ),
    ("TimelineLane", "Sequence panel lanes", "on points target"),
    ("TimelineLoop", "Sequence panel bar", "from_ms range to_ms"),
    (
        "TimelineTrigger",
        "Sequence panel › Triggers, Mappings › Triggers, Automation tab",
        "[channel] [channel].channel_id [channel].delay_ms [channel].edge \
         [channel].level [keyframe] [keyframe].delay_ms [keyframe].edge \
         [keyframe].keyframe_id [keyframe].scene_id [scene] [scene].delay_ms \
         [scene].edge [scene].scene_id [timeline] [timeline].delay_ms \
         [timeline].edge [timeline].timeline_id",
    ),
    (
        "TransitionPresetInfo",
        "Transitions panel",
        "duration_ms easing kind name preset_id settings",
    ),
    ("TransitionsInfo", "Transitions panel", "default presets"),
    (
        "Trigger",
        "Keys & MIDI, Mappings › Triggers, Automation tab",
        "[audio] [audio].audio [audio].audio_source [audio].high_hz [audio].low_hz \
         [audio].measure [audio].on \
         [data] [data].field [data].input [data].key [data].on [midi_cc] \
         [midi_cc].channel [midi_cc].controller [midi_cc].input [midi_note] \
         [midi_note].channel [midi_note].input [midi_note].note [midi_program] \
         [midi_program].channel [midi_program].input [midi_program].program [pilot] \
         [pilot].item_id [pilot].on",
    ),
    (
        "ValueBinding",
        "Control buttons, Mappings tab, Automation tab",
        "[audio] [channel] [data] [drift] [impulse] [midi] [oscillate] [wiggle] \
         amount binding_id enabled mode target",
    ),
    (
        "ValueTarget",
        "Control buttons on each target, Mappings tab, Automation tab (value_target)",
        "[bus_gain] [bus_gain].bus_id [bus_mute] [bus_mute].bus_id \
         [filter_enabled] [filter_enabled].filter_id [filter_enabled].owner \
         [filter_setting] [filter_setting].filter_id [filter_setting].owner \
         [filter_setting].param [item_visible] [item_visible].item_id \
         [item_visible].scene_id [ptz_axis] [ptz_axis].axis [ptz_axis].camera \
         [send_gain] [send_gain].bus_id [send_gain].source_id [source_gain] \
         [source_gain].source_id [source_mute] [source_mute].source_id \
         [source_setting] [source_setting].param [source_setting].source_id",
    ),
    ("Vec2", "Inspector › Transform", "x y"),
    ("Vec3", "Scene properties › Camera, Inspector › 3D", "x y z"),
    (
        "VideoEncoding",
        "Encoders panel",
        "codec hardware keyframe_interval_s rate_control",
    ),
    (
        "VideoMix",
        "Outputs panel: video mixes",
        "fps_divisor input resolution",
    ),
    (
        "VideoMixInfo",
        "Outputs panel: video mixes",
        "mix mix_id name",
    ),
];

/// Commands: counted by variant, since the app reads any of them as words.
const COMMANDS: [&str; 2] = ["Action", "Edit"];
/// Types that flatten a [`MotionKind`](jstream_control::protocol::MotionKind): its
/// variants' fields are `MotionKind`'s, counted there.
const FLATTENED: [&str; 3] = ["ValueBinding", "MotionModifier", "CameraMotionModifier"];

/// The `const` a tagged variant's object holds: its tag.
fn tag_of(node: &Value) -> Option<String> {
    node.get("properties")?
        .as_object()?
        .values()
        .find_map(|v| v.get("const")?.as_str().map(str::to_owned))
}

/// Records `node`'s fields under `name` and walks into the types it refers to.
fn walk(
    defs: &serde_json::Map<String, Value>,
    node: &Value,
    name: &str,
    seen: &mut BTreeSet<String>,
    out: &mut BTreeMap<String, BTreeSet<String>>,
) {
    match node {
        Value::Object(map) => {
            if let Some(Value::String(r)) = map.get("$ref") {
                let def = r.rsplit('/').next().unwrap_or_default().to_owned();
                if seen.insert(def.clone())
                    && let Some(d) = defs.get(&def)
                {
                    walk(defs, d, &def, seen, out);
                }
            }
            let tag = tag_of(node);
            let command = COMMANDS.contains(&name) && tag.is_some();
            if let Some(Value::Object(props)) = map.get("properties") {
                if let Some(tag) = &tag {
                    out.entry(name.to_owned())
                        .or_default()
                        .insert(format!("[{tag}]"));
                }
                for (key, v) in props {
                    if v.get("const").is_some() {
                        continue;
                    }
                    if command {
                        continue;
                    }
                    if !(FLATTENED.contains(&name) && tag.is_some()) {
                        let field = match &tag {
                            Some(tag) => format!("[{tag}].{key}"),
                            None => key.clone(),
                        };
                        out.entry(name.to_owned()).or_default().insert(field);
                    }
                    walk(defs, v, name, seen, out);
                }
            }
            for key in [
                "items",
                "additionalProperties",
                "oneOf",
                "anyOf",
                "allOf",
                "prefixItems",
            ] {
                if let Some(v) = map.get(key) {
                    walk(defs, v, name, seen, out);
                }
            }
        }
        Value::Array(list) => {
            for v in list {
                walk(defs, v, name, seen, out);
            }
        }
        _ => {}
    }
}

/// Every type `state.get`'s result reaches, with its fields.
fn saved() -> BTreeMap<String, BTreeSet<String>> {
    let snap = include_str!("../../jstream-protocol/schema/protocol.snap");
    let json = snap
        .splitn(3, "---\n")
        .nth(2)
        .expect("the snapshot's front matter");
    let schema: Value = serde_json::from_str(json).expect("the schema");
    let defs = schema["$defs"].as_object().expect("definitions");
    let root = defs["QueryResult"]["oneOf"]
        .as_array()
        .expect("variants")
        .iter()
        .find(|v| tag_of(v).as_deref() == Some("state.get"))
        .expect("state.get");
    let mut out = BTreeMap::new();
    walk(defs, root, "StateGet", &mut BTreeSet::new(), &mut out);
    out
}

#[test]
fn every_saved_field_has_a_place_in_the_app() {
    let saved = saved();
    let shown: BTreeMap<&str, (&str, BTreeSet<String>)> = SHOWN
        .iter()
        .map(|(t, place, fields)| {
            (
                *t,
                (
                    *place,
                    fields.split_whitespace().map(str::to_owned).collect(),
                ),
            )
        })
        .collect();
    let mut unshown = Vec::new();
    for (t, fields) in &saved {
        let listed = shown
            .get(t.as_str())
            .map(|(_, f)| f.clone())
            .unwrap_or_default();
        for field in fields.difference(&listed) {
            unshown.push(format!("{t} {field}"));
        }
    }
    let mut gone = Vec::new();
    for (t, (_, fields)) in &shown {
        let has = saved.get(*t).cloned().unwrap_or_default();
        for field in fields.difference(&has) {
            gone.push(format!("{t} {field}"));
        }
    }
    assert!(
        unshown.is_empty(),
        "these saved fields have no place in the app: show each one (the Automation tab, \
         crate::automation, lists anything that changes the output by itself), then add it to \
         SHOWN with where it is shown:\n{}",
        unshown.join("\n")
    );
    assert!(
        gone.is_empty(),
        "SHOWN names fields the protocol no longer saves:\n{}",
        gone.join("\n")
    );
    assert!(shown.values().all(|(place, _)| !place.trim().is_empty()));
}
