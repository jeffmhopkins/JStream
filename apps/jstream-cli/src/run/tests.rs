//! Golden output (human and `--json`) and exit codes of whole CLI runs against the mock.

use super::{CLIENT_NAME, Connector, connect, fit_captures, read_token, run, stream_events};
use crate::args::Connection;
use crate::block::block_on;
use crate::exit::{self, CliError};
use jstream_control::protocol::{
    Batch, Call, Canvas, ClientId, Crop, DropCounts, Edit, EngineLoad, Event, GestureId, Hello,
    ItemGeometry, ItemId, ItemTransform, LiveOutcome, OutputHealth, OutputId, OutputState,
    OutputStatsInfo, PROTOCOL_VERSION, Response, Rev, SceneId, SourceId, SourceInfo, SourceKind,
    Welcome,
};
use jstream_control::{BoxFuture, Control, ControlError, EventStream, MockControl, MockEngine};
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

/// What one CLI run printed and returned.
#[derive(Debug, PartialEq)]
struct Outcome {
    code: u8,
    out: String,
    err: String,
}

fn strings(line: &[&str]) -> Vec<String> {
    line.iter().map(|s| (*s).to_owned()).collect()
}

/// Runs the CLI with `line`, connecting through `connector`, with empty input.
fn run_with(connector: Connector<'_>, line: &[&str]) -> Outcome {
    run_with_input(connector, line, "")
}

/// Runs the CLI with `line` and `input` as its stdin, connecting through `connector`.
fn run_with_input(connector: Connector<'_>, line: &[&str], input: &str) -> Outcome {
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let code = run(
        &strings(line),
        connector,
        &mut input.as_bytes(),
        &mut out,
        &mut err,
    );
    Outcome {
        code,
        out: String::from_utf8(out).expect("utf-8 output"),
        err: String::from_utf8(err).expect("utf-8 errors"),
    }
}

/// Runs the CLI with `line` against a new session of `engine`.
fn run_on(engine: &MockEngine, line: &[&str]) -> Outcome {
    run_with(
        &|_: &Connection| -> Result<Box<dyn Control>, CliError> { Ok(Box::new(engine.connect())) },
        line,
    )
}

fn ok(out: &str) -> Outcome {
    Outcome {
        code: exit::OK,
        out: out.into(),
        err: String::new(),
    }
}

fn failed(code: u8, err: &str) -> Outcome {
    Outcome {
        code,
        out: String::new(),
        err: err.into(),
    }
}

fn session(engine: &MockEngine) -> MockControl {
    let control = engine.connect();
    block_on(control.hello(Hello {
        protocol: PROTOCOL_VERSION,
        client_name: "test".into(),
    }))
    .expect("hello");
    control
}

/// An engine at rev 1 holding two scenes, a source placed twice in `main`, and the
/// stopped output `out_1`. The setup session is `mock_1`.
fn populated() -> MockEngine {
    let engine = MockEngine::new().with_output(OutputId::new("out_1"));
    let setup = session(&engine);
    let batch = Batch {
        edits: vec![
            Edit::SceneCreate {
                scene_id: SceneId::new("main"),
                name: "Main".into(),
                role: None,
            },
            Edit::SceneCreate {
                scene_id: SceneId::new("brb"),
                name: "Be right back".into(),
                role: None,
            },
            Edit::SourceCreate {
                source_id: SourceId::new("cam"),
                name: "Camera".into(),
                kind: SourceKind::Builtin {
                    kind: "webcam".into(),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
            Edit::ItemAdd {
                scene_id: SceneId::new("main"),
                item_id: ItemId::new("cam_1"),
                source_id: SourceId::new("cam"),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
            Edit::ItemAdd {
                scene_id: SceneId::new("main"),
                item_id: ItemId::new("cam_2"),
                source_id: SourceId::new("cam"),
                transform: None,
                geometry: None,
                opacity: None,
                blend: None,
            },
        ],
        expected_rev: None,
        idempotency_key: None,
        ends_gesture: None,
    };
    block_on(setup.call(Call::Batch(batch))).expect("setup batch");
    engine
}

fn refuse(_: &Connection) -> Result<Box<dyn Control>, CliError> {
    Err(CliError::Control(ControlError::Disconnected {
        reason: "refused".into(),
    }))
}

#[test]
fn video_snapshot_on_the_mock_reports_internal() {
    let engine = MockEngine::new();
    assert_eq!(
        run_on(&engine, &["video", "snapshot"]),
        failed(
            19,
            "error: internal error: the mock engine does not implement video.snapshot (internal)\n"
        )
    );
}

#[test]
fn version_and_help_need_no_connection() {
    let version = env!("CARGO_PKG_VERSION");
    assert_eq!(
        run_with(&refuse, &["version"]),
        ok(&format!(
            "jstream-cli {version}, protocol {PROTOCOL_VERSION}\n"
        ))
    );
    assert_eq!(
        run_with(&refuse, &["--json", "version"]),
        ok(&format!(
            "{{\"cli\":\"{version}\",\"protocol\":{{\"major\":{},\"minor\":{}}}}}\n",
            PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor
        ))
    );
    let help = run_with(&refuse, &["help"]);
    assert_eq!(help.code, exit::OK);
    assert_eq!(help.out, crate::args::USAGE);
    assert_eq!(
        run_with(&refuse, &["--mock", "--help"]).out,
        crate::args::USAGE
    );
}

#[test]
fn hello_prints_the_session() {
    let engine = populated();
    assert_eq!(
        run_on(&engine, &["--mock", "hello"]),
        ok(&format!(
            "connected: protocol {PROTOCOL_VERSION}, client mock_2, rev 1\n"
        ))
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "hello"]),
        ok(&format!(
            "{{\"protocol\":{{\"major\":{},\"minor\":{}}},\"client_id\":\"mock_3\",\"rev\":1}}\n",
            PROTOCOL_VERSION.major, PROTOCOL_VERSION.minor
        ))
    );
}

#[test]
fn scene_list_golden() {
    let engine = populated();
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "list"]),
        ok("rev 1\n\
            ID    NAME           ROLE   ITEMS\n\
            main  Main           scene  2\n\
            brb   Be right back  scene  0\n")
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "scene", "list"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":{"type":"scene.list","rev":1,"#,
            r#""scenes":[{"scene_id":"main","name":"Main","item_count":2},"#,
            r#"{"scene_id":"brb","name":"Be right back","item_count":0}]}}}"#,
            "\n"
        ))
    );
    assert_eq!(
        run_on(&MockEngine::new(), &["--mock", "scene", "list"]),
        ok("rev 0\nno scenes\n")
    );
}

#[test]
fn source_list_golden() {
    let engine = populated();
    let nest = [
        "--mock",
        "edit",
        "source.create",
        "nest",
        "Nested BRB",
        "scene:brb",
    ];
    assert_eq!(run_on(&engine, &nest), ok("applied: rev 2 (req_1)\n"));
    assert_eq!(
        run_on(&engine, &["--mock", "source", "list"]),
        ok("rev 2\n\
            ID    NAME        KIND\n\
            cam   Camera      builtin:webcam\n\
            nest  Nested BRB  scene:brb\n")
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "source", "list"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":{"type":"source.list","rev":2,"#,
            r#""sources":[{"source_id":"cam","name":"Camera","kind":{"type":"builtin","kind":"webcam"}},"#,
            r#"{"source_id":"nest","name":"Nested BRB","kind":{"type":"scene","scene_id":"brb"},"#,
            r#""audio":{"enabled":true,"follow":"when_shown","gain_db":0.0,"muted":false}}]}}}"#,
            "\n"
        ))
    );
    assert_eq!(
        run_on(&MockEngine::new(), &["--mock", "source", "list"]),
        ok("rev 0\nno sources\n")
    );
}

#[test]
fn item_list_golden() {
    let engine = populated();
    let line = [
        "--mock",
        "edit",
        "item.set_transform",
        "cam_2",
        "100",
        "50.5",
        "0.5",
        "0.5",
        "-90",
        "item.set_crop",
        "cam_2",
        "0",
        "0",
        "10",
        "0",
        "item.set_visible",
        "cam_2",
        "false",
    ];
    assert_eq!(run_on(&engine, &line), ok("applied: rev 2 (req_1)\n"));
    assert_eq!(
        run_on(&engine, &["--mock", "item", "list", "main"]),
        ok("rev 2, scene main\n\
            ID     SOURCE  VISIBLE  POSITION  SCALE    ROTATION  CROP\n\
            cam_1  cam     true     0,0       1,1      0         0,0,0,0\n\
            cam_2  cam     false    100,50.5  0.5,0.5  -90       0,0,10,0\n")
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "item", "list", "main"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":{"type":"item.list","rev":2,"#,
            r#""scene_id":"main","items":[{"item_id":"cam_1","source_id":"cam","placement":"legacy","#,
            r#""transform":{"position":{"x":0.0,"y":0.0},"scale":{"x":1.0,"y":1.0},"rotation_deg":0.0},"#,
            r#""crop":{"left":0,"top":0,"right":0,"bottom":0},"visible":true,"opacity":1.0,"blend":"normal"},"#,
            r#"{"item_id":"cam_2","source_id":"cam","placement":"legacy","#,
            r#""transform":{"position":{"x":100.0,"y":50.5},"scale":{"x":0.5,"y":0.5},"rotation_deg":-90.0},"#,
            r#""crop":{"left":0,"top":0,"right":10,"bottom":0},"visible":false,"opacity":1.0,"blend":"normal"}]}}}"#,
            "\n"
        ))
    );
    assert_eq!(
        run_on(&engine, &["--mock", "item", "list", "brb"]),
        ok("rev 2, scene brb\nno items\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "item", "list", "nope"]),
        failed(15, "error: scene `nope` does not exist (not_found)\n")
    );
}

#[test]
fn state_get_golden() {
    let engine = populated();
    assert_eq!(
        run_on(&engine, &["--mock", "edit", "item.reorder", "cam_2", "0"]),
        ok("applied: rev 2 (req_1)\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "state", "get"]),
        ok("rev 2\n\
            sources:\n\
           \x20 ID   NAME    KIND\n\
           \x20 cam  Camera  builtin:webcam\n\
            scene main (Main):\n\
           \x20 ID     SOURCE  VISIBLE  POSITION  SCALE  ROTATION  CROP\n\
           \x20 cam_2  cam     true     0,0       1,1    0         0,0,0,0\n\
           \x20 cam_1  cam     true     0,0       1,1    0         0,0,0,0\n\
            scene brb (Be right back):\n\
           \x20 no items\n\
            outputs:\n\
           \x20 no outputs\n")
    );
    let item = |id: &str| {
        format!(
            r#"{{"item_id":"{id}","source_id":"cam","placement":"legacy","transform":{{"position":{{"x":0.0,"y":0.0}},"scale":{{"x":1.0,"y":1.0}},"rotation_deg":0.0}},"crop":{{"left":0,"top":0,"right":0,"bottom":0}},"visible":true,"opacity":1.0,"blend":"normal"}}"#
        )
    };
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "state", "get"]),
        ok(&format!(
            "{}{}{},{}{}{}\n",
            r#"{"id":"req_1","result":{"kind":"query","result":{"type":"state.get","rev":2,"canvas":{"width":1920,"height":1080},"blending":"srgb","#,
            r#""sources":[{"source_id":"cam","name":"Camera","kind":{"type":"builtin","kind":"webcam"}}],"scenes":[{"scene_id":"main","name":"Main","items":["#,
            item("cam_2"),
            item("cam_1"),
            r#"]},{"scene_id":"brb","name":"Be right back","items":[]}],"outputs":[],"encoders":[],"video_mixes":[],"#,
            r#""buses":[{"bus_id":"master","name":"Master","gain_db":0.0,"muted":false}],"sends":[],"hotkeys":[],"transitions":{"presets":[{"preset_id":"cut","name":"Cut","kind":"cut","duration_ms":0,"easing":"ease_in_out"}],"default":"cut"}}}}"#,
        ))
    );
    assert_eq!(
        run_on(&MockEngine::new(), &["--mock", "state", "get"]),
        ok("rev 0\nsources:\n  no sources\nno scenes\noutputs:\n  no outputs\n")
    );
}

/// Protocol 0.12's grouping (`scene.set_role`, `item.move`) and 0.11's geometry and
/// canvas edits, as one batch, and how the tables show them.
#[test]
fn groups_geometry_and_canvas_golden() {
    let engine = populated();
    let line = [
        "--mock",
        "edit",
        "scene.create",
        "grp",
        "Cameras",
        "scene.set_role",
        "grp",
        "group",
        "source.create",
        "grp_src",
        "Cameras",
        "scene:grp",
        "item.add",
        "main",
        "grp_1",
        "grp_src",
        "item.move",
        "cam_1",
        "grp",
        "0",
        "item.move",
        "cam_2",
        "grp",
        "1",
        "item.set_geometry",
        "cam_2",
        "320",
        "180",
        "640",
        "360",
        "0",
        "fill",
        "canvas.set_size",
        "1280",
        "720",
    ];
    assert_eq!(run_on(&engine, &line), ok("applied: rev 2 (req_1)\n"));
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "list"]),
        ok("rev 2\n\
            ID    NAME           ROLE   ITEMS\n\
            main  Main           scene  1\n\
            brb   Be right back  scene  0\n\
            grp   Cameras        group  2\n")
    );
    let state = run_on(&engine, &["--mock", "state", "get"]);
    assert_eq!(state.code, exit::OK, "{state:?}");
    assert!(
        state.out.contains("\ngroup grp (Cameras):\n"),
        "{}",
        state.out
    );
    let json = run_on(&engine, &["--json", "--mock", "state", "get"]);
    let value: Value = serde_json::from_str(json.out.trim()).expect("json");
    let result = &value["result"]["result"];
    assert_eq!(result["canvas"], json!({"width": 1280, "height": 720}));
    let group = &result["scenes"][2];
    assert_eq!(group["role"], "group");
    assert_eq!(group["items"][0]["item_id"], "cam_1");
    assert_eq!(
        group["items"][1]["geometry"],
        json!({
            "center": {"x": 320.0, "y": 180.0},
            "size": {"width": 640.0, "height": 360.0},
            "fit_mode": "fill",
            "rotation_deg": 0.0,
            "tilt_deg": 0.0,
            "turn_deg": 0.0,
            "depth_px": 0.0
        })
    );

    // The group's own placement can't move into the group: it would contain itself.
    let cycle = run_on(
        &engine,
        &["--mock", "edit", "item.move", "grp_1", "grp", "0"],
    );
    assert_eq!(
        cycle,
        failed(
            17,
            "error: invalid `edits.0.scene_id`: moving item `grp_1` (source `grp_src`) into \
             scene `grp` would create a cycle: scene `grp` -> source `grp_src` -> scene `grp` \
             (invalid_argument)\n"
        )
    );
}

#[test]
fn edits_go_as_one_batch_golden() {
    let engine = populated();
    let line = [
        "--mock",
        "edit",
        "--expected-rev",
        "1",
        "--idempotency-key",
        "k1",
        "scene.rename",
        "brb",
        "Back soon",
        "item.set_visible",
        "cam_2",
        "false",
        "item.set_crop",
        "cam_2",
        "0",
        "0",
        "10",
        "0",
        "item.set_transform",
        "cam_2",
        "100",
        "50",
        "0.5",
        "0.5",
        "0",
        "item.reorder",
        "cam_2",
        "0",
        "item.remove",
        "cam_1",
    ];
    // Six edits, one revision.
    assert_eq!(run_on(&engine, &line), ok("applied: rev 2 (req_1)\n"));
    assert_eq!(engine.rev(), Rev(2));
    assert_eq!(
        run_on(
            &engine,
            &["--json", "--mock", "edit", "scene.delete", "brb"]
        ),
        ok("{\"id\":\"req_1\",\"result\":{\"kind\":\"batch\",\"rev\":3}}\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "list"]),
        ok("rev 3\nID    NAME  ROLE   ITEMS\nmain  Main  scene  1\n")
    );
}

#[test]
fn a_failing_edit_applies_nothing() {
    let engine = populated();
    let line = [
        "--mock",
        "edit",
        "scene.create",
        "extra",
        "Extra",
        "item.remove",
        "nope",
    ];
    assert_eq!(
        run_on(&engine, &line),
        failed(15, "error: item `nope` does not exist (not_found)\n")
    );
    assert_eq!(engine.rev(), Rev(1));
}

#[test]
fn engine_errors_golden_and_exit_codes() {
    let engine = populated();
    // A stale revision: nothing is applied.
    let stale = ["edit", "--expected-rev", "0", "scene.delete", "main"];
    assert_eq!(
        run_on(&engine, &[&["--mock"][..], &stale].concat()),
        failed(
            14,
            "error: expected rev 0, but the state is at rev 1 (rev_conflict)\n"
        )
    );
    assert_eq!(
        run_on(&engine, &[&["--json", "--mock"][..], &stale].concat()),
        failed(
            14,
            "{\"error\":{\"code\":\"rev_conflict\",\"current\":1,\"expected\":0,\
             \"message\":\"expected rev 0, but the state is at rev 1\"}}\n"
        )
    );
    assert_eq!(engine.rev(), Rev(1));
    assert_eq!(
        run_on(
            &engine,
            &["--mock", "edit", "scene.create", "main", "Again"]
        ),
        failed(16, "error: scene `main` already exists (already_exists)\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "edit", "source.delete", "cam"]),
        failed(
            17,
            "error: invalid `edits.0.source_id`: source `cam` is placed by items; \
             remove them first (invalid_argument)\n"
        )
    );
    assert_eq!(
        run_on(&engine, &["--mock", "output", "stop", "out_1"]),
        failed(
            18,
            "error: action failed: output `out_1` is not running (action_failed)\n"
        )
    );
    assert_eq!(
        run_on(&engine, &["--mock", "output", "status", "nope"]),
        failed(15, "error: output `nope` does not exist (not_found)\n")
    );
}

#[test]
fn outputs_golden() {
    let engine = populated();
    assert_eq!(
        run_on(&engine, &["--mock", "output", "status", "out_1"]),
        ok("out_1: stopped, stream key not set\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "output", "start", "out_1"]),
        ok("output.start accepted for out_1 (req_1)\n")
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "output", "status", "out_1"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":"#,
            r#"{"type":"output.status","output_id":"out_1","state":"active","key_set":false,"encoder_sessions":0,"hardware_sessions":0,"cleartext":false}}}"#,
            "\n"
        ))
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "output", "stop", "out_1"]),
        ok("{\"id\":\"req_1\",\"result\":{\"kind\":\"action\"}}\n")
    );
}

/// Runs the CLI with `line` and `input` as stdin against a new session of `engine`.
fn run_on_with_input(engine: &MockEngine, line: &[&str], input: &str) -> Outcome {
    run_with_input(
        &|_: &Connection| -> Result<Box<dyn Control>, CliError> { Ok(Box::new(engine.connect())) },
        line,
        input,
    )
}

#[test]
fn configured_outputs_golden() {
    let engine = MockEngine::new();
    let create = [
        "--mock",
        "edit",
        "output.create",
        "yt",
        "rtmp://old.example.com/live2",
        "output.create",
        "tw",
        "rtmp://live.twitch.tv/app",
        "output.set_target",
        "yt",
        "rtmps://a.rtmps.youtube.com:443/live2",
    ];
    assert_eq!(run_on(&engine, &create), ok("applied: rev 1 (req_1)\n"));
    let table = "\
        \x20 ID  KIND  TARGET\n\
        \x20 tw  rtmp  rtmp://live.twitch.tv/app\n\
        \x20 yt  rtmp  rtmps://a.rtmps.youtube.com:443/live2\n";
    let unindented = table.replace("\n  ", "\n");
    assert_eq!(
        run_on(&engine, &["--mock", "output", "list"]),
        ok(&format!("rev 1\n{}", &unindented[2..]))
    );
    assert_eq!(
        run_on(&engine, &["--mock", "state", "get"]),
        ok(&format!(
            "rev 1\nsources:\n  no sources\nno scenes\noutputs:\n{table}"
        ))
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "output", "list"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":{"type":"output.list","rev":1,"outputs":["#,
            r#"{"output_id":"tw","kind":{"type":"rtmp","target":{"type":"generic","url":"rtmp://live.twitch.tv/app"}}},"#,
            r#"{"output_id":"yt","kind":{"type":"rtmp","target":{"type":"generic","url":"rtmps://a.rtmps.youtube.com:443/live2"}}}"#,
            "]}}}\n"
        ))
    );
    assert_eq!(
        run_on(&engine, &["--mock", "edit", "output.delete", "tw"]),
        ok("applied: rev 2 (req_1)\n")
    );
    // The engine refuses a URL that carries a credential, without repeating it.
    assert_eq!(
        run_on(
            &engine,
            &[
                "--mock",
                "edit",
                "output.set_target",
                "yt",
                "rtmp://u:hunter2@host/app"
            ]
        ),
        failed(
            17,
            "error: invalid `edits.0.target.url`: must not carry credentials \
             (`user:password@`): set the stream key with `output.set_key` (invalid_argument)\n"
        )
    );
    assert_eq!(engine.rev(), Rev(2));
}

/// The stream key comes from stdin or `--key-file`, never from the command line, and is
/// never printed.
#[test]
fn stream_keys_golden() {
    let engine = MockEngine::new();
    let yt = OutputId::new("yt");
    let create = ["--mock", "edit", "output.create", "yt", "rtmp://host/live2"];
    assert_eq!(run_on(&engine, &create), ok("applied: rev 1 (req_1)\n"));
    let key = || engine.stream_key(&yt).map(|key| key.expose().to_owned());

    assert_eq!(
        run_on_with_input(
            &engine,
            &["--mock", "output", "set-key", "yt"],
            "abcd-1234\n"
        ),
        ok("output.set_key accepted for yt (req_1)\n")
    );
    assert_eq!(key().as_deref(), Some("abcd-1234"));
    assert_eq!(
        run_on(&engine, &["--mock", "output", "status", "yt"]),
        ok(
            "yt: stopped, stream key set; warning: plain rtmp://, the stream key is sent unencrypted\n"
        )
    );

    let dir = std::env::temp_dir().join(format!("jstream-cli-key-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("key");
    let path = file.to_str().expect("a UTF-8 temp path").to_owned();
    std::fs::write(&file, "  efgh-5678\r\n").expect("written");
    let from_file = [
        "--json",
        "--mock",
        "output",
        "set-key",
        "yt",
        "--key-file",
        &path,
    ];
    assert_eq!(
        run_on_with_input(&engine, &from_file, "ignored"),
        ok("{\"id\":\"req_1\",\"result\":{\"kind\":\"action\"}}\n")
    );
    assert_eq!(key().as_deref(), Some("efgh-5678"));
    std::fs::write(&file, "\n").expect("written");
    let empty_file = ["--mock", "output", "set-key", "yt", "--key-file", &path];
    assert_eq!(
        run_on(&engine, &empty_file),
        failed(2, &format!("error: the key file `{path}` is empty\n"))
    );
    let _ = std::fs::remove_dir_all(&dir);
    let missing = run_on(
        &engine,
        &["--mock", "output", "set-key", "yt", "--key-file", &path],
    );
    assert_eq!(missing.code, exit::USAGE);
    assert!(
        missing.err.contains("could not read the key file"),
        "{missing:?}"
    );

    // Review N1 on #166: oversized input is refused before it is buffered or sent.
    let huge = "k".repeat(5000);
    assert_eq!(
        run_on_with_input(&engine, &["--mock", "output", "set-key", "yt"], &huge),
        failed(
            2,
            "error: stdin holds more than 4096 bytes, which is not a stream key\n"
        )
    );
    assert_eq!(key().as_deref(), Some("efgh-5678"));

    // A key given as an argument is refused and not repeated.
    assert_eq!(
        run_on(
            &engine,
            &["--mock", "output", "set-key", "yt", "hunter2-key"]
        ),
        failed(
            2,
            "error: `output set-key` reads the key from stdin or `--key-file <path>`, \
             never from the command line\n"
        )
    );
    assert_eq!(
        run_on_with_input(&engine, &["--mock", "output", "set-key", "yt"], " \n"),
        failed(
            2,
            "error: no stream key on stdin: pipe it in, or pass `--key-file <path>`\n"
        )
    );
    // The engine's checks, which never repeat the key either.
    assert_eq!(
        run_on_with_input(&engine, &["--mock", "output", "set-key", "yt"], "two words"),
        failed(
            17,
            "error: invalid `key`: must not contain whitespace or control \
             characters (invalid_argument)\n"
        )
    );
    assert_eq!(
        run_on_with_input(&engine, &["--mock", "output", "set-key", "nope"], "k"),
        failed(15, "error: output `nope` does not exist (not_found)\n")
    );
    assert_eq!(key().as_deref(), Some("efgh-5678"));

    assert_eq!(
        run_on(&engine, &["--mock", "output", "clear-key", "yt"]),
        ok("output.clear_key accepted for yt (req_1)\n")
    );
    assert_eq!(key(), None);
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "output", "status", "yt"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":"#,
            r#"{"type":"output.status","output_id":"yt","state":"stopped","key_set":false,"encoder_sessions":0,"hardware_sessions":0,"cleartext":true}}}"#,
            "\n"
        ))
    );
}

/// #438: a key piped from Windows PowerShell 5.1, or saved by Notepad as "UTF-8 with
/// BOM", starts with U+FEFF. It is dropped with the surrounding whitespace, and a key
/// that still has a control or non-ASCII character is refused before connecting,
/// without being repeated. The asserts never print a stored key.
#[test]
fn stream_key_byte_order_mark_and_unusable_keys() {
    let engine = MockEngine::new();
    let yt = OutputId::new("yt");
    let create = ["--mock", "edit", "output.create", "yt", "rtmp://host/live2"];
    assert_eq!(run_on(&engine, &create), ok("applied: rev 1 (req_1)\n"));
    let stored = |expected: &str| {
        engine
            .stream_key(&yt)
            .is_some_and(|key| key.expose() == expected)
    };
    let set_key = ["--mock", "output", "set-key", "yt"];

    assert_eq!(
        run_on_with_input(&engine, &set_key, "\u{FEFF}bom-key-1\r\n"),
        ok("output.set_key accepted for yt (req_1)\n")
    );
    assert!(
        stored("bom-key-1"),
        "stdin: the stored key is not the bare key"
    );
    assert_eq!(
        run_on_with_input(&engine, &set_key, "\u{FEFF} \tbom-key-2 \n"),
        ok("output.set_key accepted for yt (req_1)\n")
    );
    assert!(
        stored("bom-key-2"),
        "stdin: the stored key is not the bare key"
    );

    let dir = std::env::temp_dir().join(format!("jstream-cli-bom-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("key");
    let path = file.to_str().expect("a UTF-8 temp path").to_owned();
    let from_file = ["--mock", "output", "set-key", "yt", "--key-file", &path];
    std::fs::write(&file, "\u{FEFF}bom-key-3\r\n").expect("written");
    assert_eq!(
        run_on(&engine, &from_file),
        ok("output.set_key accepted for yt (req_1)\n")
    );
    assert!(
        stored("bom-key-3"),
        "key file: the stored key is not the bare key"
    );

    for bad in ["sec\u{7}ret", "sec\tret", "s\u{e9}cret", "sec\u{FEFF}ret"] {
        std::fs::write(&file, bad).expect("written");
        assert_eq!(
            run_on(&engine, &from_file),
            failed(
                2,
                &format!(
                    "error: the key file `{path}` holds a stream key with a control or \
                     non-ASCII character, which no streaming service accepts (the key is \
                     not shown)\n"
                )
            )
        );
        assert_eq!(
            run_on_with_input(&engine, &set_key, bad),
            failed(
                2,
                "error: stdin holds a stream key with a control or non-ASCII character, \
                 which no streaming service accepts (the key is not shown)\n"
            )
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(stored("bom-key-3"), "a refused key replaced the stored one");
}

#[test]
fn program_scene_golden() {
    let engine = populated();
    assert_eq!(
        run_on(&engine, &["--mock", "studio", "get"]),
        ok("program: main\npreview: main\n")
    );
    let control = session(&engine);
    let events = control.events();
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "switch", "brb"]),
        ok("scene.switch accepted for brb (req_1)\n")
    );
    assert_eq!(
        run_on(&engine, &["--json", "--mock", "studio", "get"]),
        ok(concat!(
            r#"{"id":"req_1","result":{"kind":"query","result":{"type":"studio.get","#,
            r#""program_scene":"brb","preview_scene":"main","warm_scenes":3,"warm_gpu_mib":0,"#,
            r#""warm":[{"scene_id":"main","by":"preview","ready":true}],"#,
            r#""rendering":{"shadows":true,"ambient_occlusion":true,"volumetric_fog":true,"#,
            r#""floor_reflections":true,"reflection_probes":true,"max_probe_resolution":512,"#,
            r#""screen_space_reflections":false,"screen_space_steps":16,"model_resolution":0,"min_model_resolution":50,"model_antialiasing":4,"#,
            r#""model_max_mib":512,"model_max_triangles":2000000,"model_max_textures":64,"#,
            r#""model_max_texture_side":4096,"model_compress_textures":true,"model_post_antialiasing":"off","model_temporal_history":90,"compact_textures":true}}}}"#,
            "\n"
        ))
    );
    assert_eq!(engine.rev(), Rev(1), "a switch is not an edit");
    let mut out = Vec::new();
    stream_events(events, Some(1), false, &mut out).expect("one event");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "studio.changed program brb preview main transition cut 0ms by mock_4 (req_1)\n"
    );
    assert_eq!(
        run_on(&MockEngine::new(), &["--mock", "studio", "get"]),
        ok("program: none (no scenes)\npreview: none (no scenes)\n")
    );
}

/// `scene warm`, `scene cool` and `scene warm --wait`: the mock draws
/// nothing, so a warmed scene is ready at once; waiting on a scene that isn't warm (the
/// program scene, which warming changes nothing for) exits 6.
#[test]
fn warm_scenes_golden() {
    let engine = populated();
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "warm", "brb"]),
        ok("scene.warm accepted for brb (req_1)\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "studio", "get"]),
        ok("program: main\npreview: main\nwarm: brb (request, ready)\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "warm", "brb", "--wait"]),
        ok("brb is warm and ready\n")
    );
    assert_eq!(
        run_on(
            &engine,
            &["--json", "--mock", "scene", "warm", "brb", "--wait"]
        ),
        ok("{\"ready\":true,\"scene_id\":\"brb\"}\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "cool", "brb"]),
        ok("scene.cool accepted for brb (req_1)\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "studio", "get"]),
        ok("program: main\npreview: main\n")
    );
    assert_eq!(
        run_on(&engine, &["--mock", "scene", "warm", "main", "--wait"]),
        failed(
            exit::NOT_WARM,
            "error: main stopped being warm before it was ready (it went on program, was \
             cooled or deleted, or the warm scenes' GPU limit left it cold)\n"
        )
    );
}

#[test]
fn capture_targets_prints_each_target() {
    assert_eq!(
        run_on(&MockEngine::new(), &["--mock", "capture", "targets"]),
        ok("display mock:display (Mock display) 1920x1080, primary\n\
             window mock:window (Mock window) 1280x720\n\
             device mock:webcam (Mock webcam)\n\
             \x20 1920x1080 30 fps mjpeg\n\
             \x20 1280x720 60 fps nv12\n\
             \x20 brightness 128 (0 to 255, step 1, default 128)\n\
             \x20 exposure -6 (-11 to -2, step 1, default -6), auto\n")
    );
}

#[test]
fn font_list_prints_each_font() {
    assert_eq!(
        run_on(&MockEngine::new(), &["--mock", "font", "list"]),
        ok("Mock Sans Bold: /mock/fonts/MockSans-Bold.ttf\n\
             Mock Sans Regular: /mock/fonts/MockSans-Regular.ttf\n")
    );
}

#[test]
fn events_golden_unknown_skipped_and_an_ended_stream_is_disconnected() {
    let engine = populated();
    let control = session(&engine);
    let events = control.events();
    engine.emit(Event::Unknown);
    block_on(control.call(Call::Batch(Batch::single(Edit::SceneRename {
        scene_id: SceneId::new("main"),
        name: "Live".into(),
    }))))
    .expect("rename");
    engine.emit(Event::OutputStateChanged {
        output_id: OutputId::new("out_1"),
        state: OutputState::Reconnecting,
        recording_file: None,
        reason: None,
    });
    let mut out = Vec::new();
    stream_events(events, Some(2), false, &mut out).expect("two events");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "state.changed rev 2 by mock_2 (req_1)\n\
         output.state_changed out_1 reconnecting\n"
    );

    let events = control.events();
    engine.emit(Event::StateChanged {
        rev: Rev(9),
        client_id: ClientId::new("other"),
        request_id: None,
        cause: None,
    });
    drop(control); // the session goes away: the stream ends after what it buffered
    let mut out = Vec::new();
    let result = stream_events(events, None, true, &mut out);
    assert_eq!(
        String::from_utf8_lossy(&out),
        "{\"type\":\"state.changed\",\"rev\":9,\"client_id\":\"other\"}\n"
    );
    let error = result.expect_err("the stream ended");
    assert!(matches!(
        error,
        CliError::Control(ControlError::Disconnected { .. })
    ));
    assert_eq!(error.exit_code(), exit::DISCONNECTED);
}

#[test]
fn events_golden_dropped_notice() {
    let engine = populated();
    let control = session(&engine);
    let events = control.events();
    engine.emit(Event::EventsDropped { count: 1500 });
    let mut out = Vec::new();
    stream_events(events, Some(1), false, &mut out).expect("one event");
    assert_eq!(String::from_utf8_lossy(&out), "events.dropped 1500\n");

    let events = control.events();
    engine.emit(Event::StatsTick {
        seq: 2,
        drops: DropCounts {
            capture_frames: 1,
            audio_frames: 0,
            render_ticks: 0,
            encode_frames: 4,
            encode_blocks: 0,
            output_packets: 3,
        },
        load: None,
        chains: None,
        outputs: Vec::new(),
    });
    let mut out = Vec::new();
    stream_events(events, Some(1), false, &mut out).expect("one event");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "stats.tick seq 2 capture_frames 1 audio_frames 0 render_ticks 0 \
         encode_frames 4 encode_blocks 0 output_packets 3\n"
    );

    // The engine's load follows the drops, `cpu_ms` and `gpu_permille` only when the host
    // reads them.
    let events = control.events();
    engine.emit(Event::StatsTick {
        seq: 3,
        drops: DropCounts::default(),
        load: Some(EngineLoad {
            elapsed_ms: 2_000,
            program_frames: 60,
            cpu_ms: Some(40),
            cpus: 8,
            gpu_permille: Some(125),
        }),
        chains: None,
        outputs: Vec::new(),
    });
    let mut out = Vec::new();
    stream_events(events, Some(1), false, &mut out).expect("one event");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "stats.tick seq 3 capture_frames 0 audio_frames 0 render_ticks 0 \
         encode_frames 0 encode_blocks 0 output_packets 0 \
         elapsed_ms 2000 program_frames 60 cpus 8 cpu_ms 40 gpu_permille 125\n"
    );

    // Then each running output's stats (protocol 0.57).
    let events = control.events();
    engine.emit(Event::StatsTick {
        seq: 4,
        drops: DropCounts::default(),
        load: None,
        chains: None,
        outputs: vec![OutputStatsInfo {
            output_id: OutputId::new("yt"),
            uptime_ms: 61_000,
            bytes: 45_750_000,
            frames: 3_660,
            kbps: 6_000,
            dropped_frames: 3,
            dropped_packets: 1,
            health: OutputHealth::Fair,
        }],
    });
    let mut out = Vec::new();
    stream_events(events, Some(1), false, &mut out).expect("one event");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "stats.tick seq 4 capture_frames 0 audio_frames 0 render_ticks 0 \
         encode_frames 0 encode_blocks 0 output_packets 0 \
         output yt uptime_ms 61000 kbps 6000 bytes 45750000 frames 3660 \
         dropped_frames 3 dropped_packets 1 health fair\n"
    );

    let events = control.events();
    engine.emit(Event::LiveChanged {
        gesture_id: GestureId::new("drag"),
        client_id: ClientId::new("mock_1"),
        values: vec![Edit::ItemSetCrop {
            item_id: ItemId::new("cam"),
            scene_id: None,
            crop: Crop::NONE,
        }],
    });
    engine.emit(Event::LiveEnded {
        gesture_id: GestureId::new("drag"),
        client_id: ClientId::new("mock_1"),
        outcome: LiveOutcome::Committed,
        rev: Some(Rev(3)),
    });
    let mut out = Vec::new();
    stream_events(events, Some(2), false, &mut out).expect("two events");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "live.changed drag by mock_1: item.set_crop\n\
         live.ended drag by mock_1 committed rev 3\n"
    );

    let events = control.events();
    engine.emit(Event::EventsDropped { count: 3 });
    let mut out = Vec::new();
    stream_events(events, Some(1), true, &mut out).expect("one event");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "{\"type\":\"events.dropped\",\"count\":3}\n"
    );
}

#[test]
fn events_command_waits_for_events_from_another_thread() {
    let engine = populated();
    let done = Arc::new(AtomicBool::new(false));
    let emitter = {
        let (engine, done) = (engine.clone(), Arc::clone(&done));
        // Emits the same event until the CLI has printed two, so the output doesn't
        // depend on when the CLI subscribed.
        thread::spawn(move || {
            while !done.load(Ordering::SeqCst) {
                engine.emit(Event::OutputStateChanged {
                    output_id: OutputId::new("out_1"),
                    state: OutputState::Active,
                    recording_file: None,
                    reason: None,
                });
                thread::sleep(Duration::from_millis(5));
            }
        })
    };
    let outcome = run_on(&engine, &["--mock", "events", "--count", "2"]);
    done.store(true, Ordering::SeqCst);
    emitter.join().expect("emitter thread");
    assert_eq!(
        outcome,
        ok("output.state_changed out_1 active\noutput.state_changed out_1 active\n")
    );
}

#[test]
fn connection_and_usage_failures() {
    assert_eq!(
        run_with(&connect, &["scene", "list"]),
        failed(
            exit::USAGE,
            "error: no engine to talk to: pass `--url ws://127.0.0.1:<port>` (or `--mock`)\n"
        )
    );
    // Nothing listens at the address: disconnected (loopback only, R-TEST-004).
    let dir = std::env::temp_dir().join(format!("jstream-cli-refused-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let token = dir.join("token");
    std::fs::write(&token, "t0ken").expect("written");
    let token = token.to_str().expect("a UTF-8 temp path");
    let addr = std::net::TcpListener::bind("127.0.0.1:0")
        .and_then(|listener| listener.local_addr())
        .expect("a loopback port");
    let url = format!("ws://{addr}");
    let refused = run_with(
        &connect,
        &["--json", "--url", &url, "--token-file", token, "hello"],
    );
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(refused.code, exit::DISCONNECTED);
    assert!(refused.out.is_empty());
    assert!(
        refused.err.starts_with(
            "{\"error\":{\"code\":\"disconnected\",\"message\":\"no connection to the \
             engine: could not connect to the engine: "
        ),
        "{}",
        refused.err
    );
    assert_eq!(
        run_with(&connect, &["--json", "scene"]),
        failed(
            exit::USAGE,
            "{\"error\":{\"code\":\"usage\",\"message\":\"wrong arguments for `scene`; \
             try `jstream-cli help`\"}}\n"
        )
    );
    assert_eq!(
        run_with(&connect, &["scene"]),
        failed(
            exit::USAGE,
            "error: wrong arguments for `scene`; try `jstream-cli help`\n"
        )
    );
    // Regression (review round 1, B1): `--json` after `--mock-output <id>` counts, for
    // usage errors too.
    assert_eq!(
        run_with(
            &connect,
            &["--mock", "--mock-output", "o", "--json", "scene"]
        ),
        failed(
            exit::USAGE,
            "{\"error\":{\"code\":\"usage\",\"message\":\"wrong arguments for `scene`; \
             try `jstream-cli help`\"}}\n"
        )
    );
    assert_eq!(CLIENT_NAME, "jstream-cli");
}

#[test]
fn json_after_mock_output_reports_engine_errors_as_json() {
    // Regression (review round 1, B1).
    let engine = populated();
    assert_eq!(
        run_on(
            &engine,
            &[
                "--mock",
                "--mock-output",
                "out_1",
                "--json",
                "output",
                "stop",
                "out_1"
            ]
        ),
        failed(
            18,
            "{\"error\":{\"code\":\"action_failed\",\"message\":\"action failed: output \
             `out_1` is not running\",\"reason\":\"output `out_1` is not running\"}}\n"
        )
    );
}

/// With the `mock` feature, the real connector's mock knows the outputs it was given.
#[cfg(feature = "mock")]
#[test]
fn mock_connection_with_the_feature() {
    assert_eq!(
        run_with(
            &connect,
            &["--mock", "--mock-output", "o", "output", "status", "o"]
        ),
        ok("o: stopped, stream key not set\n")
    );
}

/// Without the `mock` feature, `--mock` is a usage error that says how to get it.
#[cfg(not(feature = "mock"))]
#[test]
fn mock_connection_without_the_feature() {
    assert_eq!(
        run_with(&connect, &["--mock", "scene", "list"]),
        failed(
            exit::USAGE,
            "error: `--mock` needs a build with the `mock` feature \
             (`cargo build -p jstream-cli --features mock`)\n"
        )
    );
}

#[test]
fn a_remote_connection_needs_an_address_and_a_token() {
    let usage = |result: Result<Box<dyn Control>, CliError>| match result {
        Err(CliError::Usage(message)) => message,
        Err(other) => panic!("expected a usage error, got {other}"),
        Ok(_) => panic!("expected a usage error, got a session"),
    };
    let no_url = usage(connect(&Connection::Remote {
        url: None,
        token_file: None,
    }));
    assert!(no_url.contains("--url"), "{no_url}");
    let missing = usage(connect(&Connection::Remote {
        url: Some("ws://127.0.0.1:1".into()),
        token_file: Some("/nonexistent/jstream-token".into()),
    }));
    assert!(
        missing.contains("could not read the token file"),
        "{missing}"
    );
    let none = read_token(None).err().map(|e| e.to_string());
    assert!(none.is_some_and(|m| m.contains("JSTREAM_TOKEN_FILE")));
}

#[test]
fn the_token_file_is_read_without_surrounding_whitespace() {
    let dir = std::env::temp_dir().join(format!("jstream-cli-token-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let file = dir.join("token");
    let path = file.to_str().expect("a UTF-8 temp path").to_owned();
    std::fs::write(&file, "  s3cret\n").expect("written");
    assert_eq!(
        read_token(Some(path.clone())).ok().as_deref(),
        Some("s3cret")
    );
    std::fs::write(&file, "\n").expect("written");
    let empty = read_token(Some(path)).err().map(|e| e.to_string());
    assert!(empty.is_some_and(|m| m.contains("is empty")));
    let _ = std::fs::remove_dir_all(&dir);
}

/// MCP requests for the handshake-based revision, one per line, as a client writes them.
fn mcp_input(requests: &[Value]) -> String {
    requests.iter().map(|r| format!("{r}\n")).collect()
}

fn mcp_initialize(id: u64) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "test-agent", "version": "1"}
        }
    })
}

fn mcp_call(id: u64, tool: &str, arguments: Value) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "tools/call",
        "params": {"name": tool, "arguments": arguments}
    })
}

/// Every line of `out` as JSON: stdout carries nothing but MCP messages.
fn mcp_replies(out: &str) -> Vec<Value> {
    out.lines()
        .map(|line| serde_json::from_str(line).expect("every stdout line is JSON-RPC"))
        .collect()
}

#[test]
fn mcp_serves_initialize_list_and_call_over_one_session() {
    let engine = MockEngine::new();
    let sessions = AtomicUsize::new(0);
    let connector = |_: &Connection| -> Result<Box<dyn Control>, CliError> {
        sessions.fetch_add(1, Ordering::SeqCst);
        Ok(Box::new(engine.connect()))
    };
    let input = mcp_input(&[
        mcp_initialize(1),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
        mcp_call(
            3,
            "scene",
            json!({"op": {"type": "scene.create", "scene_id": "main", "name": "Main"}}),
        ),
        mcp_call(4, "scene", json!({"op": {"type": "scene.list"}})),
    ]);
    let outcome = run_with_input(&connector, &["mcp"], &input);
    assert_eq!((outcome.code, outcome.err.as_str()), (exit::OK, ""));
    let replies = mcp_replies(&outcome.out);
    let ids: Vec<&Value> = replies.iter().map(|r| &r["id"]).collect();
    assert_eq!(ids, [1, 2, 3, 4], "the notification gets no reply");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "jstream-mcp");
    let tools: Vec<&str> = replies[1]["result"]["tools"]
        .as_array()
        .expect("a tool list")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for tool in ["scene", "batch", "describe_api"] {
        assert!(tools.contains(&tool), "{tool} in {tools:?}");
    }
    let created = &replies[2]["result"];
    assert_eq!(created["isError"], false, "{created}");
    assert_eq!(created["structuredContent"]["result"]["rev"], 1);
    let listed = &replies[3]["result"]["structuredContent"]["result"]["result"];
    assert_eq!(listed["scenes"][0]["scene_id"], "main", "{listed}");
    // One session for the whole run, and the edit reached the engine.
    assert_eq!(sessions.load(Ordering::SeqCst), 1);
    assert_eq!(engine.rev(), Rev(1));
}

/// The proxy is one client for the whole run, so an agent can undo and redo its own
/// edits through the `history` tool. A one-shot command can't: each run is a new
/// client with an empty history.
#[test]
fn mcp_undoes_and_redoes_within_its_session() {
    let engine = MockEngine::new();
    let connector =
        |_: &Connection| -> Result<Box<dyn Control>, CliError> { Ok(Box::new(engine.connect())) };
    let input = mcp_input(&[
        mcp_initialize(1),
        mcp_call(
            2,
            "scene",
            json!({"op": {"type": "scene.create", "scene_id": "main", "name": "Main"}}),
        ),
        mcp_call(3, "history", json!({"op": {"type": "history.undo"}})),
        mcp_call(4, "scene", json!({"op": {"type": "scene.list"}})),
        mcp_call(
            5,
            "history",
            json!({"op": {"type": "history.redo"}, "expected_rev": 2}),
        ),
        mcp_call(6, "history", json!({"op": {"type": "history.redo"}})),
    ]);
    let outcome = run_with_input(&connector, &["mcp"], &input);
    assert_eq!((outcome.code, outcome.err.as_str()), (exit::OK, ""));
    let replies = mcp_replies(&outcome.out);
    let result = |n: usize| &replies[n]["result"]["structuredContent"]["result"];
    assert_eq!(
        result(2),
        &json!({"kind": "history", "rev": 2, "step_rev": 1, "undo_depth": 0, "redo_depth": 1})
    );
    assert_eq!(result(3)["result"]["scenes"], json!([]));
    assert_eq!(
        result(4),
        &json!({"kind": "history", "rev": 3, "step_rev": 1, "undo_depth": 1, "redo_depth": 0})
    );
    let empty = &replies[5]["result"];
    assert_eq!(empty["isError"], true, "{empty}");
    assert!(empty.to_string().contains("history_empty"), "{empty}");
    assert_eq!(engine.rev(), Rev(3));
}

#[test]
fn mcp_connection_failures_exit_before_serving() {
    let input = mcp_input(&[mcp_initialize(1)]);
    assert_eq!(
        run_with_input(&refuse, &["mcp"], &input),
        failed(
            exit::DISCONNECTED,
            "error: no connection to the engine: refused\n"
        )
    );
    assert_eq!(
        run_with_input(&connect, &["mcp"], &input),
        failed(
            exit::USAGE,
            "error: no engine to talk to: pass `--url ws://127.0.0.1:<port>` (or `--mock`)\n"
        )
    );
    assert_eq!(
        run_with_input(&refuse, &["--json", "mcp"], &input),
        failed(
            exit::DISCONNECTED,
            "{\"error\":{\"code\":\"disconnected\",\"message\":\"no connection to the \
             engine: refused\"}}\n"
        )
    );
}

/// A session whose engine has gone away: every call fails with `Disconnected`.
struct Lost;

fn lost<T: Send + 'static>() -> BoxFuture<'static, Result<T, ControlError>> {
    Box::pin(std::future::ready(Err(ControlError::Disconnected {
        reason: "socket closed".into(),
    })))
}

impl Control for Lost {
    fn hello(&self, _: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
        lost()
    }

    fn call(&self, _: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
        lost()
    }

    fn events(&self) -> EventStream {
        // Never read: `jstream-mcp` doesn't subscribe to events.
        MockEngine::new().connect().events()
    }
}

/// Input that yields one request line, then fails.
struct BrokenInput<'a>(&'a [u8]);

impl std::io::Read for BrokenInput<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = std::io::Read::read(&mut self.0, buf)?;
        if n == 0 {
            return Err(std::io::Error::other("stdin broke"));
        }
        Ok(n)
    }
}

impl std::io::BufRead for BrokenInput<'_> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.0.is_empty() {
            return Err(std::io::Error::other("stdin broke"));
        }
        Ok(self.0)
    }

    fn consume(&mut self, amount: usize) {
        self.0 = &self.0[amount..];
    }
}

/// #48: a failed stdin read is reported as a read failure, not as unwritable output.
#[test]
fn mcp_reports_a_failed_read_as_such() {
    let engine = MockEngine::new();
    let connector =
        |_: &Connection| -> Result<Box<dyn Control>, CliError> { Ok(Box::new(engine.connect())) };
    let line = format!("{}\n", mcp_initialize(1));
    for (json, expected) in [
        (false, "error: could not read the input: stdin broke\n"),
        (
            true,
            "{\"error\":{\"code\":\"io\",\"message\":\"could not read the input: stdin \
             broke\"}}\n",
        ),
    ] {
        let args: &[&str] = if json { &["--json", "mcp"] } else { &["mcp"] };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(
            &strings(args),
            &connector,
            &mut BrokenInput(line.as_bytes()),
            &mut out,
            &mut err,
        );
        assert_eq!(code, exit::IO);
        assert_eq!(String::from_utf8_lossy(&err), expected);
        // The request before the failure was still answered.
        let replies = mcp_replies(&String::from_utf8_lossy(&out));
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["id"], 1);
    }
}

#[test]
fn mcp_keeps_serving_after_the_engine_is_lost() {
    let connector = |_: &Connection| -> Result<Box<dyn Control>, CliError> { Ok(Box::new(Lost)) };
    let list = json!({"op": {"type": "scene.list"}});
    let input = mcp_input(&[
        mcp_initialize(1),
        mcp_call(2, "scene", list.clone()),
        mcp_call(3, "scene", list),
        mcp_call(4, "describe_api", json!({})),
    ]);
    let outcome = run_with_input(&connector, &["mcp"], &input);
    // Lost calls are tool errors, not a reason to stop: the proxy serves until stdin ends.
    assert_eq!((outcome.code, outcome.err.as_str()), (exit::OK, ""));
    let replies = mcp_replies(&outcome.out);
    assert_eq!(replies.len(), 4);
    for reply in &replies[1..3] {
        let result = &reply["result"];
        assert_eq!(result["isError"], true, "{result}");
        assert_eq!(result["structuredContent"]["error"]["code"], "disconnected");
    }
    assert_eq!(replies[3]["result"]["isError"], false);
}

/// With the `mock` feature, `--mock mcp` serves over the real connector's mock.
#[cfg(feature = "mock")]
#[test]
fn mcp_over_the_mock_connection() {
    let input = mcp_input(&[
        mcp_initialize(1),
        mcp_call(
            2,
            "output",
            json!({"op": {"type": "output.status", "output_id": "o"}}),
        ),
    ]);
    let outcome = run_with_input(&connect, &["--mock", "--mock-output", "o", "mcp"], &input);
    assert_eq!((outcome.code, outcome.err.as_str()), (exit::OK, ""));
    let replies = mcp_replies(&outcome.out);
    assert_eq!(
        replies[1]["result"]["structuredContent"]["result"]["result"]["state"],
        "stopped"
    );
}

/// A session that answers the pairing calls as `jstream-server` does, over the mock.
struct Pairing(MockControl);

impl Control for Pairing {
    fn hello(&self, hello: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
        self.0.hello(hello)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
        use jstream_control::protocol::{
            Action, ActionResult, CallResult, DeviceId, DeviceInfo, NetworkAccess, Query,
            QueryResult, RequestId, SecretString,
        };
        let result = match call {
            Call::Action {
                action: Action::PairingStart,
            } => CallResult::Action {
                result: Some(ActionResult::PairingStart {
                    code: SecretString::new("7K3M-9QXA"),
                    expires_in_secs: 120,
                    network: Some(NetworkAccess {
                        urls: vec!["https://studio.local:4456/".into()],
                        fingerprint: "AB:CD".into(),
                    }),
                }),
            },
            Call::Query {
                query: Query::DeviceList,
            } => CallResult::Query {
                result: QueryResult::DeviceList {
                    devices: vec![DeviceInfo {
                        device_id: DeviceId::new("dev_1"),
                        name: "Tablet".into(),
                        paired_at: 1_790_000_000,
                        last_used_at: 1_790_003_600,
                    }],
                },
            },
            other => return self.0.call(other),
        };
        Box::pin(async move {
            Ok(Response {
                id: RequestId::new("server_1"),
                result,
            })
        })
    }

    fn events(&self) -> EventStream {
        self.0.events()
    }
}

#[test]
fn pairing_golden() {
    let engine = MockEngine::new();
    let connector = |_: &Connection| -> Result<Box<dyn Control>, CliError> {
        Ok(Box::new(Pairing(engine.connect())))
    };
    assert_eq!(
        run_with(&connector, &["pair"]),
        ok(concat!(
            "pairing code: 7K3M-9QXA\n",
            "enter it on the device within 120 s; it works once\n",
            "open on the device: https://studio.local:4456/pair\n",
            "certificate fingerprint: AB:CD\n",
            "continue past the certificate warning only if the fingerprint matches\n",
        ))
    );
    let json = run_with(&connector, &["--json", "pair"]);
    assert_eq!(json.code, exit::OK);
    let value: Value = serde_json::from_str(json.out.trim()).expect("one JSON line");
    assert_eq!(value["result"]["result"]["code"], "7K3M-9QXA");
    let listed = run_with(&connector, &["device", "list"]);
    assert_eq!(listed.code, exit::OK, "{}", listed.err);
    assert!(
        listed.out.starts_with("ID     NAME    PAIRED (UNIX S)")
            && listed.out.contains("dev_1  Tablet  1790000000"),
        "{}",
        listed.out
    );
}

/// The placement of `item` in `scene`, from `state.get --json`.
fn placement(engine: &MockEngine, scene: usize, item: usize) -> (Value, Value) {
    let json = run_on(engine, &["--json", "--mock", "state", "get"]);
    let value: Value = serde_json::from_str(json.out.trim()).expect("json");
    let item = &value["result"]["result"]["scenes"][scene]["items"][item];
    (item["geometry"].clone(), item["transform"].clone())
}

fn covering(width: f64, height: f64) -> Value {
    json!({
        "center": {"x": width / 2.0, "y": height / 2.0},
        "size": {"width": width, "height": height},
        "fit_mode": "fit",
        "rotation_deg": 0.0,
        "tilt_deg": 0.0,
        "turn_deg": 0.0,
        "depth_px": 0.0
    })
}

/// An `item.add` of a capture source with no placement covers the canvas with `fit`, so
/// a 4K display on a 720p canvas shows whole rather than its top-left corner. The canvas
/// is the batch's own `canvas.set_size` when it has one.
#[test]
fn a_new_capture_item_fits_the_canvas() {
    let engine = MockEngine::new();
    let line = [
        "--mock",
        "edit",
        "canvas.set_size",
        "1280",
        "720",
        "scene.create",
        "main",
        "Main",
        "source.create",
        "screen",
        "Screen",
        "builtin:display",
        "item.add",
        "main",
        "screen_1",
        "screen",
    ];
    assert_eq!(run_on(&engine, &line), ok("applied: rev 1 (req_1)\n"));
    let (geometry, _) = placement(&engine, 0, 0);
    assert_eq!(geometry, covering(1280.0, 720.0));
}

/// A capture source that already exists is found through `state.get`, which also gives
/// the canvas; a source of another kind keeps the legacy placement.
#[test]
fn an_existing_capture_source_fits_and_others_stay_legacy() {
    let engine = populated();
    assert_eq!(
        run_on(
            &engine,
            &[
                "--mock",
                "edit",
                "source.create",
                "logo",
                "Logo",
                "builtin:image",
                "item.add",
                "brb",
                "logo_1",
                "logo",
                "item.add",
                "brb",
                "cam_3",
                "cam",
            ],
        ),
        ok("applied: rev 2 (req_2)\n")
    );
    let (geometry, transform) = placement(&engine, 1, 0);
    assert_eq!(geometry, Value::Null);
    assert_ne!(transform, Value::Null);
    let (geometry, _) = placement(&engine, 1, 1);
    assert_eq!(geometry, covering(1920.0, 1080.0));
}

/// `state.get` is read only when an `item.add` needs it, and at most once.
#[test]
fn fitting_reads_the_state_only_when_needed() {
    let add = |item: &str, source: &str| Edit::ItemAdd {
        scene_id: SceneId::new("main"),
        item_id: ItemId::new(item),
        source_id: SourceId::new(source),
        transform: None,
        geometry: None,
        opacity: None,
        blend: None,
    };
    let screen = Edit::SourceCreate {
        source_id: SourceId::new("screen"),
        name: "Screen".into(),
        kind: SourceKind::Builtin {
            kind: "display".into(),
        },
        settings: Default::default(),
        duplicated_from: None,
    };
    let canvas = Edit::CanvasSetSize {
        width: 640,
        height: 360,
    };
    let batch = |edits: Vec<Edit>| Batch {
        edits,
        expected_rev: None,
        idempotency_key: None,
        ends_gesture: None,
    };
    let unread = || -> Result<(Canvas, Vec<SourceInfo>), CliError> { panic!("read the state") };

    let mut known = batch(vec![canvas.clone(), screen.clone(), add("a", "screen")]);
    fit_captures(&mut known, unread).expect("fits");
    let Edit::ItemAdd { geometry, .. } = &known.edits[2] else {
        panic!("item.add");
    };
    assert_eq!(
        *geometry,
        Some(ItemGeometry::covering_canvas(640, 360).expect("canvas"))
    );

    let reads = AtomicUsize::new(0);
    let mut unknown = batch(vec![add("a", "cam"), add("b", "cam"), add("c", "gone")]);
    fit_captures(&mut unknown, || {
        reads.fetch_add(1, Ordering::SeqCst);
        Ok((
            Canvas {
                width: 100,
                height: 50,
            },
            vec![SourceInfo {
                source_id: SourceId::new("cam"),
                name: "Camera".into(),
                kind: SourceKind::Builtin {
                    kind: "webcam".into(),
                },
                settings: Default::default(),
                duplicated_from: None,
                audio: None,
                filters: Default::default(),
                meta: Default::default(),
            }],
        ))
    })
    .expect("fits");
    assert_eq!(reads.load(Ordering::SeqCst), 1);
    let fitted = Some(ItemGeometry::covering_canvas(100, 50).expect("canvas"));
    let geometries: Vec<_> = unknown
        .edits
        .iter()
        .map(|edit| match edit {
            Edit::ItemAdd { geometry, .. } => *geometry,
            _ => None,
        })
        .collect();
    assert_eq!(geometries, vec![fitted, fitted, None]);

    // A placement the user sent is kept.
    let mut placed = batch(vec![
        canvas,
        screen,
        Edit::ItemAdd {
            scene_id: SceneId::new("main"),
            item_id: ItemId::new("a"),
            source_id: SourceId::new("screen"),
            transform: Some(ItemTransform::IDENTITY),
            geometry: None,
            opacity: None,
            blend: None,
        },
    ]);
    let before = placed.clone();
    fit_captures(&mut placed, unread).expect("fits");
    assert_eq!(placed, before);
}

/// `source sizes` prints why a source failed to load, under its line.
#[test]
fn source_sizes_prints_a_failed_load() {
    use jstream_control::protocol::{PixelSize, QueryResult, SourceSize};
    let size = |id: &str, size, error: Option<&str>, warning: Option<&str>| SourceSize {
        source_id: SourceId::new(id),
        size,
        depth: None,
        duration_ms: None,
        objects: Vec::new(),
        textures: Vec::new(),
        error: error.map(str::to_owned),
        warning: warning.map(str::to_owned),
    };
    let result = QueryResult::SourceSizes {
        sources: vec![
            size(
                "cam",
                Some(PixelSize {
                    width: 1280,
                    height: 720,
                }),
                None,
                None,
            ),
            size(
                "ship",
                None,
                Some("asset `ship.glb` is not a model JStream can draw: it is an FBX file"),
                None,
            ),
            size(
                "tri",
                Some(PixelSize {
                    width: 512,
                    height: 256,
                }),
                None,
                Some("The file's cameras are not drawn: JStream doesn't read them."),
            ),
        ],
    };
    let mut out = Vec::new();
    super::write_query(&mut out, &result).expect("written");
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "cam 1280x720\n\
         ship no size\n  \
         FAILED: asset `ship.glb` is not a model JStream can draw: it is an FBX file\n\
         tri 512x256\n  \
         warning: The file's cameras are not drawn: JStream doesn't read them.\n"
    );
}

/// `output status` prints the file a running recording writes and the engine's own
/// recordings folder (protocol 0.201, #1855), each on a line of its own.
#[test]
fn output_status_names_the_recording_file_and_folder() {
    use jstream_control::protocol::{OutputId, OutputState, QueryResult};
    let result = QueryResult::OutputStatus {
        output_id: OutputId::new("rec"),
        state: OutputState::Active,
        key_set: false,
        key_unencrypted_file: None,
        encoder: None,
        encoder_sessions: 0,
        hardware_sessions: 0,
        cleartext: false,
        recording_file: Some("/home/me/Videos/JStream/JStream_2026-11-28_10-17-30.mp4".into()),
        recordings_folder: Some("/home/me/Videos/JStream".into()),
        reason: None,
    };
    let mut out = Vec::new();
    super::write_query(&mut out, &result).expect("writes");
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "rec: active, stream key not set\n  recording to \
         /home/me/Videos/JStream/JStream_2026-11-28_10-17-30.mp4\n  engine's recordings \
         folder: /home/me/Videos/JStream\n"
    );
}

/// `output status` warns, on a line of its own, while the stream key sits unencrypted in
/// a file (0.228, #2075), naming it quoted.
#[test]
fn output_status_warns_of_an_unencrypted_key_file() {
    use jstream_control::protocol::{OutputId, OutputState, QueryResult};
    let result = QueryResult::OutputStatus {
        output_id: OutputId::new("yt"),
        state: OutputState::Stopped,
        key_set: true,
        key_unencrypted_file: Some("/home/me/.config/jstream/secrets".into()),
        encoder: None,
        encoder_sessions: 0,
        hardware_sessions: 0,
        cleartext: false,
        recording_file: None,
        recordings_folder: None,
        reason: None,
    };
    let mut out = Vec::new();
    super::write_query(&mut out, &result).expect("writes");
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "yt: stopped, stream key set\n  warning: the stream key is stored unencrypted in \
         \"/home/me/.config/jstream/secrets\"; start a keyring (GNOME Keyring, KWallet) and \
         JStream moves it there\n"
    );
}

/// `output status` and the events line say why a failed output failed (0.217, #1939),
/// quoted so a device's or server's text can't write control characters to the terminal.
#[test]
fn a_failed_output_says_why() {
    use jstream_control::protocol::{OutputId, OutputState, QueryResult};
    let result = QueryResult::OutputStatus {
        output_id: OutputId::new("tv"),
        state: OutputState::Failed,
        key_set: false,
        key_unencrypted_file: None,
        encoder: None,
        encoder_sessions: 0,
        hardware_sessions: 0,
        cleartext: false,
        recording_file: None,
        recordings_folder: None,
        reason: Some("the device closed the cast".into()),
    };
    let mut out = Vec::new();
    super::write_query(&mut out, &result).expect("writes");
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "tv: failed, stream key not set\n  failed: \"the device closed the cast\"\n"
    );

    let engine = populated();
    let control = session(&engine);
    let events = control.events();
    engine.emit(Event::OutputStateChanged {
        output_id: OutputId::new("out_1"),
        state: OutputState::Failed,
        recording_file: None,
        reason: Some("publishing: server said \u{1b}[2J".into()),
    });
    let mut out = Vec::new();
    stream_events(events, Some(1), false, &mut out).expect("one event");
    assert_eq!(
        String::from_utf8_lossy(&out),
        "output.state_changed out_1 failed \"publishing: server said \\u{1b}[2J\"\n"
    );
}

/// `filter assets` prints each file a video filter reads and why one failed, under it.
#[test]
fn filter_assets_prints_a_failed_file() {
    use jstream_control::protocol::{AssetLoad, AssetRoot, FilterAsset, QueryResult};
    let asset = |path: &str, state, error: Option<&str>| FilterAsset {
        root: AssetRoot::Collection,
        path: path.into(),
        state,
        error: error.map(str::to_owned),
    };
    let result = QueryResult::FilterAssets {
        assets: vec![
            asset("luts/teal.cube", AssetLoad::Loaded, None),
            asset(
                "masks/v.psd",
                AssetLoad::Failed,
                Some("asset `masks/v.psd` could not be decoded as an image"),
            ),
        ],
    };
    let mut out = Vec::new();
    super::write_query(&mut out, &result).expect("written");
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "luts/teal.cube loaded\nmasks/v.psd FAILED\n  asset `masks/v.psd` could not be decoded as an image\n"
    );
    let mut out = Vec::new();
    super::write_query(&mut out, &QueryResult::FilterAssets { assets: Vec::new() })
        .expect("written");
    assert_eq!(
        String::from_utf8(out).expect("utf-8"),
        "no filter reads a file\n"
    );
}
