//! A phone's camera through the engine (ADR-0283): `camera.attach` gives a session a
//! channel and the format the source asks for, only for a `remote_camera` source; a
//! second device takes over and the first hears why; binary frames are checked.

use super::{batch, block_on, code, connected, drain, edits};
use crate::Engine;
use jstream_control::Control;
use jstream_protocol::{
    Action, ActionResult, BinaryFrame, BinaryHeader, Call, CallResult, CameraFacing, CameraFormat,
    Edit, Event, PreviewCodec, Rev, Settings, SourceId, SourceKind, StreamKind,
};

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
    let action = Action::CameraAttach {
        source_id: SourceId::new(id),
        audio_channels,
    };
    match block_on(control.call(Call::Action { action })).map(|response| response.result) {
        Ok(CallResult::Action {
            result: Some(ActionResult::CameraAttach { channel, format }),
        }) => Ok((channel, format)),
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
