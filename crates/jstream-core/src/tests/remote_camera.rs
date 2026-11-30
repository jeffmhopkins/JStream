//! A phone's camera through the engine (ADR-0283): `camera.attach` gives a session a
//! channel and the format the source asks for, only for a `remote_camera` source; a
//! second device takes over and the first hears why; binary frames are checked. Its
//! camera controls (ADR-0289): the device reports them, and follows the setting.

use super::{batch, block_on, code, connected, drain, edits, query};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Action, ActionResult, BinaryFrame, BinaryHeader, Call, CallResult, CameraControlInfo,
    CameraFacing, CameraFormat, Edit, Event, PreviewCodec, Query, QueryResult, Rev, Settings,
    SourceId, SourceKind, StreamKind,
};
use serde_json::{Map, Value, json};

fn source(id: &str, kind: &str, settings: Settings) -> Edit {
    Edit::SourceCreate {
        source_id: SourceId::new(id),
        name: id.to_owned(),
        kind: SourceKind::Builtin { kind: kind.into() },
        settings,
        duplicated_from: None,
    }
}

fn attach(
    control: &dyn Control,
    id: &str,
    audio_channels: u8,
) -> Result<(u32, CameraFormat), String> {
    attach_with_controls(control, id, audio_channels).map(|(channel, format, _)| (channel, format))
}

fn attach_with_controls(
    control: &dyn Control,
    id: &str,
    audio_channels: u8,
) -> Result<(u32, CameraFormat, Map<String, Value>), String> {
    let action = Action::CameraAttach {
        source_id: SourceId::new(id),
        audio_channels,
    };
    match block_on(control.call(Call::Action { action })).map(|response| response.result) {
        Ok(CallResult::Action {
            result:
                Some(ActionResult::CameraAttach {
                    channel,
                    format,
                    controls,
                }),
        }) => Ok((channel, format, controls)),
        Ok(other) => panic!("not an attach result: {other:?}"),
        Err(error) => Err(code(&error).unwrap_or("other").to_owned()),
    }
}

fn video(channel: u32, keyframe: bool, codec: PreviewCodec, payload: &[u8]) -> BinaryFrame {
    BinaryFrame {
        header: BinaryHeader {
            kind: StreamKind::CameraVideo,
            channel,
            codec: Some(codec),
            keyframe,
            end: false,
            width: 1280,
            height: 720,
            pts_us: 0,
            rev: Rev(0),
        },
        payload: payload.into(),
    }
}

#[test]
fn a_device_attaches_to_a_remote_camera_source_only() {
    let engine = Engine::new();
    let control = connected(&engine);
    let mut quiet = Settings::new();
    quiet.insert("microphone", serde_json::Value::from(false));
    quiet.insert("camera", serde_json::Value::from("front"));
    quiet.insert("resolution", serde_json::Value::from("1080p"));
    batch(
        &control,
        edits(vec![
            source("phone", "remote_camera", Settings::new()),
            source("quiet", "remote_camera", quiet),
            source("color", "color", Settings::new()),
        ]),
    )
    .expect("sources");

    let (channel, format) = attach(&control, "phone", 1).expect("attach");
    assert_eq!(format, CameraFormat::new(1280, 720, 30, 4000));
    let (other, quiet) = attach(&control, "quiet", 1).expect("attach");
    assert_ne!(channel, other);
    assert_eq!((quiet.width, quiet.height), (1920, 1080));
    assert_eq!(quiet.facing, CameraFacing::Front);
    assert!(!quiet.microphone);

    assert_eq!(
        attach(&control, "color", 1).unwrap_err(),
        "invalid_argument"
    );
    assert_eq!(attach(&control, "nowhere", 1).unwrap_err(), "not_found");
    assert_eq!(
        attach(&control, "phone", 3).unwrap_err(),
        "invalid_argument"
    );
}

#[test]
fn a_second_device_takes_over_and_the_first_hears_why() {
    let engine = Engine::new();
    let first = connected(&engine);
    let second = connected(&engine);
    batch(
        &first,
        edits(vec![source("phone", "remote_camera", Settings::new())]),
    )
    .expect("source");
    let mut events = first.events();
    let (channel, _) = attach(&first, "phone", 1).expect("attach");
    drain(&mut events);
    attach(&second, "phone", 1).expect("take over");
    let detached = drain(&mut events)
        .into_iter()
        .find_map(|event| match event {
            Event::CameraDetached {
                source_id, channel, ..
            } => Some((source_id, channel)),
            _ => None,
        });
    assert_eq!(detached, Some((SourceId::new("phone"), channel)));
    // The first device's frames now go nowhere, quietly.
    first
        .send_binary(video(
            channel,
            true,
            PreviewCodec::H264,
            &[0, 0, 0, 1, 0x65],
        ))
        .expect("ignored");
}

#[test]
fn camera_frames_are_checked() {
    let engine = Engine::new();
    let control = connected(&engine);
    batch(
        &control,
        edits(vec![source("phone", "remote_camera", Settings::new())]),
    )
    .expect("source");
    let (channel, _) = attach(&control, "phone", 1).expect("attach");

    let wrong_codec = control.send_binary(video(channel, true, PreviewCodec::Jpeg, &[1]));
    assert_eq!(code(&wrong_codec.unwrap_err()), Some("invalid_argument"));
    let mut preview = video(channel, true, PreviewCodec::H264, &[1]);
    preview.header.kind = StreamKind::Preview;
    assert_eq!(
        code(&control.send_binary(preview).unwrap_err()),
        Some("invalid_argument")
    );
    let huge = vec![0; jstream_protocol::MAX_CAMERA_FRAME_BYTES + 1];
    assert_eq!(
        code(
            &control
                .send_binary(video(channel, true, PreviewCodec::H264, &huge))
                .unwrap_err()
        ),
        Some("invalid_argument")
    );
    // Before a keyframe, and on a channel never attached, a frame is dropped.
    control
        .send_binary(video(channel, false, PreviewCodec::H264, &[1]))
        .expect("dropped");
    control
        .send_binary(video(channel + 99, true, PreviewCodec::H264, &[1]))
        .expect("dropped");

    let unhandshaken = engine.connect();
    assert!(
        unhandshaken
            .send_binary(video(channel, true, PreviewCodec::H264, &[1]))
            .is_err()
    );
}

fn zoom(value: i32) -> CameraControlInfo {
    CameraControlInfo {
        name: "zoom".into(),
        min: 100,
        max: 800,
        step: 10,
        default: 100,
        value,
        auto: None,
    }
}

fn report(control: &dyn Control, id: &str, controls: Vec<CameraControlInfo>) -> Result<(), String> {
    let action = Action::CameraReportControls {
        source_id: SourceId::new(id),
        controls,
    };
    block_on(control.call(Call::Action { action }))
        .map(|_| ())
        .map_err(|error| code(&error).unwrap_or("other").to_owned())
}

fn listed(control: &dyn Control, id: &str) -> Vec<CameraControlInfo> {
    match query(
        control,
        Query::CameraControls {
            source_id: SourceId::new(id),
        },
    ) {
        Ok(QueryResult::CameraControls { controls }) => controls,
        other => panic!("not a camera.controls result: {other:?}"),
    }
}

#[test]
fn a_device_reports_its_controls_and_follows_the_setting() {
    let engine = Engine::new();
    let phone = connected(&engine);
    let desk = connected(&engine);
    let mut settings = Settings::new();
    settings.insert("camera_controls", json!({"zoom": 200}));
    batch(
        &desk,
        edits(vec![source("phone", "remote_camera", settings)]),
    )
    .expect("source");
    assert!(listed(&desk, "phone").is_empty(), "no device yet");
    assert_eq!(
        report(&phone, "phone", vec![zoom(100)]).unwrap_err(),
        "invalid_argument",
        "only the feeding session reports"
    );

    let mut events = desk.events();
    let (channel, _, controls) = attach_with_controls(&phone, "phone", 0).expect("attach");
    assert_eq!(
        controls.get("zoom"),
        Some(&json!(200)),
        "the attach carries the setting"
    );
    report(&phone, "phone", vec![zoom(200)]).expect("report");
    assert_eq!(listed(&desk, "phone"), vec![zoom(200)]);
    let changed = drain(&mut events).into_iter().any(|event| {
        matches!(event, Event::CameraControlsChanged { controls, .. } if controls == vec![zoom(200)])
    });
    assert!(changed, "no camera.controls_changed");
    let twice = vec![zoom(100), zoom(100)];
    assert_eq!(
        report(&phone, "phone", twice).unwrap_err(),
        "invalid_argument"
    );

    // A change of the setting reaches the device; another setting doesn't.
    let set = |patch: Value| {
        let mut settings = Settings::new();
        for (key, value) in patch.as_object().unwrap() {
            settings.insert(key.as_str(), value.clone());
        }
        batch(
            &desk,
            edits(vec![Edit::SourceSetSettings {
                source_id: SourceId::new("phone"),
                patch: settings,
            }]),
        )
        .expect("set");
    };
    set(json!({"camera_controls": {"zoom": 400, "torch": 1}}));
    let applied: Vec<_> = drain(&mut events)
        .into_iter()
        .filter_map(|event| match event {
            Event::CameraApplyControls {
                channel: c,
                controls,
                ..
            } => Some((c, controls)),
            _ => None,
        })
        .collect();
    assert_eq!(applied.len(), 1);
    assert_eq!(applied[0].0, channel);
    assert_eq!(
        Value::Object(applied[0].1.clone()),
        json!({"zoom": 400, "torch": 1})
    );
    set(json!({"bitrate_kbps": 6000}));
    assert!(
        !drain(&mut events)
            .iter()
            .any(|event| matches!(event, Event::CameraApplyControls { .. }))
    );

    // The controls go with the feed.
    block_on(phone.call(Call::Action {
        action: Action::CameraDetach {
            source_id: SourceId::new("phone"),
        },
    }))
    .expect("detach");
    assert!(listed(&desk, "phone").is_empty());
    let emptied = drain(&mut events).into_iter().any(|event| {
        matches!(event, Event::CameraControlsChanged { controls, .. } if controls.is_empty())
    });
    assert!(emptied, "no camera.controls_changed as the feed ended");
    assert!(matches!(
        query(
            &desk,
            Query::CameraControls {
                source_id: SourceId::new("nowhere")
            }
        ),
        Err(ref error) if code(error) == Some("not_found")
    ));
}
