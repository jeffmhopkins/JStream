//! MCP's streamable-HTTP transport at [`MCP_PATH`], on the control port, behind the same
//! `Host`, `Origin` and token checks as the WebSocket API (R-SEC-002). Each
//! request body is one JSON-RPC message, answered by a `jstream_mcp::Server`
//! (crates/jstream-server/README.md#map).
//!
//! - **`POST`** carries one message. A request is answered with `200` and one JSON body; a
//!   notification or a response gets `202` and no body. The server never answers with an
//!   SSE stream: every MCP request it serves completes on its own.
//! - **Sessions.** An `initialize` (the handshake-based revisions) opens a new session: a
//!   new `jstream_mcp::Server` over a new `Control` session from the [`Connector`], whose
//!   ID comes back in `Mcp-Session-Id`. Later requests carrying that header go to it; an
//!   `initialize` carrying it ends that session and opens a new one. A
//!   request without the header (MCP 2026-07-28 is stateless) goes to one shared
//!   stateless server, opened at its first request. An unknown or expired ID is `404`, so
//!   the client initializes again.
//! - **Tools.** `?tools=compact` on the URL (`/mcp?tools=compact`) serves the compact tool
//!   profile (`jstream_mcp::ToolProfile`), for a small local model; `full`, the default,
//!   serves every op. A session keeps the profile its `initialize` asked for, and
//!   stateless requests share one server per credential and profile.
//! - **`DELETE`** with `Mcp-Session-Id` ends that session. **`GET`** (an SSE stream for
//!   server-initiated messages) is `405`: the server sends none.
//! - **Credentials.** A session belongs to the credential that opened it, the control
//!   token or one paired device's token, and a request presenting another one
//!   doesn't find it (`404`). Requests without a session ID share one stateless server
//!   per credential. A session or stateless server a device opened ends once that device
//!   is revoked, lapses or its token expires, checked whenever a request arrives; its
//!   token is refused at once anyway. A device trading its token for a new one keeps its
//!   sessions.
//! - **Limits.** At most `ServerConfig::max_mcp_sessions` sessions are open; an
//!   `initialize` beyond that is `503`. A session unused for
//!   `ServerConfig::mcp_idle_timeout` is ended, checked whenever a request arrives.
//!   A body over the request limit (4 MiB) and up to the frame limit (16 MiB) is answered
//!   with a JSON-RPC error, code `-32000` and `data` `{"code": "too_large", "size_bytes",
//!   "limit_bytes"}`, after reading only its `id`. A body over the frame
//!   limit is `413`, refused from `Content-Length` before it is read when it declares one.

use crate::devices::Now;
use crate::envelope::{Envelope, Id};
use crate::gate::{Credential, Refusal};
use crate::listener::Accepted;
use crate::{App, FRAME_LIMIT, REQUEST_LIMIT, ServerConfig};
use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header};
use axum::response::{IntoResponse, Response};
use jstream_mcp::{LEGACY_VERSIONS, MODERN_VERSION, Server as McpServer, ToolProfile};
use jstream_protocol::DeviceId;
use serde_json::Value;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::time::Instant;

/// The path MCP's streamable-HTTP transport is served at.
pub const MCP_PATH: &str = "/mcp";

/// The header carrying a session's ID (MCP streamable HTTP, *Session Management*).
const SESSION_ID: HeaderName = HeaderName::from_static("mcp-session-id");

/// The header naming the client's MCP revision on every request after `initialize`.
const PROTOCOL_VERSION: HeaderName = HeaderName::from_static("mcp-protocol-version");

/// The random bytes in a session ID, written as twice as many hex digits.
const SESSION_ID_BYTES: usize = 16;

/// Locks `mutex`, ignoring poisoning: the session map is never left half-changed.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whose stateless server it is: a credential (`None` for the control token) and the
/// tool profile its requests asked for.
type StatelessKey = (Option<DeviceId>, ToolProfile);

/// The MCP sessions of one server.
pub(crate) struct Mcp {
    max_sessions: usize,
    idle_timeout: Duration,
    sessions: Mutex<HashMap<String, Session>>,
    /// The servers for requests without `Mcp-Session-Id`, one per credential (`None` for
    /// the control token) and tool profile, each opened at its first such request.
    stateless: Mutex<HashMap<StatelessKey, Arc<McpServer>>>,
    /// Numbers the sessions, for their spans and log lines.
    numbers: AtomicU64,
}

/// One session opened by `initialize`.
struct Session {
    server: Arc<McpServer>,
    number: u64,
    last_used: Instant,
    /// The device whose token opened it; `None` for the control token.
    device: Option<DeviceId>,
}

/// Why a session couldn't be opened.
enum StartError {
    /// `max_mcp_sessions` are open.
    Full,
    /// The OS's random source failed.
    Random(getrandom::Error),
}

impl Mcp {
    pub(crate) fn new(config: &ServerConfig) -> Mcp {
        Mcp {
            max_sessions: config.max_mcp_sessions,
            idle_timeout: config.mcp_idle_timeout,
            sessions: Mutex::new(HashMap::new()),
            stateless: Mutex::new(HashMap::new()),
            numbers: AtomicU64::new(0),
        }
    }

    /// A new MCP server over a new `Control` session admitted by `credential`, created in
    /// an `mcp_client` span so the engine's session span and the MCP server's own nest
    /// under it.
    fn open(
        &self,
        app: &App,
        kind: &'static str,
        peer: SocketAddr,
        credential: Credential,
        tools: ToolProfile,
    ) -> (u64, Arc<McpServer>) {
        let number = self.numbers.fetch_add(1, Ordering::Relaxed) + 1;
        let span = tracing::info_span!("mcp_client", id = number, kind);
        let server = span.in_scope(|| {
            match credential.device() {
                Some(device_id) => {
                    tracing::info!(peer = %peer, device_id = %device_id, "mcp session opened");
                }
                None => tracing::info!(peer = %peer, "mcp session opened"),
            }
            Arc::new(
                McpServer::new(Arc::from(
                    app.open(credential, jstream_protocol::AgentTransport::McpHttp),
                ))
                .with_tools(tools),
            )
        });
        (number, server)
    }

    /// The shared server for `credential`'s requests without a session ID.
    fn stateless(
        &self,
        app: &App,
        peer: SocketAddr,
        credential: Credential,
        tools: ToolProfile,
    ) -> Arc<McpServer> {
        let mut stateless = lock(&self.stateless);
        let now = Now::current().unix;
        stateless.retain(|(device, _), _| {
            device
                .as_ref()
                .is_none_or(|id| app.devices.contains(id, now))
        });
        let key = (credential.device().cloned(), tools);
        let server = stateless
            .entry(key)
            .or_insert_with(|| self.open(app, "stateless", peer, credential, tools).1);
        Arc::clone(server)
    }

    /// Ends the sessions unused for `idle_timeout`, and those whose device is no longer
    /// paired.
    fn expire(&self, app: &App, sessions: &mut HashMap<String, Session>) {
        let now = Instant::now();
        let unix = Now::current().unix;
        sessions.retain(|_, session| {
            if session
                .device
                .as_ref()
                .is_some_and(|id| !app.devices.contains(id, unix))
            {
                tracing::info!(id = session.number, "mcp session ended: device revoked");
                return false;
            }
            let live = now.duration_since(session.last_used) < self.idle_timeout;
            if !live {
                tracing::info!(id = session.number, "mcp session ended: idle");
            }
            live
        });
    }

    /// Opens a session for an `initialize`, returning its ID and server.
    fn start(
        &self,
        app: &App,
        peer: SocketAddr,
        credential: Credential,
        tools: ToolProfile,
    ) -> Result<(String, Arc<McpServer>), StartError> {
        let mut bytes = [0u8; SESSION_ID_BYTES];
        getrandom::fill(&mut bytes).map_err(StartError::Random)?;
        let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let mut sessions = lock(&self.sessions);
        self.expire(app, &mut sessions);
        if sessions.len() >= self.max_sessions {
            return Err(StartError::Full);
        }
        let device = credential.device().cloned();
        let (number, server) = self.open(app, "session", peer, credential, tools);
        sessions.insert(
            id.clone(),
            Session {
                server: Arc::clone(&server),
                number,
                last_used: Instant::now(),
                device,
            },
        );
        Ok((id, server))
    }

    /// The session with this ID, if `credential` opened it, marked as used now.
    fn find(&self, app: &App, id: &str, credential: &Credential) -> Option<Arc<McpServer>> {
        let mut sessions = lock(&self.sessions);
        self.expire(app, &mut sessions);
        let session = sessions.get_mut(id)?;
        if session.device.as_ref() != credential.device() {
            return None;
        }
        session.last_used = Instant::now();
        Some(Arc::clone(&session.server))
    }

    /// Ends the session with this ID, if it is open. Its `Control` session is dropped once
    /// its requests in flight finish.
    fn end(&self, app: &App, id: &str, reason: &'static str) -> bool {
        let mut sessions = lock(&self.sessions);
        self.expire(app, &mut sessions);
        match sessions.remove(id) {
            Some(session) => {
                tracing::info!(id = session.number, reason, "mcp session ended");
                true
            }
            None => false,
        }
    }
}

/// `MCP_PATH`, any method: checks the request (R-SEC-002), then serves it.
///
/// A request that passes the checks is an authenticated client, so the listener's
/// header-read deadline no longer applies to its connection, which may then carry more
/// requests (HTTP keep-alive) and calls that take longer than the deadline.
pub(crate) async fn handle(
    State(app): State<Arc<App>>,
    ConnectInfo(accepted): ConnectInfo<Accepted>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let peer = accepted.peer;
    let credential = match app.gate.admit(&headers, peer, accepted.on()) {
        Ok(credential) => credential,
        Err(refusal) => return refusal.into_response(),
    };
    let Some(mcp) = &app.mcp else {
        return StatusCode::NOT_FOUND.into_response();
    };
    accepted.request_read();
    match method {
        Method::POST => {
            let Some(tools) = tool_profile(&uri) else {
                return bad_request(
                    "`tools` must be `full` or `compact`, as in `/mcp?tools=compact`".into(),
                );
            };
            post(&app, mcp, &headers, body, peer, credential, tools).await
        }
        Method::DELETE => delete(&app, mcp, &headers, &credential),
        _ => (
            StatusCode::METHOD_NOT_ALLOWED,
            [(header::ALLOW, "POST, DELETE")],
            "this server sends no server-initiated messages: POST requests\n",
        )
            .into_response(),
    }
}

/// The tool profile the request's `tools` query parameter names: `full` when there is
/// none, `None` when it names no profile. A session keeps the profile its `initialize`
/// asked for.
fn tool_profile(uri: &Uri) -> Option<ToolProfile> {
    let value = uri
        .query()
        .unwrap_or_default()
        .split('&')
        .find_map(|pair| pair.strip_prefix("tools="));
    match value {
        None => Some(ToolProfile::Full),
        Some(name) => ToolProfile::from_name(name),
    }
}

/// `POST`: one JSON-RPC message.
async fn post(
    app: &App,
    mcp: &Mcp,
    headers: &HeaderMap,
    body: Body,
    peer: SocketAddr,
    credential: Credential,
    tools: ToolProfile,
) -> Response {
    if !is_json(headers) {
        return (
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "the body must be one JSON-RPC message (`Content-Type: application/json`)\n",
        )
            .into_response();
    }
    if let Some(version) = headers.get(&PROTOCOL_VERSION) {
        let served = version
            .to_str()
            .is_ok_and(|v| v == MODERN_VERSION || LEGACY_VERSIONS.contains(&v));
        if !served {
            return bad_request(format!(
                "unsupported `MCP-Protocol-Version`; this server speaks {MODERN_VERSION}, {}",
                LEGACY_VERSIONS.join(", ")
            ));
        }
    }
    let session_id = match single(headers, &SESSION_ID) {
        Ok(id) => id,
        Err(()) => return bad_request("`Mcp-Session-Id` must appear at most once".into()),
    };
    let declared = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    // A body declared too long is refused before any of it is read.
    if declared.is_some_and(|length| length > FRAME_LIMIT as u64) {
        return too_large();
    }
    let bytes = match axum::body::to_bytes(body, FRAME_LIMIT).await {
        Ok(bytes) => bytes,
        Err(_) => return too_large(),
    };
    if bytes.len() > REQUEST_LIMIT {
        return over_request_limit(&bytes);
    }
    let Ok(message) = std::str::from_utf8(&bytes) else {
        return bad_request("the body is not UTF-8".into());
    };
    if is_initialize(message) {
        // A client that handshakes again on its session replaces it, rather than
        // leaving it to the idle timeout.
        if let Some(id) = session_id
            && mcp.find(app, id, &credential).is_some()
        {
            mcp.end(app, id, "replaced by a new initialize");
        }
        return initialize(app, mcp, message, peer, credential, tools).await;
    }
    let server = match session_id {
        None => mcp.stateless(app, peer, credential, tools),
        Some(id) => match mcp.find(app, id, &credential) {
            Some(server) => server,
            None => {
                return (
                    StatusCode::NOT_FOUND,
                    "unknown or expired MCP session: send `initialize` again\n",
                )
                    .into_response();
            }
        },
    };
    reply(server.handle(message).await)
}

/// An `initialize`: a new session, kept only if the handshake succeeds.
async fn initialize(
    app: &App,
    mcp: &Mcp,
    message: &str,
    peer: SocketAddr,
    credential: Credential,
    tools: ToolProfile,
) -> Response {
    let (id, server) = match mcp.start(app, peer, credential, tools) {
        Ok(started) => started,
        Err(StartError::Full) => {
            Refusal::McpSessions.log(peer);
            return Refusal::McpSessions.into_response();
        }
        Err(StartError::Random(error)) => {
            tracing::warn!(error = %error, "could not draw a session ID");
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "could not open a session\n",
            )
                .into_response();
        }
    };
    let answer = server.handle(message).await;
    let succeeded = answer.as_deref().is_some_and(|text| {
        serde_json::from_str::<Value>(text).is_ok_and(|value| value.get("result").is_some())
    });
    let mut response = reply(answer);
    if succeeded {
        if let Ok(value) = HeaderValue::from_str(&id) {
            response.headers_mut().insert(SESSION_ID, value);
        }
    } else {
        mcp.end(app, &id, "initialize failed");
    }
    response
}

/// `DELETE`: ends the session the client names, if its credential opened it.
fn delete(app: &App, mcp: &Mcp, headers: &HeaderMap, credential: &Credential) -> Response {
    match single(headers, &SESSION_ID) {
        Ok(Some(id))
            if mcp.find(app, id, credential).is_some()
                && mcp.end(app, id, "deleted by the client") =>
        {
            StatusCode::NO_CONTENT.into_response()
        }
        Ok(Some(_)) => (StatusCode::NOT_FOUND, "unknown or expired MCP session\n").into_response(),
        _ => bad_request("`DELETE` needs one `Mcp-Session-Id`".into()),
    }
}

/// The server's answer: `200` with the JSON reply, or `202` when the message gets none.
fn reply(answer: Option<String>) -> Response {
    match answer {
        Some(text) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "application/json")],
            Bytes::from(text),
        )
            .into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn too_large() -> Response {
    (
        StatusCode::PAYLOAD_TOO_LARGE,
        "the body is over 16 MiB, or could not be read\n",
    )
        .into_response()
}

/// JSON-RPC's generic server error. The integer is not the promise:
/// clients match on `data.code`.
const SERVER_ERROR: i64 = -32000;

/// The answer to a body over [`REQUEST_LIMIT`]: `200` with a JSON-RPC error
/// whose `data` is `{"code": "too_large", "size_bytes", "limit_bytes"}`. Only the body's
/// `id` is read ([`Envelope`]); the rest is skipped unparsed, so it is never handled,
/// and whether it was a `tools/call` is unknown. `id` is `null` when none can be read,
/// or when it is a string over [`MAX_ECHOED_ID`](crate::envelope::MAX_ECHOED_ID) bytes.
fn over_request_limit(body: &[u8]) -> Response {
    let id = match Envelope::read(body).and_then(|envelope| envelope.id) {
        Some(Id::String(id)) => Value::String(id),
        Some(Id::Number(id)) => Value::Number(id),
        None => Value::Null,
    };
    let size = body.len();
    let answer = serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": SERVER_ERROR,
            "message": format!(
                "the message is {size} bytes, over the {REQUEST_LIMIT}-byte request limit: \
                 split the work"
            ),
            "data": {
                "code": "too_large",
                "size_bytes": size,
                "limit_bytes": REQUEST_LIMIT,
            },
        },
    });
    reply(Some(answer.to_string()))
}

fn bad_request(reason: String) -> Response {
    (StatusCode::BAD_REQUEST, format!("{reason}\n")).into_response()
}

/// Whether the body is declared JSON (`application/json`, with any parameters).
fn is_json(headers: &HeaderMap) -> bool {
    headers
        .get(header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.split(';').next())
        .is_some_and(|media| media.trim().eq_ignore_ascii_case("application/json"))
}

/// Whether `message` is an `initialize` request.
fn is_initialize(message: &str) -> bool {
    serde_json::from_str::<Value>(message)
        .is_ok_and(|value| value.get("method").and_then(Value::as_str) == Some("initialize"))
}

/// The header's value if it appears at most once as visible ASCII; `Err` if it is
/// repeated or unreadable.
fn single<'h>(headers: &'h HeaderMap, name: &HeaderName) -> Result<Option<&'h str>, ()> {
    let mut values = headers.get_all(name).iter();
    let Some(value) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(());
    }
    value.to_str().map(Some).map_err(|_| ())
}
