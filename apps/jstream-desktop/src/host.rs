//! The engine in the app's own process, served to the webview over the same
//! authenticated localhost WebSocket API a remote client uses (ARCH › Hosts), so the UI
//! has one code path.
//!
//! The server listens on `127.0.0.1` on a port the OS picks, behind a control token made
//! fresh at each start and kept only in memory, and accepts the webview's origin besides
//! its own. MCP is off: nothing outside the app knows the token. With `--mcp` ([`Agents`])
//! it lets agents in as the daemon does: it listens on a fixed port, takes its token from
//! a user-only token file that MCP clients read, and serves MCP at `/mcp`. The webview
//! then gets a second token, made at each start and kept only in memory, and the server
//! asks the person before a new agent with the file's token connects. With
//! [`Network`] ("Allow devices on my network", `network.rs`) it also opens the TLS
//! network listener and pairs devices.
//!
//! Docs: apps/jstream-desktop/README.md#map

use anyhow::Context;
use jstream_core::{AuditSink, Engine};
use jstream_crash::Secrets;
use jstream_server::{Connector, Server, ServerConfig, Token};
use std::fmt::Write as _;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::runtime::Runtime;
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
use {
    jstream_core::{LivePublish, OpenPublish, PublishError},
    jstream_crash::Redacting,
    jstream_platform::{Backends, Secret, StreamKeyStore},
    jstream_protocol::{OutputId, OutputKind, RtmpTarget},
    std::sync::{OnceLock, Weak},
};

/// How long [`Host::stop`] waits for the server to close its connections.
const SERVER_STOP: Duration = Duration::from_secs(3);

/// How long [`Host::stop`] then waits for the runtime's other tasks: once the server has
/// stopped, only its sessions' last drops are left.
const RUNTIME_STOP: Duration = Duration::from_secs(1);

/// How long [`Host::stop`] then waits for the engine itself to stop: its pipeline
/// threads, captures and browser helper. Past it the app exits anyway, and the browser
/// helper's job ends its processes with the app's (#1186, #1564).
const ENGINE_STOP: Duration = Duration::from_secs(5);

/// The port `--mcp` listens on when `--port` names none: the one the docs' examples use,
/// so an MCP client's configuration can be copied as it is.
pub const MCP_PORT: u16 = 4455;

/// The keyring-only setting's file in the data folder, Linux's: `{"keyring_only": true}`
/// keeps stream keys out of the plaintext fallback file ([`keyring_only`]).
pub const SECRETS_FILE: &str = "secrets.json";

/// Whether `secrets.json` in `data` says `"keyring_only": true`: on Linux, stream keys
/// then go to a keyring (the Secret Service) only, and setting one fails while none is
/// reachable rather than writing it unencrypted. A setting of the machine, made by
/// editing the file, which no engine client (an agent, a plugin or a paired device) can
/// reach. A missing file, or one that isn't that JSON, is off; one that can't be read
/// is off and logged.
pub fn keyring_only(data: &Path) -> bool {
    let file = data.join(SECRETS_FILE);
    let text = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return false,
        Err(error) => {
            tracing::warn!(file = %file.display(), %error, "could not read the keyring-only setting; it stays off");
            return false;
        }
    };
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(value) => {
            value
                .get("keyring_only")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
        }
        Err(error) => {
            tracing::warn!(file = %file.display(), %error, "the keyring-only setting is not JSON; it stays off");
            false
        }
    }
}

/// The token file `--mcp` uses in the data folder, where the daemon's docs suggest
/// keeping one too.
pub const TOKEN_FILE: &str = "token";

/// `--mcp`: the app lets outside clients in, agents among them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Agents {
    /// The port on `127.0.0.1`.
    pub port: u16,
    /// The control token file, created user-only the first time and reused after, so a
    /// configured MCP client keeps working across restarts.
    pub token_file: PathBuf,
}

/// "Allow devices on my network": the file that keeps the devices
/// paired through the network listener, and the listener to open at start when the
/// setting is on. The app opens and closes it later through [`Host::network_switch`].
#[derive(Clone)]
pub struct Network {
    /// The paired devices' file (`jstream_server::token_file::device_file`), beside the
    /// token file as the daemon keeps it.
    pub device_file: PathBuf,
    /// Where the network listener binds and its certificate (`network::config`), when
    /// it opens at start.
    pub open: Option<jstream_server::NetworkConfig>,
}

/// Opens the network listener with `config` on `runtime`, logging where it listens, or
/// why it couldn't open (most likely a daemon with `--lan` has its port); the host runs
/// without it then.
fn open_network(
    runtime: &Runtime,
    switch: &jstream_server::NetworkSwitch,
    config: jstream_server::NetworkConfig,
) {
    match runtime.block_on(switch.open(config)) {
        Ok(info) => tracing::info!(
            urls = %info.urls.join(", "),
            fingerprint = %info.fingerprint,
            "devices on the network may pair (Allow devices on my network)"
        ),
        Err(error) => tracing::error!(
            %error,
            "could not open the network listener; starting without network access"
        ),
    }
}

/// The running engine and its server.
pub struct Host {
    runtime: Runtime,
    stop: Option<oneshot::Sender<()>>,
    serving: Option<JoinHandle<Result<(), jstream_server::ServerError>>>,
    ws_url: String,
    token: String,
    mcp_url: Option<String>,
    /// The network listener's addresses and certificate fingerprint, with [`Network`].
    /// Opens and closes the network listener while the host runs.
    switch: jstream_server::NetworkSwitch,
    /// The global hotkeys' listener, on Windows, macOS, X11 and Wayland.
    hotkeys: Option<JoinHandle<()>>,
    /// Whether that listener hears wheel chords while another app has the focus.
    global_wheel: bool,
    /// The host's own handle on the engine, let go last in [`Host::stop`], on a thread
    /// it waits for at most [`ENGINE_STOP`], so the engine stops there and not in a
    /// runtime task the runtime's shutdown would abandon.
    engine: Option<Arc<Engine>>,
}

impl Host {
    /// Serves `engine` on `127.0.0.1`, accepting pages from `origin`, and keeps the UI
    /// settings in `ui_settings` (in memory without one). Without `agents` it
    /// listens on a port the OS picks with a new token kept in memory, and serves no
    /// MCP. With them it listens on their port, takes the token from their token file
    /// (`jstream_server::token_file`), and serves MCP. With `network` it keeps devices
    /// paired over the network listener, and opens that listener now if asked; a
    /// listener that can't open is logged, and the host starts without it. It pairs
    /// devices only while that listener is open.
    ///
    /// # Errors
    /// When the runtime can't start, the OS has no randomness for the token, the token
    /// file can't be used, or the server can't bind (with `agents`, a port in use).
    pub fn start(
        engine: Arc<Engine>,
        origin: &str,
        secrets: &Secrets,
        ui_settings: Option<PathBuf>,
        agents: Option<&Agents>,
        network: Option<&Network>,
    ) -> anyhow::Result<Host> {
        let held = Arc::clone(&engine);
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .thread_name("jstream-host")
            .build()
            .context("could not start the async runtime")?;
        let (token, server_token) = match agents {
            None => {
                let token = new_token()?;
                let server_token = Token::new(token.clone())?;
                (token, server_token)
            }
            Some(agents) => {
                let loaded = jstream_server::token_file::load_or_create(&agents.token_file)?;
                (loaded.text, loaded.token)
            }
        };
        secrets.register(&token);
        let mut config = ServerConfig::new(server_token);
        // With agents, the webview gets a token of its own, made now and kept only in
        // memory, so the server can tell it from the agents that read the token file and
        // ask the person before a new one connects.
        let token = match agents {
            None => token,
            Some(agents) => {
                config.bind = SocketAddr::from((Ipv4Addr::LOCALHOST, agents.port));
                config.mcp = true;
                let ui_token = new_token()?;
                secrets.register(&ui_token);
                config.ui_token = Some(Token::new(ui_token.clone())?);
                config.ask_agents = true;
                config.approvals_file = Some(jstream_server::token_file::approvals_file(
                    &agents.token_file,
                ));
                ui_token
            }
        };
        config.extra_origins = vec![origin.to_owned()];
        // The window needs no pairing, so while the network listener is closed the host
        // pairs no device, with or without agents. While it is open, devices on
        // the network pair over it, and the window's pairing panel opens their codes
        // (the server pairs while it is open).
        config.pairing = false;
        if let Some(network) = network {
            config.device_file = Some(network.device_file.clone());
        }
        // The UI settings are still kept, so the window shows the workspace the daemon's
        // browsers do.
        config.ui_settings_file = ui_settings;
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let listening = Arc::clone(&engine);
        let connector: Connector = Arc::new(move || Box::new(engine.connect()));
        let server: Server = runtime
            .block_on(Server::bind(config, connector))
            .with_context(|| match agents {
                Some(agents) => format!(
                    "could not start the engine's server on port {} for agents; another \
                     program (or another JStream) may use it: pass `--port <port>` with \
                     another one",
                    agents.port
                ),
                None => "could not start the engine's server".to_owned(),
            })?;
        let ws_url = server.ws_url();
        let mcp_url = server.mcp_url();
        let switch = server.network_switch();
        if let Some(open) = network.and_then(|network| network.open.clone()) {
            open_network(&runtime, &switch, open);
        }
        #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
        let hotkeys = global_hotkeys(&runtime, &listening, server.ui_settings());
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let hotkeys: Option<(JoinHandle<()>, bool)> = None;
        let (hotkeys, global_wheel) = match hotkeys {
            Some((task, wheel)) => (Some(task), wheel),
            None => (None, false),
        };
        if let (Some(agents), Some(mcp_url)) = (agents, &mcp_url) {
            tracing::info!(
                url = %ws_url,
                mcp = %mcp_url,
                token_file = %agents.token_file.display(),
                "agents may connect (--mcp)"
            );
        }
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = runtime.spawn(server.serve_with_shutdown(async move {
            let _ = stopped.await;
        }));
        tracing::info!(url = %ws_url, "engine serving the webview");
        Ok(Host {
            runtime,
            stop: Some(stop),
            serving: Some(serving),
            ws_url,
            token,
            mcp_url,
            switch,
            hotkeys,
            global_wheel,
            engine: Some(held),
        })
    }

    /// The network listener's addresses and its certificate's SHA-256 fingerprint,
    /// while it is open.
    pub fn network(&self) -> Option<jstream_server::NetworkInfo> {
        self.switch.info()
    }

    /// The switch for the network listener, and the runtime it switches on, for "Allow
    /// devices on my network" to apply while the app runs.
    pub fn network_switch(&self) -> (jstream_server::NetworkSwitch, tokio::runtime::Handle) {
        (self.switch.clone(), self.runtime.handle().clone())
    }

    /// A weak handle on the engine, for a setting the app applies while it runs (the
    /// JTunnel receiver): it never keeps the engine past [`Host::stop`].
    pub fn engine(&self) -> std::sync::Weak<Engine> {
        self.engine.as_ref().map(Arc::downgrade).unwrap_or_default()
    }

    /// The MCP endpoint, `http://127.0.0.1:<port>/mcp`, with `--mcp`.
    pub fn mcp_url(&self) -> Option<&str> {
        self.mcp_url.as_deref()
    }

    /// The WebSocket URL the UI connects to: `ws://127.0.0.1:<port>/api/v1/ws`.
    pub fn ws_url(&self) -> &str {
        &self.ws_url
    }

    /// The WebSocket origin, `ws://127.0.0.1:<port>`, for the UI's `connect-src`.
    pub fn ws_origin(&self) -> String {
        let rest = self.ws_url.strip_prefix("ws://").unwrap_or(&self.ws_url);
        let authority = rest.split('/').next().unwrap_or_default();
        format!("ws://{authority}")
    }

    /// The webview's token, handed only to it and never logged: the control token, kept
    /// only in memory, or with `--mcp` a second token kept only in memory, so the token
    /// file's never reaches the webview and the server asks about the agents that use it.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Whether wheel chords are heard while another app has the focus: a hotkey
    /// listener that hears the wheel runs (Windows, X11). On Wayland, or with no
    /// listener, they are heard only while the page has the focus.
    pub fn global_wheel(&self) -> bool {
        self.global_wheel
    }

    /// Stops the server, closing every connection, then the engine, each step against
    /// its own deadline: at most 3 s, 1 s and 5 s (`SERVER_STOP`, `RUNTIME_STOP`,
    /// `ENGINE_STOP`).
    /// A step past its deadline is logged and left behind, so the app still exits. Each
    /// step logs as it ends, so the log's last `shutdown:` line names the one an exit
    /// waited on (#1564).
    pub fn stop(mut self) {
        let started = Instant::now();
        tracing::info!("shutdown: stopping the engine's server");
        // Lets every global hotkey go first.
        if let Some(hotkeys) = self.hotkeys.take() {
            hotkeys.abort();
        }
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(serving) = self.serving.take() {
            let step = Instant::now();
            let stopped = self
                .runtime
                .block_on(async { tokio::time::timeout(SERVER_STOP, serving).await });
            let ms = millis(step);
            match stopped {
                Ok(Ok(Ok(()))) => tracing::info!(ms, "shutdown: the engine's server stopped"),
                Ok(Ok(Err(error))) => {
                    tracing::warn!(ms, %error, "shutdown: the engine's server failed");
                }
                Ok(Err(error)) => {
                    tracing::warn!(ms, %error, "shutdown: the engine's server task failed");
                }
                Err(_) => tracing::warn!(
                    ms,
                    "shutdown: the engine's server did not stop in time; its connections \
                     are dropped with the runtime"
                ),
            }
        }
        let step = Instant::now();
        self.runtime.shutdown_timeout(RUNTIME_STOP);
        let ms = millis(step);
        if step.elapsed() >= RUNTIME_STOP {
            tracing::warn!(
                ms,
                "shutdown: the server's runtime still had work when its time was up; \
                 going on without it"
            );
        } else {
            tracing::info!(ms, "shutdown: the server's runtime stopped");
        }
        if let Some(engine) = self.engine.take() {
            stop_engine(engine, ENGINE_STOP);
        }
        tracing::info!(ms = millis(started), "shutdown: the host stopped");
    }
}

/// Lets go of the host's handle on `engine` on a thread of its own, and waits at most
/// `deadline` for it. The last handle's drop stops the engine: its pipeline joins its
/// threads, its captures close their devices and its browser backend waits for its
/// helper. Another handle still held (a session the runtime abandoned) keeps it running
/// until that one goes, which is logged.
fn stop_engine(engine: Arc<Engine>, deadline: Duration) {
    let others = (Arc::strong_count(&engine) - 1) + (engine.handles() - 1);
    if others > 0 {
        tracing::warn!(
            others,
            "shutdown: the engine is still held elsewhere; it stops when the last handle goes"
        );
    } else {
        tracing::info!("shutdown: stopping the engine");
    }
    match finish_within("jstream-engine-stop", deadline, move || drop(engine)) {
        Some(took) => tracing::info!(
            ms = u64::try_from(took.as_millis()).unwrap_or(u64::MAX),
            "shutdown: the engine stopped"
        ),
        None => tracing::warn!(
            ms = u64::try_from(deadline.as_millis()).unwrap_or(u64::MAX),
            "shutdown: the engine did not stop in time; the app exits without waiting for \
             it (the engine's last lines above say what it was waiting for)"
        ),
    }
}

/// Runs `work` on a new thread named `name` and waits at most `deadline` for it:
/// how long it took, or `None` when it is still running at the deadline (it is left to
/// run) or panicked. With no thread to be had, it runs here, without the deadline.
fn finish_within(
    name: &str,
    deadline: Duration,
    work: impl FnOnce() + Send + 'static,
) -> Option<Duration> {
    let started = Instant::now();
    let (done, finished) = std::sync::mpsc::channel();
    let work = std::sync::Arc::new(std::sync::Mutex::new(Some(work)));
    let theirs = std::sync::Arc::clone(&work);
    let spawned = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let taken = theirs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(work) = taken {
                work();
            }
            let _ = done.send(());
        });
    match spawned {
        Ok(_) => finished
            .recv_timeout(deadline)
            .ok()
            .map(|()| started.elapsed()),
        Err(error) => {
            tracing::warn!(%error, thread = name, "shutdown: no thread to stop on; stopping here");
            let taken = work
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(work) = taken {
                work();
            }
            Some(started.elapsed())
        }
    }
}

/// Milliseconds since `start`, for the shutdown log.
fn millis(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// Starts the global hotkeys (`crate::hotkeys`) on `runtime`: the
/// OS listener ([`hotkey_listener`]) and a session on `engine` that keeps it in step with
/// the bindings and the `hotkeys.global` UI setting, and whether the listener hears
/// wheel chords. `None`, logged, when the listener can't start: the page still hears
/// hotkeys while it has the focus.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn global_hotkeys(
    runtime: &Runtime,
    engine: &Arc<Engine>,
    settings: jstream_server::UiSettingsView,
) -> Option<(JoinHandle<()>, bool)> {
    use crate::hotkeys::{self, GLOBAL_KEY, Switch};

    let (press, presses) = tokio::sync::mpsc::unbounded_channel();
    let listener = match hotkey_listener(Box::new(move |chord| {
        let _ = press.send(chord.to_owned());
    })) {
        Ok(listener) => listener,
        Err(error) => {
            tracing::warn!(
                %error,
                "global hotkeys are off: hotkeys are heard only while JStream has the focus"
            );
            return None;
        }
    };
    let wheel = listener.hears_wheel();
    tracing::info!(
        wheel,
        "global hotkeys can be heard while another app has the focus"
    );
    let switch = Switch {
        changes: settings.changes(),
        on: Box::new(move || hotkeys::global_on(settings.get(GLOBAL_KEY).as_ref())),
    };
    let session = engine.connect();
    let task = runtime.spawn(async move {
        if let Err(error) = hotkeys::run(session, listener, switch, presses).await {
            tracing::warn!(%error, "global hotkeys stopped");
        }
    });
    Some((task, wheel))
}

/// What a global hotkey listener calls with each chord pressed.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
type OnPress = Box<dyn Fn(&str) + Send>;

/// Windows' listener: `RegisterHotKey` on its own thread, and a low-level mouse hook there
/// while a wheel chord is set.
#[cfg(windows)]
fn hotkey_listener(on_press: OnPress) -> Result<Arc<dyn crate::hotkeys::Registrar>, String> {
    use jstream_platform_windows::GlobalHotkeys;

    struct Windows(GlobalHotkeys);
    impl crate::hotkeys::Registrar for Windows {
        fn set(&self, chords: Vec<String>) -> Vec<(String, String)> {
            self.0.set(chords)
        }
        fn hears_wheel(&self) -> bool {
            true
        }
    }

    GlobalHotkeys::start(on_press)
        .map(|listener| Arc::new(Windows(listener)) as Arc<dyn crate::hotkeys::Registrar>)
        .map_err(|error| error.to_string())
}

/// macOS's listener: Carbon hotkeys on the main thread, and a Quartz event tap on its own
/// thread while a wheel chord is set. The tap needs the Accessibility permission, asked
/// for at the first wheel chord; without it wheel chords are heard only while JStream has
/// the focus, and `set` says so.
#[cfg(target_os = "macos")]
fn hotkey_listener(on_press: OnPress) -> Result<Arc<dyn crate::hotkeys::Registrar>, String> {
    use jstream_platform_macos::GlobalHotkeys;

    struct Macos(GlobalHotkeys);
    impl crate::hotkeys::Registrar for Macos {
        fn set(&self, chords: Vec<String>) -> Vec<(String, String)> {
            self.0.set(chords)
        }
        fn hears_wheel(&self) -> bool {
            true
        }
    }

    GlobalHotkeys::start(on_press)
        .map(|listener| Arc::new(Macos(listener)) as Arc<dyn crate::hotkeys::Registrar>)
        .map_err(|error| error.to_string())
}

/// Linux's listener: X11 key and wheel grabs on their own connection, on an X11 session,
/// and the GlobalShortcuts portal on a Wayland one ([`wayland_listener`]).
#[cfg(target_os = "linux")]
fn hotkey_listener(on_press: OnPress) -> Result<Arc<dyn crate::hotkeys::Registrar>, String> {
    use jstream_platform_linux::{GlobalHotkeys, Session, SessionKind};

    struct X11(GlobalHotkeys);
    impl crate::hotkeys::Registrar for X11 {
        fn set(&self, chords: Vec<String>) -> Vec<(String, String)> {
            self.0.set(chords)
        }
        fn hears_wheel(&self) -> bool {
            true
        }
    }

    match Session::from_env().kind {
        SessionKind::X11 => GlobalHotkeys::start(on_press)
            .map(|listener| Arc::new(X11(listener)) as Arc<dyn crate::hotkeys::Registrar>)
            .map_err(|error| error.to_string()),
        SessionKind::Wayland => wayland_listener(on_press),
        SessionKind::Headless => Err("there is no graphical session".into()),
    }
}

/// Wayland's listener: the GlobalShortcuts portal, which shows the desktop's own
/// confirmation when chords are bound. It takes keys only: wheel chords are heard only
/// while JStream has the focus.
#[cfg(target_os = "linux")]
fn wayland_listener(on_press: OnPress) -> Result<Arc<dyn crate::hotkeys::Registrar>, String> {
    use jstream_platform_linux::{PortalHotkeyEvent, PortalHotkeys};

    struct Wayland(PortalHotkeys);
    impl crate::hotkeys::Registrar for Wayland {
        fn set(&self, chords: Vec<String>) -> Vec<(String, String)> {
            self.0.set(chords)
        }
    }

    PortalHotkeys::start(move |event| match event {
        PortalHotkeyEvent::Pressed(chord) => on_press(chord),
        PortalHotkeyEvent::Bound(count) => {
            tracing::info!(
                count,
                "the desktop bound the global hotkeys (GlobalShortcuts portal)"
            );
        }
        PortalHotkeyEvent::NotBound(error) => tracing::warn!(
            %error,
            "the desktop didn't bind the global hotkeys: they are heard only while JStream \
             has the focus"
        ),
        PortalHotkeyEvent::Stopped(error) => {
            tracing::warn!(%error, "the global hotkeys' portal connection broke");
        }
    })
    .map(|listener| Arc::new(Wayland(listener)) as Arc<dyn crate::hotkeys::Registrar>)
    .map_err(|error| format!("the GlobalShortcuts portal: {error}"))
}

/// A new control token: 32 random bytes from the OS, as lowercase hex, which is valid
/// both in an `Authorization` header and as a WebSocket subprotocol name.
fn new_token() -> anyhow::Result<String> {
    let mut bytes = [0_u8; 32];
    getrandom::fill(&mut bytes)
        .map_err(|error| anyhow::anyhow!("the OS has no randomness for the token: {error}"))?;
    Ok(bytes.iter().fold(String::with_capacity(64), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// The engine the app runs: the project opened most recently, or else the
/// collection in `collection` (created the first time, holding only the four sample
/// labels), saved on every change, with `audit` recording every batch and action, and the
/// recent list kept in `data`.
///
/// On Windows it is live, as the daemon's is: the OS backends, stream keys in
/// Credential Manager, and RTMP(S) publishing on `output.start`, plus the virtual
/// camera (`WindowsVcam`) unless `vcam` is false (`--no-vcam`). With the `cef` feature
/// it also opens browser sources' pages, keeping CEF's cache and log under `data`
/// (`browser::backend`). On 64-bit Linux it is live the same way on the Linux backends
/// (`linux_backends`), with stream keys in the Secret Service, else its `0600` file,
/// the virtual camera on a v4l2loopback device (`LoopbackVcam`)
/// unless `vcam` is false, and browser sources with the `cef` feature as on Windows.
/// On macOS it is live the same way on the backends the
/// daemon uses there (`macos_backends`), with stream keys in the Keychain and no virtual
/// camera, and with the `cef` feature browser sources from the helper in the app bundle.
/// Elsewhere there are no backends yet. Either way it
/// watches the effect packs in `data`'s `effects` folder (`Engine::watch_effect_packs`)
/// and starts the engine's stats heartbeat, and where it is live each `stats.tick`
/// carries the process's CPU time.
///
/// # Errors
/// When the collection file can't be read, loaded or created, and where it is live when
/// a backend can't be created (the QPC clock on Windows; on Linux neither PipeWire nor
/// ALSA, or no config folder for the key store; on macOS the Mach clock, or a release
/// below the floor).
pub fn engine(
    collection: &Path,
    data: &Path,
    audit: Arc<dyn AuditSink>,
    vcam: bool,
    secrets: &Secrets,
) -> anyhow::Result<Arc<Engine>> {
    let engine = startup_collection(collection, data, &audit)?;
    #[cfg(windows)]
    let engine = {
        let backends = windows_backends(vcam)?;
        #[cfg(feature = "cef")]
        let browser = crate::browser::backend(data, Arc::clone(&backends.clock));
        let keys: Arc<dyn StreamKeyStore> = Arc::new(jstream_platform_windows::WindowsCredentials);
        let engine = live(engine, backends, keys, secrets);
        #[cfg(feature = "cef")]
        let engine = match browser {
            Some(browser) => engine.with_browser(browser),
            None => engine,
        };
        handled(engine)
    };
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    let engine = {
        // The v4l2loopback camera, unless `--no-vcam` turned it off.
        let mut backends = linux_backends(data)?;
        if !vcam {
            backends.vcam = None;
        }
        // Browser sources through the helper beside the app.
        #[cfg(feature = "cef")]
        let browser = crate::browser::backend(data, Arc::clone(&backends.clock));
        let engine = live(engine, backends, linux_keys(data)?, secrets);
        #[cfg(feature = "cef")]
        let engine = match browser {
            Some(browser) => engine.with_browser(browser),
            None => engine,
        };
        handled(engine)
    };
    #[cfg(target_os = "macos")]
    let engine = {
        // No virtual camera on macOS yet, so `--no-vcam` changes nothing.
        let _ = vcam;
        let keys: Arc<dyn StreamKeyStore> = Arc::new(jstream_platform_macos::MacosKeychain);
        let backends = macos_backends()?;
        // Browser sources from the helper in the app bundle; pages paint in
        // software and hand the engine CPU frames, so they need no device.
        #[cfg(feature = "cef")]
        let browser = crate::browser::backend(data, Arc::clone(&backends.clock));
        let engine = live(engine, backends, keys, secrets);
        #[cfg(feature = "cef")]
        let engine = match browser {
            Some(browser) => engine.with_browser(browser),
            None => engine,
        };
        handled(engine)
    };
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64")
    )))]
    let engine = {
        let _ = (vcam, secrets);
        Arc::new(engine)
    };
    engine.watch_effect_packs(data.join(jstream_platform::paths::EFFECTS_DIR));
    // CLAP audio plugins, as the daemon hosts them: without this the app's
    // Settings › Audio plugins said "This engine doesn't host CLAP plugins".
    #[cfg(windows)]
    scan_clap_plugins(&engine);
    #[cfg(not(windows))]
    engine.set_clap_unavailable("CLAP audio plugins are available on Windows.");
    // `stats.tick`'s load: the process's CPU time, and a tick a second while idle.
    #[cfg(windows)]
    engine.set_process_cpu(Arc::new(jstream_platform_windows::WindowsProcessCpu));
    // And how busy the process keeps the GPU (protocol 0.216), where Windows keeps the
    // `GPU Engine` counters; other hosts leave it out.
    #[cfg(windows)]
    if let Some(gpu) = jstream_platform_windows::WindowsProcessGpu::new() {
        engine.set_process_gpu(Arc::new(gpu));
    }
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    engine.set_process_cpu(Arc::new(jstream_platform_linux::LinuxProcessCpu));
    #[cfg(target_os = "macos")]
    engine.set_process_cpu(Arc::new(jstream_platform_macos::MacosProcessCpu));
    // `profile.get`'s threads.
    #[cfg(windows)]
    engine.set_thread_cpu(Arc::new(jstream_platform_windows::WindowsThreadCpu));
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    engine.set_thread_cpu(Arc::new(jstream_platform_linux::LinuxThreadCpu));
    #[cfg(target_os = "macos")]
    engine.set_thread_cpu(Arc::new(jstream_platform_macos::MacosThreadCpu));
    // The render and mixer threads' MMCSS tasks.
    #[cfg(windows)]
    engine.set_thread_priority(Arc::new(jstream_platform_windows::WindowsThreadPriority));
    engine.start_stats_heartbeat();
    Ok(engine)
}

/// Scans the CLAP plugins on a worker thread, so they appear in `kind.list` as audio
/// filter kinds once found, as `jstream-daemon` does. Each plugin file gets
/// its own short-lived `jstream-plugin-host.exe` from beside the app; the engine keeps
/// the hosts for `plugin.clap_rescan`.
#[cfg(windows)]
fn scan_clap_plugins(engine: &Arc<Engine>) {
    let hosts: Arc<dyn jstream_platform::PluginHosts> =
        match jstream_platform_windows::WindowsPluginHosts::new() {
            Ok(hosts) => Arc::new(hosts),
            Err(e) => {
                tracing::warn!(error = %e, "CLAP plugins are unavailable");
                engine.set_clap_unavailable(format!("the plugin host couldn't be set up: {e}"));
                return;
            }
        };
    let engine = Arc::clone(engine);
    let spawned = std::thread::Builder::new()
        .name("jstream-clap-scan".into())
        .spawn(move || engine.scan_clap_plugins(hosts));
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "could not start the CLAP plugin scan");
    }
}

/// What the app tells the UI about its virtual camera.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VcamStatus {
    /// The administrators-only copy is registered and has the content of the DLL
    /// beside the exe: a `virtual_cam` output can start.
    Registered,
    /// Not registered, or the registration couldn't be read: the optional
    /// `jstream-daemon --register-vcam` registers it.
    NotRegistered,
    /// Registered, but not for a current copy of the DLL beside the exe: an update
    /// changed it, or an older JStream registered its own folder.
    /// Registering again is optional.
    Outdated,
    /// Turned off with `--no-vcam`: the engine has no camera.
    Off,
    /// Nothing to report before a start: no virtual camera on this platform, or on
    /// Linux one that looks for its v4l2loopback device only when it starts, and is
    /// refused then with how to load the module.
    Unavailable,
}

impl VcamStatus {
    /// The value the bootstrap script hands the UI (`jstream-ui`'s `Vcam::from_host`).
    pub fn as_str(self) -> &'static str {
        match self {
            VcamStatus::Registered => "registered",
            VcamStatus::NotRegistered => "not_registered",
            VcamStatus::Outdated => "outdated",
            VcamStatus::Off => "off",
            VcamStatus::Unavailable => "unavailable",
        }
    }
}

/// The virtual camera's status: off when `enabled` is false, else on Windows whether
/// the registered copy has the content of the DLL beside the exe (`exe_dir`), read
/// with no elevation. It only reports: it never registers or prompts.
pub fn vcam_status(exe_dir: Option<&Path>, enabled: bool) -> VcamStatus {
    if !enabled {
        return VcamStatus::Off;
    }
    #[cfg(windows)]
    {
        use jstream_platform_windows::{VCAM_DLL, VcamRegistration, vcam_registration};
        let Some(dll) = exe_dir.map(|dir| dir.join(VCAM_DLL)) else {
            return VcamStatus::NotRegistered;
        };
        match vcam_registration(&dll) {
            Ok(VcamRegistration::Current { .. }) => VcamStatus::Registered,
            Ok(VcamRegistration::Missing) => VcamStatus::NotRegistered,
            Ok(VcamRegistration::Outdated { registered, why }) => {
                tracing::warn!(
                    registered = %registered.display(),
                    ?why,
                    "the virtual camera's registration is not a current copy of this \
                     app's DLL; registering again (`jstream-daemon --register-vcam`) is \
                     optional"
                );
                VcamStatus::Outdated
            }
            Err(error) => {
                tracing::warn!(%error, "could not read the virtual camera's registration");
                VcamStatus::NotRegistered
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = exe_dir;
        VcamStatus::Unavailable
    }
}

/// The Windows backends, as the daemon creates them, plus the virtual camera when
/// `vcam` is true. Creating them opens no device: the camera checks its registration
/// and opens only on `output.start`.
#[cfg(windows)]
fn windows_backends(vcam: bool) -> anyhow::Result<Backends> {
    use jstream_platform_windows::{
        MfCodecs, MfVideoDevices, QpcClock, WasapiAudio, WgcCapture, WindowsGpu, WindowsVcam,
    };
    Ok(Backends {
        clock: Arc::new(QpcClock::new().context("could not open the QPC media clock")?),
        capture: Arc::new(WgcCapture::new()),
        video_devices: Arc::new(MfVideoDevices::new()),
        audio: Arc::new(WasapiAudio::new()),
        codecs: Arc::new(MfCodecs::new()),
        gpu: Arc::new(WindowsGpu::new()),
        vcam: vcam.then(|| Box::new(WindowsVcam::new()) as Box<dyn jstream_platform::VcamSink>),
        media: Arc::new(isolated_media()?),
    })
}

/// Makes `engine` live on `backends`, with `keys` (Credential Manager on Windows, the
/// Secret Service or its fallback file on Linux, the Keychain on macOS) behind [`Redacting`], registering each
/// with `secrets`, and a publish opener that connects RTMP(S). The opener holds the
/// engine weakly, so [`handled`] gives it the engine once it is shared, and the engine
/// still drops when the server lets go of it. The same wiring as the daemon's
/// `live::live` (apps/jstream-daemon/src/live.rs), whose tests cover the opener.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
fn live(
    engine: Engine,
    backends: Backends,
    keys: Arc<dyn StreamKeyStore>,
    secrets: &Secrets,
) -> Live {
    // Behind `Redacting`, so each key is registered with the crash reports' redaction
    // as it is stored or read (#353).
    let keys: Arc<dyn StreamKeyStore> = Arc::new(Redacting::new(secrets.clone(), keys));
    let handle = Arc::new(OnceLock::new());
    let engine = engine
        .with_key_store(Arc::clone(&keys))
        .with_backends(backends)
        .with_publish_opener(opener(Arc::clone(&handle), keys));
    Live { engine, handle }
}

/// A live engine whose publish opener doesn't have it yet: [`handled`] shares it and
/// hands the opener its weak handle.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
struct Live {
    engine: Engine,
    handle: Arc<OnceLock<Weak<Engine>>>,
}

#[cfg(all(
    any(
        windows,
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64")
    ),
    feature = "cef"
))]
impl Live {
    /// The engine with `browser` for browser sources.
    fn with_browser(self, browser: Arc<dyn jstream_browser::BrowserBackend>) -> Self {
        Self {
            engine: self.engine.with_browser(browser),
            handle: self.handle,
        }
    }
}

/// Shares `live`'s engine and gives its opener the handle.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
fn handled(live: Live) -> Arc<Engine> {
    let engine = Arc::new(live.engine);
    // The cell is new, so this is its only value.
    let _ = live.handle.set(Arc::downgrade(&engine));
    engine
}

/// The macOS backends, as the daemon creates them (its `macos_backends`): the Mach
/// clock, ScreenCaptureKit capture, AVFoundation webcams and media files, Core Audio,
/// VideoToolbox and AudioToolbox codecs, and the Metal GPU interop (`MetalGpu`), whose
/// device the engine composites on, capture delivers GPU frames to and VideoToolbox
/// encodes from. There is no virtual camera. Creating them opens no device:
/// capture, webcams and audio check the release floor, and ask for their permissions
/// only when a pipeline first uses them.
#[cfg(target_os = "macos")]
fn macos_backends() -> anyhow::Result<Backends> {
    use jstream_platform_macos::{
        AvFoundationVideoDevices, CoreAudioIo, MachClock, MetalGpu, ScreenCaptureKitCapture,
        VideoToolboxCodecs,
    };
    Ok(Backends {
        clock: Arc::new(MachClock::new().context("could not open the Mach media clock")?),
        capture: Arc::new(
            ScreenCaptureKitCapture::new().context("could not open ScreenCaptureKit capture")?,
        ),
        video_devices: Arc::new(
            AvFoundationVideoDevices::new().context("could not open AVFoundation webcams")?,
        ),
        audio: Arc::new(CoreAudioIo::new().context("could not open Core Audio")?),
        codecs: Arc::new(VideoToolboxCodecs::new()),
        gpu: Arc::new(MetalGpu::new()),
        media: Arc::new(isolated_media()?),
        vcam: None,
    })
}

/// The Linux backends, as the daemon builds them (its `serve.rs`): ScreenCast
/// portal capture with its restore tokens in `data`'s `capture-tokens` folder, V4L2
/// webcams, PipeWire audio (else ALSA, logged), VA-API and OpenH264 encoding, and the
/// Vulkan GPU interop. Media files play as far as the platform's decoders are built
/// (`LinuxMediaDecoders`, in a host process: [`isolated_media`]), and the virtual camera is `LoopbackVcam`, which
/// looks for its v4l2loopback device only when it starts. Creating them opens no device.
///
/// # Errors
/// When neither PipeWire nor ALSA can be used, or the media clock can't be read.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn linux_backends(data: &Path) -> anyhow::Result<Backends> {
    use jstream_platform_linux::{LinuxBackends, LinuxGpu, Session};
    let session = Session::from_env();
    let set = LinuxBackends::new(session.clone(), Some(data.join(CAPTURE_TOKEN_DIR)))
        .context("could not open the Linux backends")?;
    tracing::info!(
        session = ?session.kind,
        tier = ?session.tier(),
        audio = ?set.audio_backend,
        "Linux backends"
    );
    // The software device is a Vulkan driver (lavapipe), which a fresh install may lack.
    if let Some(warning) = jstream_core::no_adapter_warning() {
        tracing::warn!("{warning}");
    }
    if let Some(error) = &set.pipewire_unavailable {
        tracing::warn!(
            %error,
            "PipeWire is unavailable, so audio uses ALSA: no desktop or application audio"
        );
    }
    Ok(set.into_backends(Arc::new(LinuxGpu::new()), Arc::new(isolated_media()?)))
}

/// The folder in the data folder that keeps the ScreenCast portal's restore tokens, the
/// daemon's too.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
const CAPTURE_TOKEN_DIR: &str = "capture-tokens";

/// The stream key store on Linux, the daemon's: the Secret Service, else
/// `secrets` in the config folder, `0600`, with a warning logged while that
/// file holds a secret. Keyring only ([`keyring_only`] in `data`), it never writes a
/// secret to that file.
///
/// # Errors
/// When there is no config folder (no absolute `XDG_CONFIG_HOME` or `HOME`).
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn linux_keys(data: &Path) -> anyhow::Result<Arc<dyn StreamKeyStore>> {
    use jstream_platform_linux::LinuxSecrets;
    let dir = LinuxSecrets::config_dir().context(
        "could not find the config folder for the stream key store's fallback file \
         (no absolute XDG_CONFIG_HOME or HOME)",
    )?;
    let keys = LinuxSecrets::new(dir).keyring_only(keyring_only(data));
    match keys.fallback_warning() {
        Ok(Some(warning)) => tracing::warn!("{warning}"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "could not check the stream key store"),
    }
    Ok(Arc::new(keys))
}

/// The project file the app falls back on at startup: `default`, in the
/// person's Documents folder, once the collection file the app used before, `legacy` in
/// the data folder, has moved there. It moves the first time the app starts with
/// `legacy` there and nothing at `default`: the move is a save as made by the engine
/// ([`Engine::move_collection_file`]), so asset references keep naming the same files
/// and each stream key moves to the new path's scope, and the recent list names
/// `default` where it named `legacy`. A move that fails is logged and the app keeps
/// `legacy` for this start; the next start tries again. When `default` is `legacy` (a
/// portable app, or no Documents folder) nothing moves.
pub fn startup_project(default: &Path, legacy: &Path, data: &Path, secrets: &Secrets) -> PathBuf {
    startup_project_with(default, legacy, data, || moving_keys(secrets, data))
}

/// [`startup_project`], taking the stream keys through the store `keys` opens, which it
/// calls only when there is something to move.
fn startup_project_with(
    default: &Path,
    legacy: &Path,
    data: &Path,
    keys: impl FnOnce() -> anyhow::Result<Option<Arc<dyn jstream_platform::StreamKeyStore>>>,
) -> PathBuf {
    if default == legacy {
        return default.to_path_buf();
    }
    if !legacy.is_file() || default.exists() {
        // A first start makes the default project's folder, where the engine creates
        // the file; a folder that can't be made leaves the data folder's file for now.
        return match default.parent().map(std::fs::create_dir_all) {
            Some(Err(error)) => {
                tracing::warn!(
                    folder = ?default.parent().map(Path::display),
                    %error,
                    "could not make the default project's folder; the project stays in the data folder for now"
                );
                legacy.to_path_buf()
            }
            _ => default.to_path_buf(),
        };
    }
    match move_project(legacy, default, data, keys) {
        Ok(renamed) => {
            tracing::info!(
                from = %legacy.display(),
                to = %default.display(),
                kept = ?renamed.as_deref().map(Path::display),
                "moved the default project to the Documents folder"
            );
            default.to_path_buf()
        }
        Err(error) => {
            tracing::warn!(
                error = format!("{error:#}"),
                "could not move the default project to the Documents folder; it stays in the data folder for now"
            );
            legacy.to_path_buf()
        }
    }
}

/// [`startup_project`]'s move, on an engine of its own that holds only the collection
/// and the stream key store, before the app's engine starts. Returns where the old file
/// was kept, renamed.
fn move_project(
    legacy: &Path,
    default: &Path,
    data: &Path,
    keys: impl FnOnce() -> anyhow::Result<Option<Arc<dyn jstream_platform::StreamKeyStore>>>,
) -> anyhow::Result<Option<PathBuf>> {
    if let Some(folder) = default.parent() {
        std::fs::create_dir_all(folder)
            .with_context(|| format!("could not create `{}`", folder.display()))?;
    }
    let engine = Engine::new()
        .with_collection_file(legacy)
        .context("could not open the collection")?;
    let engine = match keys()? {
        Some(keys) => engine.with_key_store(keys),
        None => engine,
    };
    let renamed = engine
        .move_collection_file(default)
        .map_err(|error| anyhow::anyhow!("{error}"))?;
    jstream_core::rename_recent_collection(
        &data.join(jstream_platform::paths::RECENT_COLLECTIONS_FILE),
        legacy,
        default,
    );
    Ok(renamed)
}

/// The stream key store a move takes the keys through: the one the app's engine gets,
/// behind the crash reports' redaction, or none where the app keeps no keys.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
fn moving_keys(secrets: &Secrets, data: &Path) -> anyhow::Result<Option<Arc<dyn StreamKeyStore>>> {
    // Only Linux's store has a keyring-only setting.
    #[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
    let _ = data;
    #[cfg(windows)]
    let keys: Arc<dyn StreamKeyStore> = Arc::new(jstream_platform_windows::WindowsCredentials);
    #[cfg(target_os = "macos")]
    let keys: Arc<dyn StreamKeyStore> = Arc::new(jstream_platform_macos::MacosKeychain);
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    let keys = linux_keys(data)?;
    Ok(Some(Arc::new(Redacting::new(secrets.clone(), keys))))
}

/// The stream key store a move takes the keys through: none where the app keeps no keys.
#[cfg(not(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
)))]
fn moving_keys(
    _secrets: &Secrets,
    _data: &Path,
) -> anyhow::Result<Option<Arc<dyn jstream_platform::StreamKeyStore>>> {
    Ok(None)
}

/// The engine with the collection it starts on: the most recent project in the recent
/// list if it still loads, else `default`, which is created when missing.
/// A recent project that doesn't load is logged and skipped, so a moved or broken file
/// never keeps the app from starting.
fn startup_collection(
    default: &Path,
    data: &Path,
    audit: &Arc<dyn AuditSink>,
) -> anyhow::Result<Engine> {
    let recent = data.join(jstream_platform::paths::RECENT_COLLECTIONS_FILE);
    let warm = data.join(jstream_platform::paths::WARM_SCENES_FILE);
    let rendering = data.join(jstream_platform::paths::RENDERING_FILE);
    let last_recording = data.join(jstream_platform::paths::LAST_RECORDING_FILE);
    // Unsaved changes wait here for File › Save.
    let recovery = data.join(jstream_platform::paths::RECOVERY_DIR);
    // The engine's own recordings folder: `JStream` in the person's Videos.
    let recordings = crate::folders::user_folder(jstream_platform::paths::UserFolder::Videos)
        .map(|videos| videos.join(jstream_platform::paths::RECORDINGS_DIR));
    let engine = || {
        let engine = Engine::new()
            .with_audit(Arc::clone(audit))
            .with_warm_file(&warm)
            .with_rendering_file(&rendering)
            .with_last_recording_file(&last_recording)
            .with_recovery_folder(&recovery);
        match &recordings {
            Some(folder) => engine.with_recordings_folder(folder),
            None => engine,
        }
    };
    if let Some(last) = jstream_core::recent_collections(&recent).into_iter().next()
        && last.is_file()
    {
        match engine().with_collection_file(&last) {
            Ok(engine) => return Ok(engine.with_recent_collections(recent)),
            Err(error) => tracing::warn!(
                error = format!("{error:#}"),
                "the most recent project did not open; opening the default collection"
            ),
        }
    }
    Ok(engine()
        .with_collection_file(default)
        .context("could not open the collection")?
        .with_recent_collections(recent))
}

/// On each `output.start`: the output's server URL from the collection, its key from
/// `keys`, then `connect_rtmp`. No reason carries the key (R-SEC-001).
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
fn opener(engine: Arc<OnceLock<Weak<Engine>>>, keys: Arc<dyn StreamKeyStore>) -> OpenPublish {
    Arc::new(move |output_id: &OutputId| {
        let engine = engine
            .get()
            .and_then(Weak::upgrade)
            .ok_or_else(|| PublishError::new("the engine is shutting down"))?;
        let kind = engine.output_kind(output_id);
        // The key's name in this project; no strong handle is kept while
        // the opener connects.
        let key_name = engine.stream_key_name(output_id);
        drop(engine);
        let url = match kind {
            Some(OutputKind::Rtmp {
                target: RtmpTarget::Generic { url },
            }) => url,
            Some(_) => {
                return Err(PublishError::new(format!(
                    "output `{output_id}` is of a kind the app can't publish yet"
                )));
            }
            None => {
                return Err(PublishError::new(format!(
                    "output `{output_id}` has no target: create it with `output.create`"
                )));
            }
        };
        let key: Secret = keys
            .get(&key_name)
            .map_err(|error| PublishError::new(format!("could not read the stream key: {error}")))?
            .ok_or_else(|| {
                PublishError::new(format!(
                    "output `{output_id}` has no stream key: set one in its settings"
                ))
            })?;
        let publish: Box<dyn LivePublish> =
            Box::new(jstream_core::connect_rtmp(&url, key.expose())?);
        Ok(publish)
    })
}

/// The media-file decoders the engine uses: the platform's own, run in a host process
/// per open file (the app's executable again, which [`media_host`] serves), so a crafted
/// file never reaches the process holding the keys and the token.
///
/// # Errors
/// The OS can't say where the app's executable is.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
fn isolated_media() -> anyhow::Result<jstream_platform::media_host::IsolatedMediaDecoders> {
    let hosts = jstream_platform::media_host::IsolatedMediaDecoders::of_this_exe()
        .context("could not find the app's executable to decode media files in")?;
    // On Windows a host is confined as it starts, in an app container.
    #[cfg(windows)]
    let hosts = hosts.with_launcher(std::sync::Arc::new(
        jstream_platform_windows::AppContainerHosts::new()
            .context("could not set up the media-file hosts' app container")?,
    ));
    Ok(hosts)
}

/// Runs this process as a media-file host (`main` calls it first when
/// [`jstream_platform::media_host::is_host`]): serves one file with the platform's own
/// decoders on standard input and a copy of standard output, and exits. It first moves its replies
/// off standard output (`take_reply_channel`), and confines itself before it opens the
/// file (`confine_media_host`).
#[must_use]
pub fn media_host() -> std::process::ExitCode {
    // Before anything else runs, so nothing printed lands in a reply.
    #[cfg(windows)]
    let reply = jstream_platform_windows::take_reply_channel();
    #[cfg(windows)]
    let code = jstream_platform::media_host::run_host_confined(
        &jstream_platform_windows::InheritedFileDecoders::from_env(),
        &jstream_platform_windows::confine_media_host,
        reply,
    );
    // Before anything else runs, so nothing printed lands in a reply.
    #[cfg(target_os = "macos")]
    let reply = jstream_platform_macos::take_reply_channel();
    #[cfg(target_os = "macos")]
    let code = jstream_platform::media_host::run_host_confined(
        &jstream_platform_macos::AvMediaDecoders::new(),
        &jstream_platform_macos::confine_media_host,
        reply,
    );
    // Before anything else runs, so nothing printed lands in a reply.
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    let reply = jstream_platform_linux::take_reply_channel();
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    let code = jstream_platform::media_host::run_host_confined(
        &jstream_platform_linux::LinuxMediaDecoders,
        &jstream_platform_linux::confine_media_host,
        reply,
    );
    // No platform decoders here, so the engine never starts a host.
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64")
    )))]
    let code = std::process::ExitCode::FAILURE;
    code
}

#[cfg(test)]
mod tests {
    use super::{
        Agents, Host, Network, VcamStatus, engine, finish_within, new_token, startup_project_with,
        vcam_status,
    };
    use crate::ui::ORIGIN;
    use jstream_control::protocol::{Hello, PROTOCOL_VERSION};
    use jstream_control::{Control, WsConfig, WsControl};
    use jstream_core::AuditMemory;
    use jstream_crash::Secrets;
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::sync::Arc;

    /// Keyring only is off unless `secrets.json` says `"keyring_only": true`; a missing
    /// file, other JSON or text that isn't JSON leaves it off.
    #[test]
    fn keyring_only_is_off_unless_the_file_turns_it_on() {
        let data =
            std::env::temp_dir().join(format!("jstream-desktop-keyring-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        std::fs::create_dir_all(&data).expect("a scratch folder");
        assert!(!super::keyring_only(&data), "no file");
        let file = data.join(super::SECRETS_FILE);
        for (text, on) in [
            (r#"{"keyring_only": true}"#, true),
            (r#"{"keyring_only": false}"#, false),
            (r#"{"keyring_only": "yes"}"#, false),
            ("{}", false),
            ("not json", false),
        ] {
            std::fs::write(&file, text).expect("written");
            assert_eq!(super::keyring_only(&data), on, "{text}");
        }
        let _ = std::fs::remove_dir_all(&data);
    }

    /// A shutdown step past its deadline is left behind, so stopping returns at the
    /// deadline and not when the step ends (#1564); one that ends in time says how long
    /// it took.
    #[test]
    fn a_shutdown_step_past_its_deadline_is_left_behind() {
        use std::time::{Duration, Instant};
        let (release, held) = std::sync::mpsc::channel::<()>();
        let started = Instant::now();
        let finished = finish_within("test-stuck-step", Duration::from_millis(100), move || {
            let _ = held.recv_timeout(Duration::from_secs(30));
        });
        assert_eq!(finished, None);
        assert!(started.elapsed() < Duration::from_secs(10));
        drop(release);
        let quick = finish_within("test-quick-step", Duration::from_secs(10), || {});
        assert!(quick.is_some_and(|took| took < Duration::from_secs(10)));
        // A step that panics hasn't finished.
        let panicked = finish_within("test-panicking-step", Duration::from_secs(10), || {
            panic!("the step failed");
        });
        assert_eq!(panicked, None);
    }

    /// Stopping the host stops the engine: its own handle is the last one once the
    /// server has closed every session, and it returns well inside its deadlines.
    #[test]
    fn stopping_the_host_lets_the_engine_go() {
        use std::time::{Duration, Instant};
        // A data folder of its own: one shared with another test shares its list of
        // recent projects, and so the collection that test's engine opens.
        let scratch =
            std::env::temp_dir().join(format!("jstream-desktop-stop-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap_or_else(|e| panic!("{e}"));
        let engine = engine(
            &scratch.join("collection.json"),
            &scratch,
            Arc::new(AuditMemory::new()),
            false,
            &Secrets::new(),
        )
        .unwrap_or_else(|e| panic!("an engine: {e:#}"));
        let weak = Arc::downgrade(&engine);
        let host = Host::start(engine, ORIGIN, &Secrets::new(), None, None, None)
            .unwrap_or_else(|e| panic!("a host: {e:#}"));
        assert_eq!(upgrade_status(&host, ORIGIN), "HTTP/1.1 101");
        let started = Instant::now();
        host.stop();
        assert!(started.elapsed() < Duration::from_secs(9));
        assert!(weak.upgrade().is_none(), "the engine outlived the host");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// `--no-vcam` is off whatever the registry says; the UI reads these exact values.
    #[test]
    fn the_vcam_status_names_what_the_ui_reads() {
        assert_eq!(vcam_status(None, false), VcamStatus::Off);
        let names: Vec<&str> = [
            VcamStatus::Registered,
            VcamStatus::NotRegistered,
            VcamStatus::Outdated,
            VcamStatus::Off,
            VcamStatus::Unavailable,
        ]
        .into_iter()
        .map(VcamStatus::as_str)
        .collect();
        assert_eq!(
            names,
            [
                "registered",
                "not_registered",
                "outdated",
                "off",
                "unavailable"
            ]
        );
        #[cfg(not(windows))]
        assert_eq!(vcam_status(None, true), VcamStatus::Unavailable);
        #[cfg(windows)]
        assert_eq!(vcam_status(None, true), VcamStatus::NotRegistered);
    }

    #[test]
    fn tokens_are_fresh_lowercase_hex() {
        let (a, b) = (new_token().ok(), new_token().ok());
        let a = a.unwrap_or_default();
        assert_eq!(a.len(), 64);
        assert!(a.bytes().all(|c| matches!(c, b'0'..=b'9' | b'a'..=b'f')));
        assert_ne!(Some(a), b);
    }

    /// The host serves its engine on localhost behind its token until it stops.
    #[test]
    fn serves_the_engine_behind_its_token_until_stopped() {
        // A data folder of its own: one shared with another test shares its list of
        // recent projects, and so the collection that test's engine opens.
        let scratch =
            std::env::temp_dir().join(format!("jstream-desktop-collection-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap_or_else(|e| panic!("{e}"));
        let collection = scratch.join("collection.json");
        let secrets = Secrets::new();
        let engine = engine(
            &collection,
            &scratch,
            Arc::new(AuditMemory::new()),
            true,
            &secrets,
        )
        .unwrap_or_else(|e| panic!("an engine: {e:#}"));
        let host = Host::start(
            engine,
            "http://jstream.localhost",
            &secrets,
            None,
            None,
            None,
        )
        .unwrap_or_else(|e| panic!("a host: {e:#}"));
        assert!(
            host.ws_url().starts_with("ws://127.0.0.1:"),
            "{}",
            host.ws_url()
        );
        assert!(host.ws_url().ends_with("/api/v1/ws"));
        assert!(
            secrets.is_registered(host.token()),
            "the token is redacted from crash reports (#353)"
        );
        let origin = host.ws_origin();
        assert!(host.ws_url().starts_with(&origin) && !origin.ends_with('/'));

        let client = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|e| panic!("{e}"));
        let hello = Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "desktop-test".into(),
        };
        let url = host.ws_url().to_owned();
        let token = host.token().to_owned();
        client.block_on(async {
            let wrong = WsControl::connect(WsConfig::new(&url, "wrong")).await;
            assert!(wrong.is_err(), "a wrong token is refused");
            let control = WsControl::connect(WsConfig::new(&url, &token))
                .await
                .unwrap_or_else(|e| panic!("connect: {e}"));
            let welcome = control
                .hello(hello)
                .await
                .unwrap_or_else(|e| panic!("hello: {e}"));
            assert_eq!(welcome.protocol, PROTOCOL_VERSION);
        });
        host.stop();
        let again = client.block_on(WsControl::connect(WsConfig::new(&url, &token)));
        assert!(again.is_err(), "stopped");
        assert!(collection.is_file(), "the collection file was created");
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// The status line of a WebSocket upgrade to `host`'s server with its token and
    /// `origin`, as the webview sends it.
    fn upgrade_status(host: &Host, origin: &str) -> String {
        let authority = host.ws_origin().replace("ws://", "");
        let mut stream = TcpStream::connect(&authority).unwrap_or_else(|e| panic!("{e}"));
        let request = format!(
            "GET /api/v1/ws HTTP/1.1\r\nHost: {authority}\r\nOrigin: {origin}\r\n\
             Upgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
             Authorization: Bearer {}\r\n\r\n",
            host.token()
        );
        stream
            .write_all(request.as_bytes())
            .unwrap_or_else(|e| panic!("{e}"));
        let mut head = [0_u8; 12];
        stream
            .read_exact(&mut head)
            .unwrap_or_else(|e| panic!("{e}"));
        String::from_utf8_lossy(&head).into_owned()
    }

    /// The webview's origin is let in; another page's is refused, token or not.
    #[test]
    fn only_the_webview_origin_is_accepted() {
        // A data folder of its own: one shared with another test shares its list of
        // recent projects, and so the collection that test's engine opens.
        let scratch =
            std::env::temp_dir().join(format!("jstream-desktop-origin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap_or_else(|e| panic!("{e}"));
        let collection = scratch.join("collection.json");
        let engine = engine(
            &collection,
            &scratch,
            Arc::new(AuditMemory::new()),
            false,
            &Secrets::new(),
        )
        .unwrap_or_else(|e| panic!("an engine: {e:#}"));
        let host = Host::start(engine, ORIGIN, &Secrets::new(), None, None, None)
            .unwrap_or_else(|e| panic!("a host: {e:#}"));
        assert_eq!(upgrade_status(&host, ORIGIN), "HTTP/1.1 101");
        assert_eq!(upgrade_status(&host, "http://evil.example"), "HTTP/1.1 403");
        host.stop();
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// `--mcp`: the host listens on its port, takes its token from the token file (made
    /// the first time, reused after, so a configured MCP client keeps working) and
    /// answers MCP at `/mcp` behind that token. Without it there is no MCP endpoint.
    #[test]
    fn agents_get_a_fixed_port_a_token_file_and_mcp() {
        let scratch =
            std::env::temp_dir().join(format!("jstream-desktop-agents-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap_or_else(|e| panic!("{e}"));
        let open = |secrets: &Secrets| {
            engine(
                &scratch.join("collection.json"),
                &scratch,
                Arc::new(AuditMemory::new()),
                false,
                secrets,
            )
            .unwrap_or_else(|e| panic!("an engine: {e:#}"))
        };
        // A port the OS just handed out, free again once the probe closes.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|probe| probe.local_addr())
            .map(|addr| addr.port())
            .unwrap_or_else(|e| panic!("{e}"));
        let agents = Agents {
            port,
            token_file: scratch.join("token"),
        };
        let secrets = Secrets::new();
        let host = Host::start(open(&secrets), ORIGIN, &secrets, None, Some(&agents), None)
            .unwrap_or_else(|e| panic!("a host: {e:#}"));
        assert_eq!(host.ws_url(), format!("ws://127.0.0.1:{port}/api/v1/ws"));
        assert_eq!(
            host.mcp_url(),
            Some(format!("http://127.0.0.1:{port}/mcp").as_str())
        );
        let written = std::fs::read_to_string(&agents.token_file).unwrap_or_else(|e| panic!("{e}"));
        let file_token = written.trim().to_owned();
        assert_ne!(
            file_token,
            host.token(),
            "the window has a token of its own, kept only in memory"
        );
        assert!(
            secrets.is_registered(host.token()) && secrets.is_registered(&file_token),
            "both are redacted from crash reports"
        );
        let initialize = |token: &str| {
            let body = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"1"}}}"#;
            let mut stream =
                TcpStream::connect(("127.0.0.1", port)).unwrap_or_else(|e| panic!("{e}"));
            let request = format!(
                "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n\
                 Content-Type: application/json\r\nAccept: application/json, text/event-stream\r\n\
                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            stream
                .write_all(request.as_bytes())
                .unwrap_or_else(|e| panic!("{e}"));
            let mut head = [0_u8; 12];
            stream
                .read_exact(&mut head)
                .unwrap_or_else(|e| panic!("{e}"));
            String::from_utf8_lossy(&head).into_owned()
        };
        let host_token = host.token().to_owned();
        assert_eq!(initialize(host.token()), "HTTP/1.1 200");
        // An agent with the file's token gets in too; its engine session waits for the
        // person, which `initialize` doesn't.
        assert_eq!(initialize(&file_token), "HTTP/1.1 200");
        assert_eq!(initialize("wrong"), "HTTP/1.1 401");
        host.stop();

        let again = Host::start(
            open(&Secrets::new()),
            ORIGIN,
            &Secrets::new(),
            None,
            Some(&agents),
            None,
        )
        .unwrap_or_else(|e| panic!("a host: {e:#}"));
        let reread = std::fs::read_to_string(&agents.token_file).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            reread.trim(),
            file_token,
            "the token file's token is reused"
        );
        assert_ne!(
            again.token(),
            host_token,
            "the window's token is new at each start"
        );
        again.stop();

        let plain = Host::start(
            open(&Secrets::new()),
            ORIGIN,
            &Secrets::new(),
            None,
            None,
            None,
        )
        .unwrap_or_else(|e| panic!("a host: {e:#}"));
        assert_eq!(plain.mcp_url(), None);
        assert_ne!(
            plain.token(),
            file_token,
            "without --mcp the token is fresh and in memory"
        );
        plain.stop();
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// "Allow devices on my network": the host opens the TLS network listener, pairs
    /// devices, and `pairing.start` names the listener's addresses and fingerprint.
    /// Without it, the host pairs none (`unsupported`).
    #[test]
    fn network_access_opens_the_listener_and_pairs_devices() {
        use jstream_control::protocol::{Action, ActionResult, Call, CallResult};
        let scratch =
            std::env::temp_dir().join(format!("jstream-desktop-network-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        std::fs::create_dir_all(&scratch).unwrap_or_else(|e| panic!("{e}"));
        let token_file = scratch.join("token");
        let mut config = crate::network::config(&token_file, false)
            .unwrap_or_else(|e| panic!("a config: {e:#}"));
        assert_eq!(config.bind.port(), crate::network::NETWORK_PORT);
        // A port the OS picks, so the test doesn't need 4456 free.
        config.bind = std::net::SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0));
        let network = Network {
            device_file: jstream_server::token_file::device_file(&token_file),
            open: Some(config.clone()),
        };
        let open = |secrets: &Secrets| {
            engine(
                &scratch.join("collection.json"),
                &scratch,
                Arc::new(AuditMemory::new()),
                false,
                secrets,
            )
            .unwrap_or_else(|e| panic!("an engine: {e:#}"))
        };
        let pairing_start = |host: &Host| {
            let client = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap_or_else(|e| panic!("{e}"));
            client.block_on(async {
                let control = WsControl::connect(WsConfig::new(host.ws_url(), host.token()))
                    .await
                    .unwrap_or_else(|e| panic!("connect: {e}"));
                control
                    .hello(Hello {
                        protocol: PROTOCOL_VERSION,
                        client_name: "desktop-test".into(),
                    })
                    .await
                    .unwrap_or_else(|e| panic!("hello: {e}"));
                control
                    .call(Call::Action {
                        action: Action::PairingStart,
                    })
                    .await
            })
        };

        let secrets = Secrets::new();
        let host = Host::start(open(&secrets), ORIGIN, &secrets, None, None, Some(&network))
            .unwrap_or_else(|e| panic!("a host: {e:#}"));
        let info = host.network().unwrap_or_else(|| panic!("listening"));
        let (urls, fingerprint) = (info.urls.clone(), info.fingerprint.clone());
        assert!(!urls.is_empty() && urls.iter().all(|url| url.starts_with("https://")));
        let started = pairing_start(&host).unwrap_or_else(|e| panic!("pairing: {e}"));
        let CallResult::Action {
            result: Some(ActionResult::PairingStart { network, .. }),
        } = started.result
        else {
            panic!("no code: {:?}", started.result);
        };
        let network = network.unwrap_or_else(|| panic!("no network in the answer"));
        assert_eq!((network.urls, network.fingerprint), (urls, fingerprint));

        // Switched off while it runs, it pairs none; switched on again, it pairs.
        let (switch, runtime) = host.network_switch();
        runtime.block_on(switch.close());
        assert!(host.network().is_none());
        assert!(
            pairing_start(&host).is_err(),
            "pairs with the listener closed"
        );
        runtime
            .block_on(switch.open(config))
            .unwrap_or_else(|e| panic!("reopen: {e}"));
        assert!(pairing_start(&host).is_ok(), "pairs once it is open again");
        host.stop();

        let plain = Host::start(
            open(&Secrets::new()),
            ORIGIN,
            &Secrets::new(),
            None,
            None,
            None,
        )
        .unwrap_or_else(|e| panic!("a host: {e:#}"));
        assert!(plain.network().is_none());
        assert!(
            pairing_start(&plain).is_err(),
            "pairs no device: unsupported"
        );
        plain.stop();
        let _ = std::fs::remove_dir_all(&scratch);
    }

    /// A key store in memory, so the move's test touches no real one (R-TEST-004).
    #[derive(Default)]
    struct Keys(std::sync::Mutex<std::collections::HashMap<String, String>>);

    impl jstream_platform::StreamKeyStore for Keys {
        fn set(
            &self,
            name: &str,
            key: &jstream_platform::Secret,
        ) -> Result<(), jstream_platform::PlatformError> {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(name.to_owned(), key.expose().to_owned());
            Ok(())
        }

        fn get(
            &self,
            name: &str,
        ) -> Result<Option<jstream_platform::Secret>, jstream_platform::PlatformError> {
            Ok(self
                .0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(name)
                .map(|key| jstream_platform::Secret::new(key.clone())))
        }

        fn clear(&self, name: &str) -> Result<(), jstream_platform::PlatformError> {
            self.0
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(name);
            Ok(())
        }
    }

    /// #1559: the collection file in the data folder moves to the default
    /// project in Documents the first time, with its stream keys and its place in the
    /// recent list, and the old file is kept renamed. After that, nothing moves.
    #[test]
    fn the_old_default_project_moves_to_documents_once() {
        use jstream_platform::StreamKeyStore as _;
        let scratch =
            std::env::temp_dir().join(format!("jstream-desktop-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&scratch);
        let data = scratch.join("data");
        std::fs::create_dir_all(&data).unwrap_or_else(|e| panic!("{e}"));
        let data = std::path::absolute(data).unwrap_or_else(|e| panic!("{e}"));
        let legacy = data.join("collection.json");
        let default = data
            .parent()
            .unwrap_or(&data)
            .join("Documents")
            .join("JStream")
            .join("My project.json");
        let recent = data.join(jstream_platform::paths::RECENT_COLLECTIONS_FILE);
        // A fresh install has nothing to move, and opens no key store.
        let unused = || -> anyhow::Result<Option<Arc<dyn jstream_platform::StreamKeyStore>>> {
            panic!("no key store is needed")
        };
        assert_eq!(
            startup_project_with(&default, &legacy, &data, unused),
            default
        );
        assert!(
            default.parent().is_some_and(std::path::Path::is_dir),
            "a first start makes the folder the engine creates the file in"
        );
        std::fs::remove_dir_all(data.parent().unwrap_or(&data).join("Documents"))
            .unwrap_or_else(|e| panic!("{e}"));
        // The app before #1559 saved here, with a key under the old path's scope.
        let output = jstream_control::protocol::OutputId::new("yt");
        let keys = Arc::new(Keys::default());
        let old_key = {
            let engine = jstream_core::Engine::new()
                .with_collection_file(&legacy)
                .unwrap_or_else(|e| panic!("{e}"))
                .with_recent_collections(&recent)
                .with_key_store(keys.clone());
            let control = engine.connect();
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap_or_else(|e| panic!("{e}"));
            runtime.block_on(async {
                use jstream_control::protocol::{Batch, Call, Edit, OutputKind, RtmpTarget};
                control
                    .hello(Hello {
                        protocol: PROTOCOL_VERSION,
                        client_name: "desktop-test".into(),
                    })
                    .await
                    .unwrap_or_else(|e| panic!("hello: {e}"));
                control
                    .call(Call::Batch(Batch::single(Edit::OutputCreate {
                        output_id: output.clone(),
                        kind: OutputKind::Rtmp {
                            target: RtmpTarget::Generic {
                                url: "rtmp://a.example/live".into(),
                            },
                        },
                    })))
                    .await
                    .unwrap_or_else(|e| panic!("output: {e}"));
            });
            engine
                .save_collection_file()
                .unwrap_or_else(|e| panic!("save: {e}"));
            engine.stream_key_name(&output)
        };
        keys.set(&old_key, &jstream_platform::Secret::new("key"))
            .unwrap_or_else(|e| panic!("{e}"));
        let store = Arc::clone(&keys);
        let moved = startup_project_with(&default, &legacy, &data, move || Ok(Some(store as _)));
        assert_eq!(moved, default);
        assert!(default.is_file() && !legacy.exists());
        assert!(
            data.join("collection.json.moved").is_file(),
            "the old file is kept"
        );
        assert_eq!(
            jstream_core::recent_collections(&recent),
            std::slice::from_ref(&default)
        );
        let keys_now = keys.0.lock().unwrap_or_else(|e| e.into_inner()).clone();
        assert_eq!(keys_now.len(), 1, "{keys_now:?}");
        assert!(!keys_now.contains_key(&old_key));
        // A later start finds the moved file and moves nothing, even with a new file at
        // the old path.
        std::fs::write(&legacy, "{}").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(
            startup_project_with(&default, &legacy, &data, unused),
            default
        );
        // A portable app's default is the old path itself: nothing moves.
        assert_eq!(
            startup_project_with(&legacy, &legacy, &data, unused),
            legacy
        );
        let _ = std::fs::remove_dir_all(scratch);
    }
}
