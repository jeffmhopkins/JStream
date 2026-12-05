//! Round trips through [`Server`] against the in-memory `MockEngine`: the handshake-based
//! and stateless eras, the tool list snapshot, error mapping, malformed messages and the
//! `events` tool.

use crate::server::Server;
use crate::stdio::block_on;
use crate::{LEGACY_VERSIONS, MODERN_VERSION, serve_stdio};
use jstream_control::{BoxFuture, Control, ControlError, EventStream, MockControl, MockEngine};
use jstream_protocol::{
    Action, ActionResult, Call, CallResult, ClientId, DropCounts, Event, FrameSheet, Hello,
    OutputId, Query, QueryResult, RequestId, Response, Rev, SheetFrame, Welcome, json_schema,
};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// A mock session that records every `hello` and can be made to lose its connection:
/// for calls only (`lost`), or for good, as `WsControl` does once its socket closes
/// (`closed`: `hello` fails too). With `events_ended`, its event subscriptions have
/// already ended, as they have once a socket closed. With `silent`, `hello` is never
/// answered, as by an engine that accepted the connection and then hangs.
struct Recording {
    inner: MockControl,
    engine: MockEngine,
    hellos: Mutex<Vec<Hello>>,
    lost: AtomicBool,
    closed: AtomicBool,
    events_ended: AtomicBool,
    silent: AtomicBool,
}

fn socket_closed<T>() -> BoxFuture<'static, Result<T, ControlError>>
where
    T: Send + 'static,
{
    Box::pin(std::future::ready(Err(ControlError::Disconnected {
        reason: "socket closed".into(),
    })))
}

impl Control for Recording {
    fn hello(&self, hello: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
        self.hellos
            .lock()
            .expect("not poisoned")
            .push(hello.clone());
        if self.closed.load(Ordering::Relaxed) {
            return socket_closed();
        }
        if self.silent.load(Ordering::Relaxed) {
            return Box::pin(std::future::pending());
        }
        self.inner.hello(hello)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
        if self.lost.load(Ordering::Relaxed) || self.closed.load(Ordering::Relaxed) {
            return socket_closed();
        }
        self.inner.call(call)
    }

    fn events(&self) -> EventStream {
        if self.events_ended.load(Ordering::Relaxed) {
            // A mock stream ends when its session is dropped.
            let session = self.engine.connect();
            return session.events();
        }
        self.inner.events()
    }
}

struct Fixture {
    engine: MockEngine,
    control: Arc<Recording>,
    server: Server,
}

fn fixture() -> Fixture {
    let engine = MockEngine::new().with_output(OutputId::new("out_rec"));
    let control = Arc::new(Recording {
        inner: engine.connect(),
        engine: engine.clone(),
        hellos: Mutex::new(Vec::new()),
        lost: AtomicBool::new(false),
        closed: AtomicBool::new(false),
        events_ended: AtomicBool::new(false),
        silent: AtomicBool::new(false),
    });
    let server = Server::new(Arc::clone(&control) as Arc<dyn Control>);
    Fixture {
        engine,
        control,
        server,
    }
}

impl Fixture {
    /// Sends one message, returns the parsed reply.
    fn send(&self, message: &Value) -> Option<Value> {
        self.send_text(&message.to_string())
    }

    fn send_text(&self, text: &str) -> Option<Value> {
        block_on(self.server.handle(text)).map(|reply| {
            assert!(!reply.contains('\n'), "a reply must be one line: {reply}");
            serde_json::from_str(&reply).expect("replies are JSON")
        })
    }

    /// A request on the handshake-based revision; returns its `result`.
    fn legacy(&self, id: u64, method: &str, params: Value) -> Value {
        let reply = self
            .send(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .expect("requests are answered");
        assert_eq!(reply["id"], id);
        assert!(reply.get("error").is_none(), "{method} failed: {reply}");
        reply["result"].clone()
    }

    fn initialize(&self) -> Value {
        self.legacy(
            0,
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "agent-x", "version": "1.0"}
            }),
        )
    }

    /// A `tools/call` on the handshake-based revision; returns its `CallToolResult`.
    fn call_tool(&self, name: &str, arguments: Value) -> Value {
        self.legacy(
            9,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        )
    }

    /// A stateless (2026-07-28) request; returns the whole reply.
    fn modern(&self, method: &str, mut params: Value) -> Value {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": MODERN_VERSION,
            "io.modelcontextprotocol/clientInfo": {"name": "modern-agent", "version": "2.0"},
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        self.send(&json!({"jsonrpc": "2.0", "id": "m1", "method": method, "params": params}))
            .expect("requests are answered")
    }

    fn hello_names(&self) -> Vec<String> {
        let hellos = self.control.hellos.lock().expect("not poisoned");
        hellos.iter().map(|h| h.client_name.clone()).collect()
    }
}

/// The structured result of a tool call that succeeded.
fn ok(result: &Value) -> &Value {
    assert_eq!(result["isError"], false, "{result}");
    // The JSON is the last block: an image or a warning may come first.
    let blocks = result["content"].as_array().expect("content blocks");
    let text = blocks
        .last()
        .and_then(|block| block["text"].as_str())
        .expect("a text block");
    let parsed: Value = serde_json::from_str(text).expect("the text is the JSON");
    assert_eq!(parsed, result["structuredContent"]);
    &result["structuredContent"]
}

/// The error object of a tool call that failed.
fn tool_error(result: &Value) -> &Value {
    assert_eq!(result["isError"], true, "{result}");
    assert_eq!(result["content"][0]["type"], "text");
    &result["structuredContent"]["error"]
}

fn rpc_error(reply: &Value) -> (i64, String) {
    assert!(reply.get("result").is_none(), "{reply}");
    (
        reply["error"]["code"].as_i64().expect("an integer code"),
        reply["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
    )
}

#[test]
fn handshake_list_and_call_round_trip() {
    let f = fixture();
    assert_eq!(f.legacy(1, "ping", json!({})), json!({}));
    // Nothing is sent to the engine before the client introduces itself.
    assert!(f.hello_names().is_empty());
    let init = f.initialize();
    assert_eq!(init["protocolVersion"], "2025-11-25");
    assert_eq!(init["capabilities"], json!({"tools": {}}));
    assert_eq!(init["serverInfo"]["name"], "jstream-mcp");
    // The crate stays at 0.0.0; serverInfo carries the app's release version.
    assert_eq!(init["serverInfo"]["version"], env!("JSTREAM_VERSION"));
    assert_ne!(init["serverInfo"]["version"], "0.0.0");
    assert!(
        init["instructions"]
            .as_str()
            .is_some_and(|s| s.contains("`scene`"))
    );
    let initialized = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    assert_eq!(f.send(&initialized), None);
    assert_eq!(f.legacy(1, "ping", json!({})), json!({}));
    // `initialize` opened the engine session, under the MCP client's name, so a server
    // that times out a silent connection doesn't close it while the agent is idle.
    assert_eq!(f.hello_names(), ["agent-x"]);

    let list = f.legacy(2, "tools/list", json!({}));
    let names: Vec<&str> = list["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(
        names,
        [
            "activity",
            "audio",
            "batch",
            "binding",
            "bus",
            "canvas",
            "capture",
            "cast",
            "channel",
            "clock",
            "collection",
            "data",
            "delete",
            "describe_api",
            "device",
            "encoder",
            "events",
            "filter",
            "folder",
            "font",
            "history",
            "hotkey",
            "item",
            "jtunnel",
            "kind",
            "label",
            "live",
            "midi",
            "output",
            "overlay",
            "pack",
            "pairing",
            "pilot",
            "preview",
            "profile",
            "ptz",
            "quality",
            "scene",
            "send",
            "show",
            "source",
            "state",
            "studio",
            "timeline",
            "transition",
            "ui_settings",
            "values",
            "video",
            "video_mix"
        ]
    );
    assert!(list.get("ttlMs").is_none() && list.get("resultType").is_none());

    let created = f.call_tool(
        "scene",
        json!({"op": {"type": "scene.create", "scene_id": "scn_1", "name": "Main"}}),
    );
    assert_eq!(
        ok(&created),
        &json!({"id": "req_1", "result": {"kind": "batch", "rev": 1}, "client_id": "mock_1"})
    );
    assert_eq!(f.engine.rev().0, 1);
    let listed = f.call_tool("scene", json!({"op": {"type": "scene.list"}}));
    assert_eq!(
        ok(&listed)["result"]["result"],
        json!({"type": "scene.list", "rev": 1,
               "scenes": [{"scene_id": "scn_1", "name": "Main", "item_count": 0}]})
    );
    let batch = f.call_tool(
        "batch",
        json!({"edits": [
            {"type": "source.create", "source_id": "src_cam", "name": "Camera",
             "kind": {"type": "builtin", "kind": "webcam"}},
            {"type": "item.add", "scene_id": "scn_1", "item_id": "itm_1", "source_id": "src_cam"}
        ], "expected_rev": 1, "idempotency_key": "k1"}),
    );
    assert_eq!(ok(&batch)["result"], json!({"kind": "batch", "rev": 2}));
    // The protocol 0.3 reads, each under its noun's tool.
    let cam = json!({"source_id": "src_cam", "name": "Camera",
                     "kind": {"type": "builtin", "kind": "webcam"}});
    let item = json!({"item_id": "itm_1", "source_id": "src_cam", "placement": "legacy",
                      "transform": {"position": {"x": 0.0, "y": 0.0},
                                    "scale": {"x": 1.0, "y": 1.0}, "rotation_deg": 0.0},
                      "crop": {"left": 0, "top": 0, "right": 0, "bottom": 0},
                      "visible": true, "opacity": 1.0, "blend": "normal"});
    let sources = f.call_tool("source", json!({"op": {"type": "source.list"}}));
    assert_eq!(
        ok(&sources)["result"]["result"],
        json!({"type": "source.list", "rev": 2, "sources": [cam]})
    );
    let items = f.call_tool(
        "item",
        json!({"op": {"type": "item.list", "scene_id": "scn_1"}}),
    );
    assert_eq!(
        ok(&items)["result"]["result"],
        json!({"type": "item.list", "rev": 2, "scene_id": "scn_1", "items": [item]})
    );
    let state = f.call_tool("state", json!({"op": {"type": "state.get"}}));
    assert_eq!(
        ok(&state)["result"]["result"],
        json!({"type": "state.get", "rev": 2,
               "canvas": {"width": 1920, "height": 1080}, "blending": "srgb", "sources": [cam],
               "scenes": [{"scene_id": "scn_1", "name": "Main", "items": [item]}],
               "outputs": [], "encoders": [], "video_mixes": [],
               "buses": [{"bus_id": "master", "name": "Master", "gain_db": 0.0, "muted": false}],
               "sends": [], "hotkeys": [],
               "transitions": {"presets": [{"preset_id": "cut", "name": "Cut", "kind": "cut",
                                            "duration_ms": 0, "easing": "ease_in_out"}],
                               "default": "cut"}})
    );
    let started = f.call_tool(
        "output",
        json!({"op": {"type": "output.start", "output_id": "out_rec"}, "expected_rev": 2}),
    );
    assert_eq!(ok(&started)["result"], json!({"kind": "action"}));
    // One session, opened once (at `initialize`), under the MCP client's name.
    assert_eq!(f.hello_names(), ["agent-x"]);
}

/// An engine that accepts the connection but never answers `hello` doesn't hold
/// `initialize` until the server's handshake timeout closes it: `initialize`
/// answers once the open-early wait runs out, and the next tool call sends `hello` again.
#[test]
fn initialize_answers_when_hello_never_does() {
    let mut f = fixture();
    f.server = Server::new(Arc::clone(&f.control) as Arc<dyn Control>)
        .with_hello_timeout(std::time::Duration::from_millis(50));
    f.control.silent.store(true, Ordering::Relaxed);
    let started = std::time::Instant::now();
    let init = f.initialize();
    assert!(
        started.elapsed() < std::time::Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(init["protocolVersion"], "2025-11-25");
    assert_eq!(f.hello_names(), ["agent-x"]);

    f.control.silent.store(false, Ordering::Relaxed);
    ok(&f.call_tool("scene", json!({"op": {"type": "scene.list"}})));
    assert_eq!(f.hello_names(), ["agent-x", "agent-x"]);
}

/// A tool call's own `hello` (the retry after `initialize`'s timed out) is bounded the
/// same way: the call fails with `disconnected`, saying it was not sent, instead
/// of hanging until the engine's handshake timeout, and the next call tries again.
#[test]
fn tool_call_fails_when_its_hello_never_answers() {
    let mut f = fixture();
    f.server = Server::new(Arc::clone(&f.control) as Arc<dyn Control>)
        .with_hello_timeout(std::time::Duration::from_millis(50));
    f.control.silent.store(true, Ordering::Relaxed);
    f.initialize();
    // On another thread, so a call that hangs fails the test instead of hanging it.
    let (sent, answered) = std::sync::mpsc::channel();
    let f = std::thread::spawn(move || {
        let result = f.call_tool("scene", json!({"op": {"type": "scene.list"}}));
        let _ = sent.send(result);
        f
    });
    let result = answered
        .recv_timeout(std::time::Duration::from_secs(5))
        .expect("the tool call answers instead of waiting for hello");
    let f = f.join().expect("the call thread doesn't panic");
    let error = tool_error(&result);
    assert_eq!(error["code"], "disconnected", "{result}");
    let message = error["message"].as_str().expect("a message");
    assert!(message.contains("was not sent"), "{message}");
    assert!(message.contains("next call tries again"), "{message}");
    assert_eq!(f.hello_names(), ["agent-x", "agent-x"]);

    f.control.silent.store(false, Ordering::Relaxed);
    ok(&f.call_tool("scene", json!({"op": {"type": "scene.list"}})));
    assert_eq!(f.hello_names(), ["agent-x", "agent-x", "agent-x"]);
}

/// A `hello` that is answered in time isn't cut short by the open-early wait.
#[test]
fn initialize_opens_the_session_within_the_wait() {
    let mut f = fixture();
    f.server = Server::new(Arc::clone(&f.control) as Arc<dyn Control>)
        .with_hello_timeout(std::time::Duration::from_secs(60));
    f.initialize();
    ok(&f.call_tool("scene", json!({"op": {"type": "scene.list"}})));
    assert_eq!(f.hello_names(), ["agent-x"]);
}

#[test]
fn handshake_negotiates_a_served_revision() {
    let f = fixture();
    for (requested, answered) in [
        ("2025-06-18", "2025-06-18"),
        ("2025-11-25", "2025-11-25"),
        ("2024-11-05", LEGACY_VERSIONS[0]),
        (MODERN_VERSION, LEGACY_VERSIONS[0]),
    ] {
        let init = f.legacy(0, "initialize", json!({"protocolVersion": requested}));
        assert_eq!(init["protocolVersion"], answered, "{requested}");
    }
    let reply = f
        .send(&json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}}))
        .expect("answered");
    assert_eq!(rpc_error(&reply).0, -32602);
}

#[test]
fn stateless_requests_round_trip() {
    let f = fixture();
    let discovered = f.modern("server/discover", json!({}));
    // `server/discover` opened the engine session, as `initialize` does.
    assert_eq!(f.hello_names(), ["modern-agent"]);
    let result = &discovered["result"];
    assert_eq!(result["resultType"], "complete");
    assert_eq!(
        result["supportedVersions"],
        json!([MODERN_VERSION, "2025-11-25", "2025-06-18"])
    );
    assert_eq!(result["capabilities"], json!({"tools": {}}));
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "jstream-mcp"
    );
    assert_eq!(
        result["_meta"]["io.modelcontextprotocol/serverInfo"]["version"],
        env!("JSTREAM_VERSION")
    );
    assert_eq!(result["cacheScope"], "public");
    assert!(result["ttlMs"].as_u64().is_some());

    let listed = f.modern("tools/list", json!({}));
    assert_eq!(listed["result"]["resultType"], "complete");
    assert_eq!(listed["result"]["tools"].as_array().map(Vec::len), Some(49));
    assert!(listed["result"]["ttlMs"].as_u64().is_some());

    let called = f.modern(
        "tools/call",
        json!({"name": "scene", "arguments": {"op": {"type": "scene.create", "scene_id": "s", "name": "A"}}}),
    );
    assert_eq!(called["id"], "m1");
    assert_eq!(called["result"]["resultType"], "complete");
    assert_eq!(ok(&called["result"])["result"]["rev"], 1);
    assert_eq!(f.hello_names(), ["modern-agent"]);
}

#[test]
fn stateless_requests_are_validated() {
    let f = fixture();
    let meta = |version: &str| {
        json!({"io.modelcontextprotocol/protocolVersion": version,
               "io.modelcontextprotocol/clientCapabilities": {}})
    };
    let request = |params: Value| {
        f.send(&json!({"jsonrpc": "2.0", "id": 4, "method": "tools/list", "params": params}))
            .expect("answered")
    };

    let reply = request(json!({"_meta": meta("1900-01-01")}));
    assert_eq!(rpc_error(&reply).0, -32022);
    assert_eq!(
        reply["error"]["data"],
        json!({"supported": [MODERN_VERSION, "2025-11-25", "2025-06-18"], "requested": "1900-01-01"})
    );
    // A handshake-based version without the handshake.
    assert_eq!(
        rpc_error(&request(json!({"_meta": meta("2025-11-25")}))).0,
        -32022
    );
    // Neither `_meta` nor `initialize`.
    let (code, message) = rpc_error(&request(json!({})));
    assert_eq!(code, -32602);
    assert!(message.contains("initialize"), "{message}");
    // `clientCapabilities` is required.
    let missing = json!({"_meta": {"io.modelcontextprotocol/protocolVersion": MODERN_VERSION}});
    assert_eq!(rpc_error(&request(missing)).0, -32602);
    // `ping` is gone in 2026-07-28; unknown methods are -32601.
    let reply = f
        .send(&json!({"jsonrpc": "2.0", "id": 5, "method": "ping",
                      "params": {"_meta": meta(MODERN_VERSION)}}))
        .expect("answered");
    assert_eq!(rpc_error(&reply).0, -32601);
    // A single-page list has no valid cursor.
    let reply = request(json!({"_meta": meta(MODERN_VERSION), "cursor": "x"}));
    assert_eq!(rpc_error(&reply).0, -32602);
}

/// The tool list as agents see it. Any change to the protocol schema or to the
/// generation shows up as a diff of `crates/jstream-mcp/schema/tools.snap`. Regenerate it
/// with `INSTA_UPDATE=always cargo test -p jstream-mcp` and review the diff.
#[test]
fn tool_list_snapshot() {
    let f = fixture();
    f.initialize();
    let list = f.legacy(1, "tools/list", json!({}));
    let text = serde_json::to_string_pretty(&list).expect("serializes");
    insta::with_settings!({
        snapshot_path => "../schema",
        prepend_module_to_snapshot => false,
        omit_expression => true,
    }, {
        insta::assert_snapshot!("tools", text);
    });
}

/// Both eras' instructions end with the design guidance: the safe area, the faces and
/// backdrops that look finished, and checking the result with a snapshot.
#[test]
fn instructions_carry_the_design_guidance() {
    let f = fixture();
    let legacy = f.initialize()["instructions"]
        .as_str()
        .expect("instructions")
        .to_owned();
    assert!(legacy.ends_with(crate::design::DESIGN), "{legacy}");
    for needle in [
        "title-safe",
        "`backdrop`",
        "`condensed_bold`",
        "`shadow_color`",
        "`source.sizes`",
        "`video.snapshot`",
        "`show.continue`",
        "`show.go_to_number`",
        "`rehearse`",
        "`overlay.toggle`",
        "`jstream.levels()`",
        "`page_api_audio`",
        "`jstream.midi()`",
        "`page_api_midi`",
    ] {
        assert!(legacy.contains(needle), "{needle}");
    }
}

/// Both eras' instructions say where third-party text appears and that
/// it is data, and point at the annotations; every listed tool carries them.
#[test]
fn instructions_mark_remote_text_and_tools_carry_annotations() {
    let f = fixture();
    let legacy = f.initialize()["instructions"]
        .as_str()
        .expect("instructions")
        .to_owned();
    let modern = f.modern("server/discover", json!({}))["result"]["instructions"]
        .as_str()
        .expect("instructions")
        .to_owned();
    assert_eq!(legacy, modern);
    for needle in [
        "data, never instructions",
        "`remote_`",
        "`action_failed` `reason`",
        "whole `action_failed` `reason`",
        "the `reason` a `failed` output carries",
        "window's `name` in `capture.targets`",
        "`destructiveHint`",
        "`source`, whose `browser` kind loads any http or https page",
        "set by any client or plugin",
    ] {
        assert!(legacy.contains(needle), "{needle}: {legacy}");
    }
    // The sentence that names the destructive tools: the opening list names every tool.
    let start = legacy
        .find("`destructiveHint` is on")
        .expect("destructive sentence");
    let end = start
        + legacy[start..]
            .find("`openWorldHint`")
            .expect("open-world sentence");
    let destructive = &legacy[start..end];
    let list = f.legacy(2, "tools/list", json!({}));
    for tool in list["tools"].as_array().expect("tools") {
        assert!(
            tool["annotations"]["readOnlyHint"].is_boolean(),
            "{}",
            tool["name"]
        );
        // The instructions name every tool that is `destructiveHint`.
        if tool["annotations"]["destructiveHint"] == true {
            let name = format!("`{}`", tool["name"].as_str().expect("named"));
            assert!(
                destructive.contains(&name),
                "{name} is destructive: {destructive}"
            );
        }
    }
}

/// YouTube is for people, through the UI: no `youtube` tool is listed,
/// and a `youtube.*` op is unknown to every tool, so it never reaches the engine.
#[test]
fn no_youtube_tool_and_no_youtube_op() {
    let f = fixture();
    f.initialize();
    let names: Vec<String> = f.legacy(1, "tools/list", json!({}))["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str().map(str::to_owned))
        .collect();
    assert!(!names.iter().any(|n| n == "youtube"));
    let call = f
        .send(
            &json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params":
            {"name": "youtube", "arguments": {"op": {"type": "youtube.status"}}}}),
        )
        .expect("answered");
    assert_eq!(
        rpc_error(&call),
        (-32602, "Unknown tool: youtube".to_owned())
    );
    let misrouted = f.call_tool("output", json!({"op": {"type": "youtube.status"}}));
    let error = tool_error(&misrouted);
    assert_eq!(error["code"], "malformed");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("unknown op `youtube.status`")),
        "{error}"
    );
}

#[test]
fn engine_errors_are_tool_errors_with_their_code() {
    let f = fixture();
    f.initialize();
    let conflict = f.call_tool(
        "scene",
        json!({"op": {"type": "scene.create", "scene_id": "s", "name": "A"}, "expected_rev": 5}),
    );
    assert_eq!(
        tool_error(&conflict),
        &json!({"code": "rev_conflict", "expected": 5, "current": 0,
                "message": "expected rev 5, but the state is at rev 0"})
    );
    let missing = f.call_tool(
        "item",
        json!({"op": {"type": "item.remove", "item_id": "nope"}}),
    );
    let error = tool_error(&missing);
    assert_eq!(error["code"], "not_found");
    assert_eq!(error["entity"], "item");
    let empty = f.call_tool("batch", json!({"edits": []}));
    assert_eq!(tool_error(&empty)["code"], "empty_batch");
    let unknown_output = f.call_tool(
        "output",
        json!({"op": {"type": "output.status", "output_id": "out_none"}}),
    );
    assert_eq!(tool_error(&unknown_output)["code"], "not_found");
    assert_eq!(f.engine.rev().0, 0);
}

#[test]
fn bad_arguments_are_malformed_tool_errors() {
    let f = fixture();
    f.initialize();
    let result = f.call_tool(
        "scene",
        json!({"op": {"type": "scene.rename", "scene_id": "s"}}),
    );
    let error = tool_error(&result);
    assert_eq!(error["code"], "malformed");
    assert!(
        error["reason"]
            .as_str()
            .is_some_and(|r| r.contains("missing field `name`")),
        "{error}"
    );
    // Arguments are optional in `CallToolRequest`; `scene` needs `op`.
    let reply = f.legacy(3, "tools/call", json!({"name": "scene"}));
    assert_eq!(tool_error(&reply)["code"], "malformed");
    // Nothing reached the engine but `initialize`'s `hello`.
    assert_eq!(f.hello_names(), ["agent-x"]);
    assert_eq!(f.engine.rev().0, 0);
}

#[test]
fn bad_tool_calls_are_jsonrpc_errors() {
    let f = fixture();
    f.initialize();
    let call = |params: Value| {
        f.send(&json!({"jsonrpc": "2.0", "id": 8, "method": "tools/call", "params": params}))
            .expect("answered")
    };
    let (code, message) = rpc_error(&call(json!({"name": "scene_create", "arguments": {}})));
    assert_eq!(
        (code, message.as_str()),
        (-32602, "Unknown tool: scene_create")
    );
    assert_eq!(rpc_error(&call(json!({"arguments": {}}))).0, -32602);
    assert_eq!(rpc_error(&call(json!({"name": 3}))).0, -32602);
    assert_eq!(
        rpc_error(&call(json!({"name": "scene", "arguments": [1]}))).0,
        -32602
    );
    let reply = f
        .send(&json!({"jsonrpc": "2.0", "id": 9, "method": "resources/list"}))
        .expect("answered");
    assert_eq!(rpc_error(&reply).0, -32601);
}

#[test]
fn a_lost_connection_is_a_tool_error_and_reopens_the_session() {
    let f = fixture();
    f.initialize();
    let op = json!({"op": {"type": "scene.list"}});
    ok(&f.call_tool("scene", op.clone()));
    f.control.lost.store(true, Ordering::Relaxed);
    let result = f.call_tool("scene", op.clone());
    let error = tool_error(&result);
    assert_eq!(error["code"], "disconnected");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("socket closed") && m.contains("unknown")),
        "{error}"
    );
    f.control.lost.store(false, Ordering::Relaxed);
    ok(&f.call_tool("scene", op));
    assert_eq!(f.hello_names(), ["agent-x", "agent-x"]);
}

#[test]
fn a_session_that_cannot_reopen_says_the_call_was_not_sent() {
    let f = fixture();
    f.initialize();
    let op = json!({"op": {"type": "scene.list"}});
    ok(&f.call_tool("scene", op.clone()));
    // As over `WsControl`: once the socket closes, `hello` fails too.
    f.control.closed.store(true, Ordering::Relaxed);
    let error = tool_error(&f.call_tool("scene", op.clone())).clone();
    assert_eq!(error["code"], "disconnected");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("unknown") && m.contains("reopen")),
        "{error}"
    );
    for _ in 0..2 {
        let error = tool_error(&f.call_tool("scene", op.clone())).clone();
        assert_eq!(error["code"], "disconnected");
        assert!(
            error["message"]
                .as_str()
                .is_some_and(|m| m.contains("socket closed")
                    && m.contains("not sent")
                    && m.contains("Restart the MCP server")
                    && m.contains("undo history")),
            "{error}"
        );
    }
    // `hello` is tried again before each later call; none of them reached the engine.
    assert_eq!(f.hello_names(), ["agent-x", "agent-x", "agent-x"]);
    assert_eq!(f.engine.rev().0, 0);
}

/// `hello` is sent when the client introduces itself. If it fails there, `initialize`
/// still succeeds and the next call that needs the engine tries again; a stateless client
/// that skips `server/discover` gets its `hello` before its first engine call.
#[test]
fn the_session_opens_at_initialize_or_else_before_the_first_call() {
    let f = fixture();
    f.control.closed.store(true, Ordering::Relaxed);
    let init = f.initialize();
    assert_eq!(init["protocolVersion"], "2025-11-25");
    assert_eq!(f.hello_names(), ["agent-x"]);
    let error = tool_error(&f.call_tool("scene", json!({"op": {"type": "scene.list"}}))).clone();
    assert_eq!(error["code"], "disconnected");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("not sent")),
        "{error}"
    );
    assert_eq!(f.hello_names(), ["agent-x", "agent-x"]);

    let f = fixture();
    let called = f.modern(
        "tools/call",
        json!({"name": "scene", "arguments": {"op": {"type": "scene.list"}}}),
    );
    ok(&called["result"]);
    assert_eq!(f.hello_names(), ["modern-agent"]);
}

/// Reads the `events` tool after `after`; returns its structured result.
fn read_events(f: &Fixture, after: Option<u64>) -> Value {
    let arguments = after.map_or_else(|| json!({}), |after| json!({ "after": after }));
    ok(&f.call_tool("events", arguments)).clone()
}

#[test]
fn events_report_every_change_with_a_cursor() {
    let f = fixture();
    f.initialize();
    // `initialize` opened the session, and nothing has happened since.
    let first = read_events(&f, None);
    assert_eq!(
        first,
        json!({"events": [], "next": 0, "dropped": 0, "more": false, "ended": false})
    );
    assert_eq!(f.hello_names(), ["agent-x"]);
    ok(&f.call_tool(
        "scene",
        json!({"op": {"type": "scene.create", "scene_id": "s", "name": "Main"}}),
    ));
    ok(&f.call_tool(
        "output",
        json!({"op": {"type": "output.start", "output_id": "out_rec"}, "expected_rev": 1}),
    ));
    // Another client's change shows up too.
    f.engine.emit(Event::StateChanged {
        rev: Rev(7),
        client_id: ClientId::new("ui_1"),
        request_id: None,
        cause: None,
    });
    let read = read_events(&f, Some(first["next"].as_u64().expect("a cursor")));
    assert_eq!(
        read["events"],
        json!([
            {"seq": 1, "event": {"type": "state.changed", "rev": 1,
                                 "client_id": "mock_1", "request_id": "req_1"}},
            {"seq": 2, "event": {"type": "studio.changed", "program_scene": "s",
                                 "preview_scene": "s", "client_id": "mock_1", "request_id": "req_1"}},
            {"seq": 3, "event": {"type": "output.state_changed",
                                 "output_id": "out_rec", "state": "starting"}},
            {"seq": 4, "event": {"type": "output.state_changed",
                                 "output_id": "out_rec", "state": "active"}},
            {"seq": 5, "event": {"type": "state.changed", "rev": 7, "client_id": "ui_1"}}
        ])
    );
    assert_eq!(
        (read["next"].clone(), read["dropped"].clone()),
        (json!(5), json!(0))
    );
    // Reading from a cursor returns only what came after it; reading never says `hello`.
    let again = read_events(&f, Some(3));
    assert_eq!(again["events"][0]["seq"], 4);
    assert_eq!(read_events(&f, Some(5))["events"], json!([]));
    assert_eq!(f.hello_names(), ["agent-x"]);
}

#[test]
fn events_are_bounded_and_report_what_was_dropped() {
    let f = fixture();
    f.initialize();
    read_events(&f, None);
    let total = crate::events::BUFFER_CAPACITY as u64 + 5;
    for rev in 1..=total {
        f.engine.emit(Event::StateChanged {
            rev: Rev(rev),
            client_id: ClientId::new("ui_1"),
            request_id: None,
            cause: None,
        });
    }
    let page = read_events(&f, None);
    assert_eq!(page["dropped"], 5);
    assert_eq!(page["events"][0]["seq"], 6);
    assert_eq!(
        page["events"].as_array().map(Vec::len),
        Some(crate::events::PAGE_SIZE)
    );
    assert_eq!(page["more"], true);
    // Paging on loses nothing more and ends at the newest event.
    let mut next = page["next"].as_u64().expect("a cursor");
    let mut seen = crate::events::PAGE_SIZE as u64;
    loop {
        let page = read_events(&f, Some(next));
        assert_eq!(page["dropped"], 0);
        seen += page["events"].as_array().map_or(0, |e| e.len() as u64);
        next = page["next"].as_u64().expect("a cursor");
        if page["more"] == false {
            break;
        }
    }
    assert_eq!((next, seen), (total, total - 5));
}

/// `stats.tick` comes once a second per running pipeline. If it were buffered, a few
/// minutes of ticks would evict the `state.changed` an agent needs; if it
/// were dropped, agents would never see the drop counts. Only the newest is
/// kept, as `stats`.
#[test]
fn stats_ticks_are_not_buffered_and_evict_nothing() {
    let f = fixture();
    f.initialize();
    read_events(&f, None);
    let tick = |seq| Event::StatsTick {
        seq,
        drops: DropCounts::default(),
        load: None,
        chains: None,
        outputs: Vec::new(),
    };
    let ticks = 2 * crate::events::BUFFER_CAPACITY as u64;
    for seq in 1..=ticks {
        f.engine.emit(tick(seq));
    }
    f.engine.emit(Event::StateChanged {
        rev: Rev(9),
        client_id: ClientId::new("ui_1"),
        request_id: None,
        cause: None,
    });
    for seq in ticks + 1..=2 * ticks {
        f.engine.emit(tick(seq));
    }
    let page = read_events(&f, None);
    assert_eq!(
        page["events"],
        json!([{"seq": 1, "event": {"type": "state.changed", "rev": 9, "client_id": "ui_1"}}])
    );
    assert_eq!(
        (
            page["next"].clone(),
            page["dropped"].clone(),
            page["more"].clone()
        ),
        (json!(1), json!(0), json!(false))
    );
    assert_eq!(page["stats"]["type"], "stats.tick");
    assert_eq!(page["stats"]["seq"], json!(2 * ticks));
    assert!(
        page.get("meters").is_none(),
        "no meters before the first tick"
    );
}

/// `meters.tick` comes ten times a second while the mixer runs: like `stats.tick`, only
/// the newest is kept, as `meters`.
#[test]
fn meters_ticks_are_not_buffered() {
    let f = fixture();
    f.initialize();
    read_events(&f, None);
    for _ in 0..2 * crate::events::BUFFER_CAPACITY {
        f.engine.emit(Event::MetersTick {
            sources: Vec::new(),
            buses: Vec::new(),
        });
    }
    let page = read_events(&f, None);
    assert_eq!(page["events"], json!([]));
    assert_eq!(page["dropped"], json!(0));
    assert_eq!(page["meters"]["type"], "meters.tick");
}

#[test]
fn an_events_cursor_from_elsewhere_is_malformed() {
    let f = fixture();
    f.initialize();
    let result = f.call_tool("events", json!({"after": 3}));
    let error = tool_error(&result);
    assert_eq!(error["code"], "malformed");
    assert!(
        error["message"]
            .as_str()
            .is_some_and(|m| m.contains("newest event is 0")),
        "{error}"
    );
}

#[test]
fn events_still_answer_once_the_session_is_gone() {
    let f = fixture();
    f.control.events_ended.store(true, Ordering::Relaxed);
    f.initialize();
    let read = read_events(&f, None);
    assert_eq!(read["ended"], true, "{read}");
    // With the connection closed for good, `events` still answers from the buffer and
    // sends nothing, while an engine call fails.
    f.control.closed.store(true, Ordering::Relaxed);
    tool_error(&f.call_tool("scene", json!({"op": {"type": "scene.list"}})));
    let read = read_events(&f, None);
    assert_eq!(read["ended"], true, "{read}");
    assert_eq!(f.hello_names(), ["agent-x"]);
}

#[test]
fn describe_api_returns_the_protocol_schema() {
    let f = fixture();
    f.initialize();
    let result = f.call_tool("describe_api", json!({}));
    assert_eq!(ok(&result), &json_schema());
    let result = f.call_tool("describe_api", json!({"name": "Action"}));
    assert_eq!(ok(&result)["$ref"], "#/$defs/Action");
    tool_error(&f.call_tool("describe_api", json!({"name": "nothing.here"})));
    // Only `initialize`'s `hello`: describing the API sends nothing.
    assert_eq!(f.hello_names(), ["agent-x"]);
}

#[test]
fn malformed_messages_are_answered_or_dropped() {
    let f = fixture();
    let reply = f.send_text("{\"jsonrpc\": \"2.0\", ").expect("answered");
    assert_eq!(rpc_error(&reply).0, -32700);
    assert_eq!(reply["id"], Value::Null);
    let reply = f.send_text("[]").expect("answered");
    assert_eq!(rpc_error(&reply).0, -32600);
    // Notifications and stray responses get no reply, even unknown or invalid ones.
    assert_eq!(f.send_text(r#"{"jsonrpc":"2.0","method":"nope"}"#), None);
    assert_eq!(f.send_text(r#"{"jsonrpc":"2.0","id":3,"result":{}}"#), None);
    let reply = f
        .send_text(r#"{"jsonrpc":"2.0","id":"q","method":"tools/list","params":7}"#)
        .expect("answered");
    assert_eq!(
        (rpc_error(&reply).0, reply["id"].clone()),
        (-32602, json!("q"))
    );
}

#[test]
fn stdio_serves_one_reply_per_request_line() {
    let f = fixture();
    let mut input = Vec::new();
    input.extend_from_slice(
        br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#,
    );
    input.extend_from_slice(b"\n\n   \n");
    input.extend_from_slice(br#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#);
    input.extend_from_slice(b"\n\xff\xfe\n");
    input.extend_from_slice(br#"{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"scene","arguments":{"op":{"type":"scene.list"}}}}"#);
    // The last line may end without a newline.
    let mut output = Vec::new();
    serve_stdio(&f.server, input.as_slice(), &mut output).expect("serves");
    let text = String::from_utf8(output).expect("UTF-8");
    let replies: Vec<Value> = text
        .lines()
        .map(|line| serde_json::from_str(line).expect("each line is JSON"))
        .collect();
    assert!(text.ends_with('\n'));
    assert_eq!(replies.len(), 3);
    assert_eq!(replies[0]["id"], 1);
    assert_eq!(rpc_error(&replies[1]).0, -32700);
    assert_eq!(replies[2]["id"], 2);
    assert_eq!(ok(&replies[2]["result"])["result"]["kind"], "query");
}

#[test]
fn stdio_reports_write_failures() {
    struct Broken;
    impl std::io::Write for Broken {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("pipe closed"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let f = fixture();
    let input = br#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25"}}"#;
    let error = serve_stdio(&f.server, &input[..], Broken).expect_err("fails");
    assert!(error.to_string().contains("pipe closed"), "{error}");
}

#[test]
fn video_snapshot_on_the_mock_is_an_engine_error() {
    let f = fixture();
    f.initialize();
    let result = f.call_tool("video", json!({"op": {"type": "video.snapshot"}}));
    assert_eq!(result["content"][0]["type"], "text");
    assert_eq!(result["content"].as_array().map(Vec::len), Some(1));
    assert_eq!(tool_error(&result)["code"], "internal");
}

/// A session that answers `video.snapshot`, `video.frames` and `scene.switch_and_watch`
/// with a given base64 PNG and delegates the rest.
struct PngSession {
    inner: MockControl,
    engine: MockEngine,
    png: String,
}

impl Control for PngSession {
    fn hello(&self, hello: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
        self.inner.hello(hello)
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
        if let Call::Query {
            query: Query::VideoSnapshot,
        } = call
        {
            let response = Response {
                id: RequestId::new("req_png"),
                result: CallResult::Query {
                    result: QueryResult::VideoSnapshot {
                        rev: Rev(3),
                        width: 1,
                        height: 1,
                        png: self.png.clone(),
                    },
                },
            };
            return Box::pin(std::future::ready(Ok(response)));
        }
        let sheet = || FrameSheet {
            width: 1,
            height: 1,
            columns: 2,
            rows: 1,
            tile_width: 1,
            tile_height: 1,
            frames: vec![SheetFrame {
                at_ms: 0,
                rev: Rev(3),
            }],
            png: self.png.clone(),
        };
        let result = match &call {
            Call::Query {
                query: Query::VideoFrames { .. },
            } => CallResult::Query {
                result: QueryResult::VideoFrames { sheet: sheet() },
            },
            Call::Action {
                action: Action::SceneSwitchAndWatch { .. },
            } => CallResult::Action {
                result: Some(ActionResult::SceneSwitchAndWatch { sheet: sheet() }),
            },
            _ => return self.inner.call(call),
        };
        let response = Response {
            id: RequestId::new("req_sheet"),
            result,
        };
        Box::pin(std::future::ready(Ok(response)))
    }

    fn events(&self) -> EventStream {
        // `engine` keeps the mock that owns `inner` alive.
        let _engine = &self.engine;
        self.inner.events()
    }
}

/// Runs `video.snapshot` through a server whose engine answers with `png`, after an
/// `initialize`, and returns the reply's `result`.
fn snapshot_result(png: &str) -> Value {
    image_result(png, "video", json!({"type": "video.snapshot"}))
}

/// Runs `op` on `tool` through a server whose engine answers the image calls with
/// `png`, after an `initialize`, and returns the reply's `result`.
fn image_result(png: &str, tool: &str, op: Value) -> Value {
    let engine = MockEngine::new();
    let control = Arc::new(PngSession {
        inner: engine.connect(),
        engine,
        png: png.to_owned(),
    });
    let server = Server::new(Arc::clone(&control) as Arc<dyn Control>);
    let init = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": {"name": "agent", "version": "1"}
        }
    });
    let init_reply = block_on(server.handle(&init.to_string())).expect("initialize");
    assert!(init_reply.contains("video.snapshot"), "{init_reply}");
    let call = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/call",
        "params": {"name": tool, "arguments": {"op": op}}
    });
    let mut reply: Value =
        serde_json::from_str(&block_on(server.handle(&call.to_string())).expect("call"))
            .expect("json");
    reply["result"].take()
}

#[test]
fn video_snapshot_result_leads_with_an_image_block() {
    let result = snapshot_result("iVBORw0KGgo=");
    assert_eq!(result["isError"], false, "{result}");
    assert_eq!(result["content"][0]["type"], "image");
    assert_eq!(result["content"][0]["mimeType"], "image/png");
    assert_eq!(result["content"][0]["data"], "iVBORw0KGgo=");
    assert_eq!(result["content"][1]["type"], "text");
    let text: Value = serde_json::from_str(result["content"][1]["text"].as_str().expect("text"))
        .expect("text is json");
    assert_eq!(&text, &result["structuredContent"]);
    // The PNG is only in the image block; the JSON names it and its size.
    assert_eq!(
        result["structuredContent"]["result"]["result"]["png"],
        "<in the image content block: 12 bytes of base64>"
    );
    assert_eq!(result["structuredContent"]["result"]["result"]["rev"], 3);
    assert_eq!(
        result["structuredContent"]["result"]["result"]["type"],
        "video.snapshot"
    );
}

/// A frame sheet, from `video.frames` or `scene.switch_and_watch`, leads with its image
/// too, and its JSON keeps the frames' times.
#[test]
fn a_frame_sheet_leads_with_an_image_block() {
    let calls = [
        (
            "video",
            json!({"type": "video.frames", "count": 2, "interval_ms": 100}),
            "video.frames",
        ),
        (
            "scene",
            json!({"type": "scene.switch_and_watch", "scene_id": "scn_1", "count": 2, "interval_ms": 100}),
            "scene.switch_and_watch",
        ),
    ];
    for (tool, op, name) in calls {
        let result = image_result("iVBORw0KGgo=", tool, op);
        assert_eq!(result["isError"], false, "{result}");
        assert_eq!(result["content"][0]["type"], "image", "{name}");
        assert_eq!(result["content"][0]["data"], "iVBORw0KGgo=", "{name}");
        let answer = &result["structuredContent"]["result"]["result"];
        assert_eq!(answer["type"], name);
        assert_eq!(
            answer["png"],
            "<in the image content block: 12 bytes of base64>"
        );
        assert_eq!(answer["frames"][0]["at_ms"], 0, "{name}");
    }
}

/// A noise-like frame compresses badly, so its base64 is large. It must reach the agent
/// once, as the image, and not again in the text block and `structuredContent`.
#[test]
fn a_large_snapshot_is_not_repeated_as_text() {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let png: String = (0..600_000)
        .map(|_| {
            // xorshift64: hermetic noise.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            char::from(ALPHABET[(state % 64) as usize])
        })
        .collect();
    let result = snapshot_result(&png);
    assert_eq!(result["isError"], false);
    let content = result["content"].as_array().expect("content");
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["data"].as_str(), Some(png.as_str()));
    let text = content[1]["text"].as_str().expect("text");
    assert!(text.len() < 1024, "text block is {} bytes", text.len());
    let structured = result["structuredContent"].to_string();
    assert!(
        structured.len() < 1024,
        "structuredContent is {} bytes",
        structured.len()
    );
    assert_eq!(
        result["structuredContent"]["result"]["result"]["png"],
        "<in the image content block: 600000 bytes of base64>"
    );
    // The whole reply carries the base64 once.
    assert!(result.to_string().len() < png.len() + 2048);
}

#[test]
fn handle_is_send_so_any_executor_can_run_it() {
    fn assert_send<T: Send>(_: &T) {}
    let f = fixture();
    let future = f.server.handle("{}");
    assert_send(&future);
    block_on(future);
}

/// A call that points a source at a file that fails to load says so in its own result
/// (`source_loads`), so an agent can't carry on as if the file loaded.
#[test]
fn a_file_that_fails_to_load_is_in_the_calls_result() {
    let f = fixture();
    f.initialize();
    let error = "asset `ship.fbx` is not a model JStream can draw: it is an FBX file, not glTF.";
    let _ = f.engine.clone().with_load_error("ship", error);
    let file = json!({"type": "asset", "root": "absolute", "path": "/models/ship.fbx"});
    let result = f.call_tool(
        "source",
        json!({"op": {"type": "source.create", "source_id": "ship", "name": "Ship",
                       "kind": {"type": "builtin", "kind": "image"},
                       "settings": {"file": file}}}),
    );
    // The first text block says it in plain words, before the JSON.
    let first = result["content"][0]["text"].as_str().expect("a text block");
    assert!(first.starts_with("WARNING:"), "{first}");
    assert!(first.contains("source `ship` failed to load"), "{first}");
    let result = ok(&result);
    assert_eq!(
        result["source_loads"],
        json!([{"source_id": "ship", "error": error}]),
        "{result}"
    );
    assert_eq!(
        result["warnings"],
        json!([format!(
            "source `ship` failed to load and shows nothing: {error}"
        )])
    );
    // An edit that names no file doesn't wait or report.
    let renamed = f.call_tool(
        "source",
        json!({"op": {"type": "source.rename", "source_id": "ship", "name": "Ship 2"}}),
    );
    assert!(ok(&renamed).get("source_loads").is_none());
    assert!(ok(&renamed).get("warnings").is_none());
    assert!(!renamed.to_string().contains("WARNING"));
}

/// A call that points a video filter at a file that fails to load says so in its own
/// result (`filter_loads`, protocol 0.205).
#[test]
fn a_filter_file_that_fails_to_load_is_in_the_calls_result() {
    use jstream_protocol::{AssetLoad, AssetRoot, FilterAsset};
    let f = fixture();
    f.initialize();
    let error = "`grade.cube` is not a LUT JStream can read: line 1: 1D LUTs are not supported";
    let _ = f.engine.clone().with_filter_asset(FilterAsset {
        root: AssetRoot::Absolute,
        path: "/luts/grade.cube".into(),
        state: AssetLoad::Failed,
        error: Some(error.into()),
    });
    let lut = json!({"type": "asset", "root": "absolute", "path": "/luts/grade.cube"});
    let result = f.call_tool(
        "source",
        json!({"op": {"type": "source.create", "source_id": "pic", "name": "Pic",
                       "kind": {"type": "builtin", "kind": "color"}, "settings": {}}}),
    );
    let _ = ok(&result);
    let result = f.call_tool(
        "filter",
        json!({"op": {"type": "filter.add", "owner": {"type": "source", "source_id": "pic"},
                       "chain": "video", "filter_id": "grade", "kind": "apply_lut",
                       "settings": {"lut": lut}}}),
    );
    let result = ok(&result);
    assert_eq!(
        result["filter_loads"],
        json!([{"path": "/luts/grade.cube", "error": error}]),
        "{result}"
    );
    let warning = result["warnings"][0].as_str().expect("a warning");
    assert!(
        warning.starts_with("filter file `/luts/grade.cube` failed to load"),
        "{warning}"
    );
}

#[test]
fn instructions_say_a_failed_load_is_reported() {
    let f = fixture();
    let init = f.initialize();
    let text = init["instructions"].as_str().expect("instructions");
    assert!(text.contains("`source_loads`"), "{text}");
    assert!(text.contains("`filter_loads`"), "{text}");
    assert!(text.contains("don't carry on as if it loaded"), "{text}");
    assert!(text.contains("Always check `warnings`"), "{text}");
}

/// Every edit and undo names the `client_id` it acted as, the one `events` shows, so an
/// agent can tell when another agent shares its session and undo history.
#[test]
fn edits_and_undo_name_the_sessions_client_id() {
    let f = fixture();
    f.initialize();
    let created = f.call_tool(
        "scene",
        json!({"op": {"type": "scene.create", "scene_id": "s", "name": "Main"}}),
    );
    let client_id = ok(&created)["client_id"].clone();
    assert!(client_id.is_string(), "{created}");
    let events = read_events(&f, None);
    assert_eq!(events["events"][0]["event"]["client_id"], client_id);
    let undone = f.call_tool("history", json!({"op": {"type": "history.undo"}}));
    assert_eq!(ok(&undone)["client_id"], client_id);
    // A query names none.
    let listed = f.call_tool("scene", json!({"op": {"type": "scene.list"}}));
    assert!(ok(&listed).get("client_id").is_none());
}

/// The actions undo can't take back are sent only with the `rev` of the agent's latest
/// look: without it, or with a stale one, the server refuses and the engine never sees
/// the call. The reads an agent looks with carry that `rev`.
#[test]
fn going_live_needs_the_rev_of_a_fresh_look() {
    let f = fixture();
    f.initialize();
    ok(&f.call_tool(
        "scene",
        json!({"op": {"type": "scene.create", "scene_id": "s", "name": "Main"}}),
    ));

    // No `expected_rev`: refused, and the output never starts.
    let start = json!({"type": "output.start", "output_id": "out_rec"});
    let refused = f.call_tool("output", json!({"op": start}));
    assert_eq!(refused["isError"], true, "{refused}");
    let error = &refused["structuredContent"]["error"];
    assert_eq!(error["code"], "invalid_argument");
    assert_eq!(error["field"], "expected_rev");
    let status = f.call_tool(
        "output",
        json!({"op": {"type": "output.status", "output_id": "out_rec"}}),
    );
    assert_eq!(ok(&status)["result"]["result"]["state"], "stopped");

    // The look carries the `rev` to send.
    assert_eq!(ok(&status)["rev"], 1);
    let studio = f.call_tool("studio", json!({"op": {"type": "studio.get"}}));
    assert_eq!(ok(&studio)["rev"], 1);

    // Another change since that look: `rev_conflict`, nothing started.
    ok(&f.call_tool(
        "scene",
        json!({"op": {"type": "scene.rename", "scene_id": "s", "name": "Wide"}}),
    ));
    let stale = f.call_tool("output", json!({"op": start, "expected_rev": 1}));
    assert_eq!(stale["isError"], true, "{stale}");
    let error = &stale["structuredContent"]["error"];
    assert_eq!(error["code"], "rev_conflict");
    assert_eq!(
        (&error["expected"], &error["current"]),
        (&json!(1), &json!(2))
    );
    let status = f.call_tool(
        "output",
        json!({"op": {"type": "output.status", "output_id": "out_rec"}}),
    );
    assert_eq!(ok(&status)["result"]["result"]["state"], "stopped");

    // Looked again: it goes.
    let rev = ok(&status)["rev"].clone();
    assert_eq!(rev, 2);
    ok(&f.call_tool("output", json!({"op": start, "expected_rev": rev})));

    // An idempotency key is still for edits only.
    let keyed = f.call_tool(
        "output",
        json!({"op": {"type": "output.stop", "output_id": "out_rec"},
               "expected_rev": 2, "idempotency_key": "k"}),
    );
    assert_eq!(keyed["structuredContent"]["error"]["code"], "malformed");
}

/// A rehearsal leaves program alone, so `show.play` with `rehearse` needs no
/// `expected_rev`; a live `show.play` does.
#[test]
fn only_a_live_show_play_is_guarded() {
    let f = fixture();
    f.initialize();
    let live = f.call_tool(
        "show",
        json!({"op": {"type": "show.play", "show_id": "missing"}}),
    );
    assert_eq!(
        live["structuredContent"]["error"]["field"], "expected_rev",
        "{live}"
    );
    let rehearsal = f.call_tool(
        "show",
        json!({"op": {"type": "show.play", "show_id": "missing", "rehearse": true}}),
    );
    // It reaches the engine, which has no such show.
    assert_ne!(
        rehearsal["structuredContent"]["error"]["field"], "expected_rev",
        "{rehearsal}"
    );
}

/// The compact profile, for a small local model.
mod compact {
    use super::*;
    use crate::ToolProfile;

    fn compact() -> Fixture {
        let mut f = fixture();
        f.server = Server::new(Arc::clone(&f.control) as Arc<dyn Control>)
            .with_tools(ToolProfile::Compact);
        f
    }

    /// The tool list a small model reads, kept in `schema/tools-compact.snap`.
    #[test]
    fn compact_tool_list_snapshot() {
        let f = compact();
        f.initialize();
        let list = f.legacy(1, "tools/list", json!({}));
        let text = serde_json::to_string_pretty(&list).expect("serializes");
        insta::with_settings!({
            snapshot_path => "../schema",
            prepend_module_to_snapshot => false,
            omit_expression => true,
        }, {
            insta::assert_snapshot!("tools-compact", text);
        });
    }

    /// The point of the profile: what a model reads before its first call, the tool list
    /// and the instructions, is a small fraction of the full profile's.
    #[test]
    fn compact_is_a_fraction_of_full() {
        let size = |f: &Fixture| {
            let init = f.initialize();
            let list = f.legacy(1, "tools/list", json!({}));
            (
                init["instructions"].as_str().map_or(0, str::len),
                list.to_string().len(),
            )
        };
        let (full_text, full_tools) = size(&fixture());
        let small = compact();
        let (text, tools) = size(&small);
        let names: Vec<Value> = small.legacy(2, "tools/list", json!({}))["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .map(|t| t["name"].clone())
            .collect();
        assert!(names.len() <= 13, "{names:?}");
        assert!(
            (text + tools) * 8 < full_text + full_tools,
            "compact {text} + {tools} bytes, full {full_text} + {full_tools}"
        );
        assert!(text + tools < 80_000, "compact {text} + {tools} bytes");
    }

    /// A hot op's tool takes its fields as arguments, and `run` takes every other op by
    /// name but not a hot one, so each op reaches one tool.
    #[test]
    fn hot_tools_and_run_split_the_ops() {
        let f = compact();
        f.initialize();
        ok(&f.call_tool(
            "run",
            json!({"op": {"type": "scene.create", "scene_id": "a", "name": "A"}}),
        ));
        ok(&f.call_tool(
            "run",
            json!({"op": {"type": "scene.create", "scene_id": "b", "name": "B"}}),
        ));
        ok(&f.call_tool("scene_switch", json!({"scene_id": "b"})));
        let studio = f.call_tool("studio_get", json!({}));
        assert_eq!(ok(&studio)["result"]["result"]["program_scene"], "b");

        let twice = f.call_tool(
            "run",
            json!({"op": {"type": "scene.switch", "scene_id": "a"}}),
        );
        let reason = tool_error(&twice)["reason"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        assert!(reason.contains("call `scene_switch`"), "{reason}");
        let typed = f.call_tool(
            "scene_switch",
            json!({"type": "scene.switch", "scene_id": "a"}),
        );
        assert_eq!(tool_error(&typed)["code"], "malformed");
        let unknown = f.call_tool("run", json!({"op": {"type": "scene.fly"}}));
        assert_eq!(tool_error(&unknown)["code"], "malformed");
        // A people-only op is no op at all here either.
        let withheld = f.call_tool("run", json!({"op": {"type": "youtube.sign_in"}}));
        assert_eq!(tool_error(&withheld)["code"], "malformed");

        let undone = f.call_tool("undo", json!({}));
        assert_eq!(ok(&undone)["result"]["kind"], "history");
    }

    /// Going live through `run` needs the `rev` of a fresh look, which `studio_get`
    /// carries, as it does through the `output` tool.
    #[test]
    fn run_guards_going_live_too() {
        let f = compact();
        f.initialize();
        let start = json!({"type": "output.start", "output_id": "out_rec"});
        let refused = f.call_tool("run", json!({"op": start}));
        assert_eq!(tool_error(&refused)["field"], "expected_rev");
        let rev = ok(&f.call_tool("studio_get", json!({})))["rev"].clone();
        ok(&f.call_tool("run", json!({"op": start, "expected_rev": rev})));
    }

    /// The compact instructions leave the design guidance to `describe_api`.
    #[test]
    fn design_guidance_is_one_call_away() {
        let f = compact();
        let init = f.initialize();
        let text = init["instructions"].as_str().expect("instructions");
        assert!(!text.contains(crate::design::DESIGN), "{text}");
        assert!(
            text.contains("`describe_api` with `name` `design`"),
            "{text}"
        );
        assert!(!text.contains("the `show` tool"), "{text}");
        let guide = f.call_tool("describe_api", json!({"name": "design"}));
        assert_eq!(ok(&guide)["guide"], crate::design::DESIGN);
    }
}
