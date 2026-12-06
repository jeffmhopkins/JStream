//! One admitted client's `Control` session, as the server hands it out: the connector's
//! session, wrapped so the server answers the calls about its own credentials
//! and so a paired device's sessions are named after it.
//!
//! - **Calls the server answers.** `pairing.start`, `device.list` and `device.revoke`
//!   concern who the listener admits, not the engine, so they never reach the session
//!   behind: [`Admitted`] answers them from [`Devices`]. Every other call goes through
//!   unchanged. Because the WebSocket connections and the MCP sessions both get their
//!   sessions through it, the same calls work from the UI, the CLI and MCP agents (an
//!   MCP agent sees them as the `pairing` and `device` tools). Like every call, they need
//!   the handshake first (`handshake_required`).
//! - **UI settings**. `ui_settings.get` and `ui_settings.set` read and keep
//!   the settings [`UiSettings`] holds for every client of this server, so they are
//!   answered here too, with pairing off as well: the desktop app's webview keeps its
//!   dock this way.
//! - **Names.** A device's `hello` is sent on with `client_name` set to
//!   `device:<name>`, so the engine's audit log names its calls that way whatever the
//!   client calls itself.
//! - **Pairing only on loopback or TLS.** A device token travels only over loopback or
//!   TLS, so `pairing.start` fails with `action_failed` while the server listens anywhere
//!   but a loopback address, unless the listener has TLS (`ServerConfig::tls`), which
//!   it has no way to serve yet.
//!
//! - **Agent approval**. A session the control token admits may be held at
//!   `hello` until the person approves its client ([`Approvals`]); its request is the
//!   session's, so a `hello` sent again waits on the same one. `agent.approve`,
//!   `agent.forget` and `agent.approved` are answered here, for any greeted session,
//!   and every session's events carry `agent.approval_requested` and
//!   `agent.approval_resolved` beside the engine's.
//!
//! The pairing code is in `pairing.start`'s answer and nowhere else: it is not logged,
//! and the answer goes only to the client that asked (R-SEC-001).

use crate::approvals::{Approvals, Ticket};
use crate::asks::Asks;
use crate::devices::{CODE_LIFETIME, Devices, Now};
use crate::gate::Credential;
use crate::network_state::NetworkState;
use crate::ui_settings::{Refused, SetError, UiSettings};
use futures_util::StreamExt;
use jstream_control::{BinaryStream, BoxFuture, Control, ControlError, EventStream};
use jstream_protocol::{
    Action, ActionResult, AgentTransport, BinaryFrame, Call, CallResult, EntityKind, Event, Hello,
    ProtocolError, Query, QueryResult, RequestId, Response, SecretString, Welcome,
};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

/// A `Control` session as admitted by one credential.
pub(crate) struct Admitted {
    inner: Box<dyn Control>,
    credential: Credential,
    devices: Arc<Devices>,
    /// Whether pairing is offered: the server listens on a loopback address or on a TLS
    /// listener.
    pairing_offered: bool,
    /// `ServerConfig::pairing`: whether the server answers the pairing and device calls
    /// even while its network listener is closed. Off and closed, they reach `inner`
    /// like any other call.
    pairing: bool,
    /// The network listener's state, read per call: while it is open the server pairs
    /// devices, and `pairing.start` answers with where a device on the network reaches
    /// it (0.97).
    network: Arc<NetworkState>,
    /// The UI settings the server keeps.
    ui_settings: Arc<UiSettings>,
    /// Whether `hello` succeeded, which the calls answered here need too, and which
    /// [`Control::events`] waits for: a held agent gets no events.
    greeted: Arc<AtomicBool>,
    /// Numbers the requests answered here (`server_1`, ...).
    answered: AtomicU64,
    /// The agent approvals.
    approvals: Arc<Approvals>,
    /// The devices asking to pair.
    asks: Arc<Asks>,
    /// How this session reaches the server, for its approval.
    transport: AgentTransport,
    /// This session's approval request, once its first `hello` opened one.
    ticket: Mutex<Option<Arc<Ticket>>>,
}

/// What the server shares with every session it admits.
#[derive(Clone)]
pub(crate) struct Served {
    /// The paired devices.
    pub(crate) devices: Arc<Devices>,
    /// Whether pairing is offered: the server listens on a loopback address or on a TLS
    /// listener.
    pub(crate) pairing_offered: bool,
    /// `ServerConfig::pairing`.
    pub(crate) pairing: bool,
    /// The network listener's state.
    pub(crate) network: Arc<NetworkState>,
    /// The UI settings the server keeps.
    pub(crate) ui_settings: Arc<UiSettings>,
    /// The agent approvals.
    pub(crate) approvals: Arc<Approvals>,
    /// The devices asking to pair.
    pub(crate) asks: Arc<Asks>,
}

impl Admitted {
    pub(crate) fn new(
        inner: Box<dyn Control>,
        credential: Credential,
        transport: AgentTransport,
        served: Served,
    ) -> Admitted {
        let Served {
            devices,
            pairing_offered,
            pairing,
            network,
            ui_settings,
            approvals,
            asks,
        } = served;
        Admitted {
            inner,
            credential,
            devices,
            pairing_offered,
            pairing,
            network,
            ui_settings,
            greeted: Arc::new(AtomicBool::new(false)),
            answered: AtomicU64::new(0),
            approvals,
            asks,
            transport,
            ticket: Mutex::new(None),
        }
    }

    /// The approval request this session's `hello` waits on: the one it opened, or a new
    /// one for `client_name` when the session is the control token's and its client
    /// isn't approved. Runs inside the Tokio runtime.
    fn ticket(&self, client_name: &str) -> Option<Arc<Ticket>> {
        if !matches!(self.credential, Credential::Control) {
            return None;
        }
        let mut slot = self.ticket.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(ticket) = slot.as_ref() {
            return Some(Arc::clone(ticket));
        }
        let ticket = Arc::new(self.approvals.hold(client_name, self.transport)?);
        *slot = Some(Arc::clone(&ticket));
        Some(ticket)
    }

    /// The answer to a call the server serves ([`about_devices`], [`about_ui_settings`]).
    fn answer(&self, call: &Call) -> Result<CallResult, ProtocolError> {
        match call {
            Call::Action {
                action: Action::PairingStart,
            } => self.start_pairing(),
            Call::Action {
                action: Action::PairingAnswer { ask_id, allow },
            } => self
                .asks
                .answer(ask_id, *allow)
                .map(|()| CallResult::action()),
            Call::Action {
                action: Action::DeviceRevoke { device_id },
            } => match self.devices.revoke(device_id) {
                Ok(true) => Ok(CallResult::action()),
                Ok(false) => Err(ProtocolError::NotFound {
                    entity: EntityKind::Device,
                    id: device_id.to_string(),
                }),
                // Revoked in memory all the same: its token no longer gets in.
                Err(error) => Err(ProtocolError::ActionFailed {
                    reason: format!(
                        "the device is revoked until the server restarts, but the device \
                         file could not be written: {error}"
                    ),
                }),
            },
            Call::Query {
                query: Query::DeviceList,
            } => Ok(CallResult::Query {
                result: QueryResult::DeviceList {
                    devices: self.devices.list(Now::current().unix),
                },
            }),
            Call::Action {
                action: Action::UiSettingsSet { key, value },
            } => match self.ui_settings.set(key, value.clone()) {
                Ok(()) => Ok(CallResult::action()),
                Err(SetError::Refused(refused)) => Err(invalid(refused)),
                Err(SetError::Unsaved(error)) => {
                    tracing::warn!(%key, %error, "a UI setting could not be saved");
                    Err(ProtocolError::ActionFailed {
                        reason: format!(
                            "the setting is kept until the server stops, but the UI \
                             settings file could not be written: {error}"
                        ),
                    })
                }
            },
            Call::Action {
                action:
                    Action::AgentApprove {
                        approval_id,
                        decision,
                    },
            } => self
                .approvals
                .decide(approval_id, *decision)
                .map(|()| CallResult::action()),
            Call::Action {
                action:
                    Action::AgentForget {
                        client_name,
                        transport,
                    },
            } => self
                .approvals
                .forget(client_name, *transport)
                .map(|()| CallResult::action()),
            Call::Query {
                query: Query::AgentApproved,
            } => Ok(CallResult::Query {
                result: self.approvals.list(),
            }),
            Call::Query {
                query: Query::UiSettingsGet { key },
            } => {
                let value = self.ui_settings.get(key).map_err(invalid)?;
                Ok(CallResult::Query {
                    result: QueryResult::UiSettingsGet {
                        key: key.clone(),
                        value,
                    },
                })
            }
            _ => Err(ProtocolError::Internal {
                reason: "a call the server doesn't serve reached it".into(),
            }),
        }
    }

    fn start_pairing(&self) -> Result<CallResult, ProtocolError> {
        if !self.pairing_offered {
            return Err(ProtocolError::ActionFailed {
                reason: "pairing is offered only on a loopback address or a TLS listener".into(),
            });
        }
        let code = self
            .devices
            .start_pairing(Now::current())
            .map_err(|error| ProtocolError::ActionFailed {
                reason: format!("the OS random source failed: {error}"),
            })?;
        tracing::info!("pairing started");
        Ok(CallResult::Action {
            result: Some(ActionResult::PairingStart {
                code: SecretString::new(code),
                expires_in_secs: u32::try_from(CODE_LIFETIME.as_secs()).unwrap_or(u32::MAX),
                network: self.network.access(),
            }),
        })
    }
}

/// `invalid_argument` for a refused UI settings call.
fn invalid(refused: Refused) -> ProtocolError {
    ProtocolError::invalid_argument(refused.field, refused.problem)
}

/// Whether `call` is one about the paired devices the server answers itself:
/// `pairing.start`, `device.revoke` and `device.list`.
fn about_devices(call: &Call) -> bool {
    matches!(
        call,
        Call::Action {
            action: Action::PairingStart
                | Action::PairingAnswer { .. }
                | Action::DeviceRevoke { .. }
        } | Call::Query {
            query: Query::DeviceList
        }
    )
}

/// The events the server itself sends (agent approvals, devices asking to pair), as a
/// stream of `Some`. A session that falls behind misses some: `agent.approved` lists the
/// approvals still open, and an ask missed is asked again by its device.
fn server_events(
    rx: tokio::sync::broadcast::Receiver<Event>,
) -> impl futures_util::Stream<Item = Option<Event>> {
    futures_util::stream::unfold(rx, |mut rx| async {
        loop {
            match rx.recv().await {
                Ok(event) => return Some((Some(event), rx)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    })
}

/// Whether `call` is about agent approval: `agent.approve`, `agent.forget` and
/// `agent.approved`.
fn about_agents(call: &Call) -> bool {
    matches!(
        call,
        Call::Action {
            action: Action::AgentApprove { .. } | Action::AgentForget { .. }
        } | Call::Query {
            query: Query::AgentApproved
        }
    )
}

/// Whether `call` reads or keeps a UI setting: `ui_settings.get` and `ui_settings.set`.
fn about_ui_settings(call: &Call) -> bool {
    matches!(
        call,
        Call::Action {
            action: Action::UiSettingsSet { .. }
        } | Call::Query {
            query: Query::UiSettingsGet { .. }
        }
    )
}

impl Control for Admitted {
    fn hello(&self, mut hello: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
        if let Credential::Device { name, .. } = &self.credential {
            // A device's MCP session is an agent's, which the Agent activity panel shows.
            let over = match self.transport {
                AgentTransport::McpHttp => jstream_protocol::DEVICE_MCP_SUFFIX,
                _ => "",
            };
            hello.client_name = format!("device:{name}{over}");
        }
        Box::pin(async move {
            if let Some(ticket) = self.ticket(&hello.client_name) {
                ticket.wait().await?;
            }
            let welcome = self.inner.hello(hello).await?;
            self.greeted.store(true, Ordering::Release);
            Ok(welcome)
        })
    }

    fn call(&self, call: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
        let serves_devices = self.pairing || self.network.is_open();
        let served_here = (serves_devices && about_devices(&call))
            || about_ui_settings(&call)
            || (self.approvals.enabled() && about_agents(&call));
        if !served_here {
            return self.inner.call(call);
        }
        Box::pin(async move {
            if !self.greeted.load(Ordering::Acquire) {
                return Err(ProtocolError::HandshakeRequired.into());
            }
            let n = self.answered.fetch_add(1, Ordering::Relaxed) + 1;
            let result = self.answer(&call)?;
            Ok(Response {
                id: RequestId::new(format!("server_{n}")),
                result,
            })
        })
    }

    /// The engine's events, with the approval events beside them. The stream ends when
    /// the engine's does.
    fn events(&self) -> EventStream {
        let engine = self
            .inner
            .events()
            .map(Some)
            .chain(futures_util::stream::once(std::future::ready(None)));
        let approvals = futures_util::stream::select(
            server_events(self.approvals.subscribe()),
            server_events(self.asks.subscribe()),
        );
        // Nothing reaches a session before its `hello` succeeds: a client held for the
        // person's answer, which MCP's HTTP transport subscribes for at `initialize`,
        // sees no state, no activity and no other agent's request.
        let greeted = Arc::clone(&self.greeted);
        Box::pin(
            futures_util::stream::select(engine, approvals)
                .take_while(|event| std::future::ready(event.is_some()))
                .filter_map(move |event: Option<Event>| {
                    std::future::ready(event.filter(|_| greeted.load(Ordering::Acquire)))
                }),
        )
    }

    fn binary(&self) -> BinaryStream {
        self.inner.binary()
    }

    fn send_binary(&self, frame: BinaryFrame) -> Result<(), ControlError> {
        self.inner.send_binary(frame)
    }
}

#[cfg(test)]
mod tests {
    use super::Admitted;
    use crate::devices::Devices;
    use crate::gate::Credential;
    use crate::ui_settings::UiSettings;
    use jstream_control::{BoxFuture, Control, ControlError, EventStream, MockEngine};
    use jstream_protocol::{Action, Call, DeviceId, Hello, PROTOCOL_VERSION, Response, Welcome};
    use std::future::Future;
    use std::sync::{Arc, Mutex};

    /// A session that remembers the `client_name` of its `hello`.
    struct Named {
        inner: jstream_control::MockControl,
        name: Arc<Mutex<String>>,
    }

    impl Control for Named {
        fn hello(&self, hello: Hello) -> BoxFuture<'_, Result<Welcome, ControlError>> {
            if let Ok(mut name) = self.name.lock() {
                name.clone_from(&hello.client_name);
            }
            self.inner.hello(hello)
        }

        fn call(&self, call: Call) -> BoxFuture<'_, Result<Response, ControlError>> {
            self.inner.call(call)
        }

        fn events(&self) -> EventStream {
            self.inner.events()
        }
    }

    fn block<T>(future: impl Future<Output = T>) -> T {
        match tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
        {
            Ok(runtime) => runtime.block_on(future),
            Err(error) => panic!("runtime: {error}"),
        }
    }

    fn admitted(credential: Credential, pairing_offered: bool) -> (Admitted, Arc<Mutex<String>>) {
        admitted_with(credential, pairing_offered, true)
    }

    fn admitted_with(
        credential: Credential,
        pairing_offered: bool,
        serves_devices: bool,
    ) -> (Admitted, Arc<Mutex<String>>) {
        admitted_on(
            &MockEngine::new(),
            credential,
            pairing_offered,
            serves_devices,
        )
    }

    fn admitted_on(
        engine: &MockEngine,
        credential: Credential,
        pairing_offered: bool,
        serves_devices: bool,
    ) -> (Admitted, Arc<Mutex<String>>) {
        let name = Arc::new(Mutex::new(String::new()));
        let inner = Named {
            inner: engine.connect(),
            name: Arc::clone(&name),
        };
        let devices = match Devices::load(None) {
            Ok(devices) => Arc::new(devices),
            Err(error) => panic!("devices: {error}"),
        };
        let ui_settings = Arc::new(UiSettings::load(None));
        let approvals = match crate::approvals::Approvals::load(
            false,
            None,
            crate::approvals::APPROVAL_TIMEOUT,
            Arc::clone(&ui_settings),
        ) {
            Ok(approvals) => Arc::new(approvals),
            Err(error) => panic!("approvals: {error}"),
        };
        (
            Admitted::new(
                Box::new(inner),
                credential,
                jstream_protocol::AgentTransport::Websocket,
                super::Served {
                    devices,
                    pairing_offered,
                    pairing: serves_devices,
                    network: Arc::default(),
                    ui_settings,
                    approvals,
                    asks: Arc::default(),
                },
            ),
            name,
        )
    }

    fn hello() -> Hello {
        Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "claude-desktop".into(),
        }
    }

    fn said(name: &Mutex<String>) -> String {
        name.lock().map(|n| n.clone()).unwrap_or_default()
    }

    /// The audit log names a device's calls `device:<name>`, and `device:<name> via MCP`
    /// over MCP's HTTP transport; the control token's keep the client's own name.
    #[test]
    fn a_device_says_hello_by_its_name() {
        let device = Credential::Device {
            id: DeviceId::new("dev_1"),
            name: "Tablet".into(),
            renew_cookie: false,
        };
        let (session, name) = admitted(device.clone(), true);
        assert!(block(session.hello(hello())).is_ok());
        assert_eq!(said(&name), "device:Tablet");

        let (mut session, name) = admitted(device, true);
        session.transport = jstream_protocol::AgentTransport::McpHttp;
        assert!(block(session.hello(hello())).is_ok());
        assert_eq!(said(&name), "device:Tablet via MCP");

        let (session, name) = admitted(Credential::Control, true);
        assert!(block(session.hello(hello())).is_ok());
        assert_eq!(said(&name), "claude-desktop");
    }

    /// A session gets no events until its `hello` succeeds, so a held agent, whose
    /// transport may subscribe first (MCP over HTTP at `initialize`), sees nothing of
    /// the studio before the person lets it in (#1334 review B1).
    #[test]
    fn no_event_reaches_a_session_before_its_hello() {
        use futures_util::StreamExt;
        use jstream_protocol::{Batch, Edit, Event, SceneId};
        let create = |id: &str| {
            Call::Batch(Batch::single(Edit::SceneCreate {
                scene_id: SceneId::new(id),
                name: id.into(),
                role: None,
            }))
        };
        let engine = MockEngine::new();
        let (held, _) = admitted_on(&engine, Credential::Control, true, true);
        let other = engine.connect();
        block(async {
            let mut events = held.events();
            assert!(other.hello(hello()).await.is_ok());
            assert!(other.call(create("before")).await.is_ok());
            let early = tokio::time::timeout(std::time::Duration::from_millis(200), events.next());
            assert!(
                early.await.is_err(),
                "an event reached a session before its hello"
            );

            assert!(held.hello(hello()).await.is_ok());
            assert!(other.call(create("after")).await.is_ok());
            let next = tokio::time::timeout(std::time::Duration::from_secs(5), events.next()).await;
            assert!(
                matches!(next, Ok(Some(Event::StateChanged { .. }))),
                "after hello the session hears the studio: {next:?}"
            );
        });
    }

    /// Beyond loopback, without TLS, pairing is refused.
    #[test]
    fn pairing_is_refused_beyond_loopback() {
        let (session, _) = admitted(Credential::Control, false);
        assert!(block(session.hello(hello())).is_ok());
        let refused = block(session.call(Call::Action {
            action: Action::PairingStart,
        }));
        let code = refused.err().and_then(|e| e.protocol().map(|p| p.code()));
        assert_eq!(code, Some("action_failed"));
    }

    /// With pairing off, the pairing and device calls reach the session, which answers
    /// `unsupported`, so a host's UI hides its pairing panel.
    #[test]
    fn with_pairing_off_the_device_calls_are_unsupported() {
        let (session, _) = admitted_with(Credential::Control, true, false);
        assert!(block(session.hello(hello())).is_ok());
        for call in [
            Call::Action {
                action: Action::PairingStart,
            },
            Call::Query {
                query: jstream_protocol::Query::DeviceList,
            },
        ] {
            let refused = block(session.call(call));
            let code = refused.err().and_then(|e| e.protocol().map(|p| p.code()));
            assert_eq!(code, Some("unsupported"));
        }
    }

    /// The server keeps UI settings with pairing off too, as the desktop app runs it,
    /// and checks keys; the session behind never sees them.
    #[test]
    fn ui_settings_are_served_with_pairing_off() {
        use jstream_protocol::{CallResult, Query, QueryResult};
        let (session, _) = admitted_with(Credential::Control, true, false);
        let get = || Call::Query {
            query: Query::UiSettingsGet {
                key: "workspace.dock".into(),
            },
        };
        let early = block(session.call(get()));
        let code = early.err().and_then(|e| e.protocol().map(|p| p.code()));
        assert_eq!(code, Some("handshake_required"));
        assert!(block(session.hello(hello())).is_ok());
        let dock = serde_json::json!({"current": "Live"});
        let set = block(session.call(Call::Action {
            action: Action::UiSettingsSet {
                key: "workspace.dock".into(),
                value: Some(dock.clone()),
            },
        }));
        assert!(set.is_ok(), "{set:?}");
        match block(session.call(get())).map(|r| r.result) {
            Ok(CallResult::Query {
                result: QueryResult::UiSettingsGet { key, value },
            }) => {
                assert_eq!(key, "workspace.dock");
                assert_eq!(value, Some(dock));
            }
            other => panic!("expected the dock back, got {other:?}"),
        }
        let refused = block(session.call(Call::Action {
            action: Action::UiSettingsSet {
                key: "Not a key".into(),
                value: None,
            },
        }));
        let code = refused.err().and_then(|e| e.protocol().map(|p| p.code()));
        assert_eq!(code, Some("invalid_argument"));
    }
}
