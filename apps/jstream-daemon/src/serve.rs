//! The engine behind the server: one `Engine`, one `InProcessControl` session per
//! WebSocket connection and per MCP session, and the signals that stop it. On Windows,
//! macOS and 64-bit Linux the engine is live: it runs the media pipeline on the OS
//! backends and publishes over RTMP(S). Elsewhere there are no backends, and outputs
//! stay the engine's placeholder state machine.
//!
//! - **Sessions.** The server's `Connector` calls `Engine::connect()`, so every client
//!   gets its own `client_id` and undo history on the shared engine and sees every other
//!   client's events. The daemon never touches the protocol itself.
//! - **Backends.** Creating them opens no device: each opens what it needs when a
//!   pipeline starts or a preview shows a source. A backend that can't be created at all
//!   fails startup ([`engine`]).
//! - **Stream keys** live in the platform's store behind `jstream_crash::Redacting`
//!   ([`live_redacting`]), so every key stored or read is redacted from crash reports.
//! - **Files in the data folder**, shared with the desktop app: the UI settings, the
//!   warm scenes, the 3D rendering switches, the last recording's encoding and the
//!   recovery folder. With no data folder they live in memory.
//! - **Order matters.** The WASM plugin folder is opened last, after the backends, the
//!   credential stores and the browser, because a saved plugin keeps a handle to the
//!   engine as it is then. Effect packs are watched on every platform: the compositor
//!   draws them with no platform backend.
//! - **MCP is always on**, behind the same token as the WebSocket API, which already
//!   gives full control. The host's own listener is always `127.0.0.1`; other devices
//!   reach the daemon only through `--lan`'s TLS listener.

use crate::args::Options;
use crate::youtube;
use anyhow::Context;
#[cfg(any(
    all(
        any(windows, all(target_os = "linux", target_pointer_width = "64")),
        feature = "cef"
    ),
    test
))]
use jstream_browser::BrowserBackend;
use jstream_core::{AuditSink, Engine};
use jstream_crash::Secrets;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
use jstream_daemon::live::rtmp;
use jstream_server::{Connector, Server, ServerConfig, Token};
use std::future::Future;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64"),
    test
))]
use {
    jstream_crash::Redacting,
    jstream_daemon::live::{Connect, live},
    jstream_platform::{Backends, StreamKeyStore},
};

/// The engine the daemon serves: the collection in `--collection`'s file (else an empty
/// one that is not saved), the placeholder outputs, and `audit` recording every batch,
/// undo, redo and action. Every stream key and refresh token that passes through its
/// credential stores is registered with `secrets`, the crash reports' redaction (#353).
///
/// On Windows it is live (see `jstream_daemon::live`): the OS backends (WGC capture, WASAPI audio, Media
/// Foundation codecs and webcams, the QPC clock), stream keys in Credential Manager, and a publish
/// opener that connects RTMP(S) on each `output.start`. On macOS it is live the same
/// way on the backends built so far (`macos_backends`), with stream keys in the
/// Keychain, and on 64-bit Linux on `linux_backends`, with stream keys in the Secret
/// Service (else its `0600` file). Elsewhere there are no backends yet, so
/// output actions only step the placeholder state machine. On every platform it starts
/// the engine's stats heartbeat, and where it is live each `stats.tick` carries the
/// process's CPU time.
///
/// # Errors
/// When the collection file can't be read, loaded or created, and where it is live,
/// when a backend can't be created (the QPC or Mach clock, on macOS a release below
/// the floor, on Linux neither PipeWire nor ALSA).
/// The person's Videos folder: the shell's known folder on Windows, the environment's
/// elsewhere. `None` when it can't be found.
fn videos_folder() -> Option<std::path::PathBuf> {
    let folder = jstream_platform::paths::UserFolder::Videos;
    #[cfg(windows)]
    {
        match jstream_platform_windows::user_folder(folder) {
            Ok(path) => Some(path),
            Err(error) => {
                tracing::warn!(%error, "could not find the Videos folder");
                None
            }
        }
    }
    #[cfg(not(windows))]
    {
        jstream_platform::paths::user_folder(folder)
    }
}

pub fn engine(
    options: &Options,
    audit: Arc<dyn AuditSink>,
    youtube: Option<youtube::Client>,
    secrets: &Secrets,
) -> anyhow::Result<Arc<Engine>> {
    let mut engine = Engine::new().with_audit(audit);
    // The warm budget and the 3D rendering switches are kept in the data folder, where
    // the desktop app keeps them too.
    if let Some(dir) = jstream_platform::paths::data_dir() {
        engine = engine
            .with_warm_file(dir.join(jstream_platform::paths::WARM_SCENES_FILE))
            .with_rendering_file(dir.join(jstream_platform::paths::RENDERING_FILE))
            .with_last_recording_file(dir.join(jstream_platform::paths::LAST_RECORDING_FILE))
            // Unsaved changes wait for `collection.save` here.
            .with_recovery_folder(dir.join(jstream_platform::paths::RECOVERY_DIR));
    }
    // A folder recording with no folder of its own records into `JStream` in the
    // person's Videos folder, as in the desktop app.
    if let Some(videos) = videos_folder() {
        engine =
            engine.with_recordings_folder(videos.join(jstream_platform::paths::RECORDINGS_DIR));
    }
    if let Some(path) = &options.collection {
        // The error names the file and what is wrong with it.
        engine = engine
            .with_collection_file(path)
            .context("could not open the collection")?;
    }
    // Declared outputs survive a load, so this order is only for reading.
    let engine = options
        .outputs
        .iter()
        .cloned()
        .fold(engine, Engine::with_output);
    let engine = with_youtube(engine, youtube, secrets);
    #[cfg(windows)]
    let engine = {
        let backends = windows_backends()?;
        #[cfg(feature = "cef")]
        let clock = Arc::clone(&backends.clock);
        let engine = live_redacting(
            engine,
            backends,
            Arc::new(jstream_platform_windows::WindowsCredentials),
            rtmp(),
            secrets,
        );
        // After `with_backends`, so pages start on the media clock and paint on the
        // engine's GPU context. Clones share the engine's sources, so this gives the
        // browser to `engine` too.
        #[cfg(feature = "cef")]
        let _ = cef_browser(Engine::clone(&engine), clock, options);
        engine
    };
    #[cfg(target_os = "macos")]
    let engine = live_redacting(
        engine,
        macos_backends()?,
        Arc::new(jstream_platform_macos::MacosKeychain),
        rtmp(),
        secrets,
    );
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    let engine = {
        let backends = linux_backends()?;
        #[cfg(feature = "cef")]
        let clock = Arc::clone(&backends.clock);
        let engine = live_redacting(
            engine,
            backends,
            linux_keys(options.keyring_only)?,
            rtmp(),
            secrets,
        );
        // Pages paint in software on Linux and hand the engine CPU frames, so they need
        // no device.
        #[cfg(feature = "cef")]
        let _ = cef_browser(Engine::clone(&engine), clock, options);
        engine
    };
    #[cfg(not(any(
        windows,
        target_os = "macos",
        all(target_os = "linux", target_pointer_width = "64")
    )))]
    let engine = Arc::new(engine);
    if !options.jtunnel.is_empty() {
        // After the backends: arrivals are stamped on the media clock.
        let setup =
            jstream_core::JtunnelSetup::new(options.jtunnel.clone()).map_err(anyhow::Error::msg)?;
        let local = engine
            .start_jtunnel(&setup)
            .context("could not start receiving from JTunnel senders")?;
        let senders: Vec<String> = options
            .jtunnel
            .iter()
            .map(|s| format!("{}@{}", s.name(), s.addr()))
            .collect();
        tracing::info!(%local, senders = ?senders, "receiving from JTunnel senders");
    }
    if let Some(dir) = &options.plugin_dir {
        // Last, once the engine is built: a saved plugin keeps a handle to the engine as
        // it is now, so it sees the loaded collection and acts through the backends.
        engine.open_plugin_dir(dir);
    }
    if let Some(dir) = &options.effects_dir {
        engine.watch_effect_packs(dir);
    }
    if !options.ptz.is_empty() {
        let setup = jstream_core::PtzSetup::new(options.ptz.clone()).map_err(anyhow::Error::msg)?;
        engine
            .start_ptz(&setup)
            .map_err(|err| anyhow::anyhow!("starting PTZ control: {err}"))?;
        tracing::info!(cameras = setup.cameras().len(), "PTZ control on");
    }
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
    #[cfg(target_os = "macos")]
    engine.set_process_cpu(Arc::new(jstream_platform_macos::MacosProcessCpu));
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    engine.set_process_cpu(Arc::new(jstream_platform_linux::LinuxProcessCpu));
    // `profile.get`'s threads.
    #[cfg(windows)]
    engine.set_thread_cpu(Arc::new(jstream_platform_windows::WindowsThreadCpu));
    #[cfg(target_os = "macos")]
    engine.set_thread_cpu(Arc::new(jstream_platform_macos::MacosThreadCpu));
    #[cfg(all(target_os = "linux", target_pointer_width = "64"))]
    engine.set_thread_cpu(Arc::new(jstream_platform_linux::LinuxThreadCpu));
    // The render and mixer threads' MMCSS tasks.
    #[cfg(windows)]
    engine.set_thread_priority(Arc::new(jstream_platform_windows::WindowsThreadPriority));
    engine.start_stats_heartbeat();
    Ok(engine)
}

/// Scans the CLAP plugins on a worker thread, so they appear in `kind.list` as audio
/// filter kinds once found. Each plugin file gets its own short-lived
/// `jstream-plugin-host.exe`; the daemon serves meanwhile. The engine keeps the hosts
/// for `plugin.clap_rescan`.
/// Opens the PTZ controller endpoints `options` lists, or none. They run
/// until the handle is dropped.
///
/// # Errors
/// When an endpoint's socket can't be opened, its port in use say.
pub fn ptz_controllers(
    engine: &Engine,
    options: &Options,
) -> anyhow::Result<Option<jstream_core::PtzControllers>> {
    if options.ptz_controllers.is_empty() {
        return Ok(None);
    }
    let setup = jstream_core::PtzControllerSetup::new(
        options.ptz_controllers.clone(),
        options.ptz_controller_allow.clone(),
    )
    .map_err(anyhow::Error::msg)?;
    let running = engine
        .start_ptz_controllers(&setup)
        .map_err(|err| anyhow::anyhow!("starting PTZ controller input: {err}"))?;
    tracing::info!(
        endpoints = setup.controllers().len(),
        allowed = setup.allow().len(),
        "PTZ controller input on"
    );
    Ok(Some(running))
}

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
        .spawn(move || {
            // The engine logs what the scan found and each file that failed.
            engine.scan_clap_plugins(hosts);
        });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "could not start the CLAP plugin scan");
    }
}

/// YouTube with JStream's built-in OAuth client, or the developer's
/// `client` when one is given, keeping the account's refresh token in Windows
/// Credential Manager. While the built-in client is empty, as it is until the maintainer
/// registers one, and on other platforms, `youtube.status` answers `unavailable`. Never
/// fails the start: a transport that can't be built is logged, and YouTube stays
/// unavailable.
fn with_youtube(engine: Engine, client: Option<youtube::Client>, secrets: &Secrets) -> Engine {
    #[cfg(windows)]
    {
        if client.is_none() && jstream_youtube::BUILT_IN_CLIENT_ID.is_empty() {
            tracing::info!("YouTube is unavailable: this build has no OAuth client");
            return engine;
        }
        let transport = match jstream_youtube::HttpsTransport::new() {
            Ok(transport) => Arc::new(transport),
            Err(error) => {
                tracing::warn!(%error, "YouTube is unavailable: no HTTPS transport");
                return engine;
            }
        };
        // Behind `Redacting`, like the stream keys, so a refresh token is registered with
        // the crash redaction as it is stored or loaded; the setup's secret hook registers
        // the access tokens and the stream keys YouTube hands the client (#353).
        let tokens = Arc::new(Redacting::new(
            secrets.clone(),
            Arc::new(jstream_platform_windows::WindowsCredentials),
        ));
        if let Some(client) = client {
            tracing::info!("YouTube sign-in is available, with the developer's OAuth client");
            return youtube::set_up(engine, client, transport, tokens, secrets);
        }
        match jstream_core::YoutubeSetup::built_in(transport, tokens) {
            Some(setup) => {
                tracing::info!("YouTube sign-in is available");
                engine.with_youtube(
                    setup.with_secret_hook(secrets.hook(jstream_youtube::SecretKind::slot)),
                )
            }
            None => engine,
        }
    }
    #[cfg(not(windows))]
    {
        let _ = secrets;
        if let Some(client) = client {
            // Unused here: dropped without a word about its values.
            drop((client.id, client.secret));
            tracing::warn!(
                "YouTube is unavailable: it keeps its sign-in in the OS credential store, \
                 which the daemon sets up for YouTube only on Windows"
            );
        }
        engine
    }
}

/// The Windows backends. Creating them opens no device: each opens what it needs when
/// a pipeline starts. The virtual camera (`WindowsVcam`) checks on `output.start` that
/// this Windows has one and that it is registered (`--register-vcam`).
#[cfg(windows)]
fn windows_backends() -> anyhow::Result<Backends> {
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
        media: Arc::new(isolated_media()?),
        vcam: Some(Box::new(WindowsVcam::new())),
    })
}

/// The macOS backends, as far as they are built: ScreenCaptureKit capture,
/// AVFoundation webcams, Core Audio, VideoToolbox and AudioToolbox codecs, the Mach
/// media clock and AVFoundation media files, and the Metal GPU interop (`MetalGpu`), whose
/// device the engine composites on, capture delivers GPU frames to and VideoToolbox
/// encodes from with no copy. There is no virtual camera. Creating them opens no device;
/// capture, webcams and audio check the release floor, and ask for their permissions only
/// when a pipeline first uses them.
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

/// The Linux backends, as `LinuxBackends` builds them for this session:
/// ScreenCast portal capture, whose restore tokens are kept in the data folder's
/// [`CAPTURE_TOKEN_DIR`] so a grant survives restarts, V4L2 webcams and capture cards,
/// PipeWire audio (else ALSA, with the reason logged), VA-API H.264 and HEVC with Cisco's
/// OpenH264 as the software H.264 encoder once the user has downloaded it, JStream's
/// AAC-LC encoder, the Vulkan GPU interop, and media files as far as the platform's
/// decoders are built (`LinuxMediaDecoders`, in a host process: [`isolated_media`]). The virtual camera writes to a v4l2loopback
/// device the user has loaded (`LoopbackVcam`), looked for only on
/// `output.start`. Creating
/// them lists the audio backend's devices and probes the VA-API render nodes, and opens
/// nothing else: capture asks the portal only when a pipeline first uses it. A machine
/// without a GPU composites on the engine's own software device (`open_capture` in core
/// logs it), Mesa's lavapipe Vulkan driver. When that driver is missing too, the daemon
/// warns at startup and names the package to install. A machine without a desktop
/// session has no screen capture but streams every other source.
///
/// # Errors
/// When neither PipeWire nor ALSA can be used (the message names both reasons and how
/// to fix them), or the media clock can't be read.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn linux_backends() -> anyhow::Result<Backends> {
    use jstream_platform_linux::{LinuxBackends, LinuxGpu, Session};
    let session = Session::from_env();
    let token_dir = jstream_platform::paths::data_dir().map(|dir| dir.join(CAPTURE_TOKEN_DIR));
    let set = LinuxBackends::new(session.clone(), token_dir)
        .context("could not open the Linux backends")?;
    tracing::info!(
        session = ?session.kind,
        tier = ?session.tier(),
        audio = ?set.audio_backend,
        "Linux backends"
    );
    // The software device is a Vulkan driver (lavapipe), which a fresh install may lack:
    // say so now rather than at the first frame (#1073).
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

/// The media-file decoders the engine uses: the platform's own, run in a host process
/// per open file (the daemon's executable again, which [`media_host`] serves), so a
/// crafted file never reaches the process holding the keys and the token.
///
/// # Errors
/// The OS can't say where the daemon's executable is.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64")
))]
fn isolated_media() -> anyhow::Result<jstream_platform::media_host::IsolatedMediaDecoders> {
    let hosts = jstream_platform::media_host::IsolatedMediaDecoders::of_this_exe()
        .context("could not find the daemon's executable to decode media files in")?;
    // On Windows a host is confined as it starts, in an app container.
    #[cfg(windows)]
    let hosts = hosts.with_launcher(std::sync::Arc::new(
        jstream_platform_windows::AppContainerHosts::new()
            .context("could not set up the media-file hosts' app container")?,
    ));
    Ok(hosts)
}

/// Runs this process as a media-file host (`main` calls it first when the first argument
/// is `--jstream-media-host`): serves one file with the platform's own decoders on
/// standard input and a copy of standard output, and exits. It first moves its replies
/// off standard output (`take_reply_channel`), and confines itself before it opens the
/// file (`confine_media_host`).
pub(crate) fn media_host() -> std::process::ExitCode {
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

/// The folder in the data folder that keeps the ScreenCast portal's restore tokens.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
const CAPTURE_TOKEN_DIR: &str = "capture-tokens";

/// The stream key store on Linux: the Secret Service, else `secrets` in the
/// config folder, `0600`. While that file holds a secret the daemon logs a
/// warning once, here, naming the file and never a secret. Keyring only
/// (`--keyring-only`), it never writes a secret to that file.
///
/// # Errors
/// When there is no config folder: neither `XDG_CONFIG_HOME` nor `HOME` is absolute.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn linux_keys(keyring_only: bool) -> anyhow::Result<Arc<dyn StreamKeyStore>> {
    use jstream_platform_linux::LinuxSecrets;
    let dir = LinuxSecrets::config_dir().context(
        "could not find the config folder for the stream key store's fallback file \
         (no absolute XDG_CONFIG_HOME or HOME)",
    )?;
    let keys = LinuxSecrets::new(dir).keyring_only(keyring_only);
    match keys.fallback_warning() {
        Ok(Some(warning)) => tracing::warn!("{warning}"),
        Ok(None) => {}
        Err(error) => tracing::warn!(%error, "could not check the stream key store"),
    }
    Ok(Arc::new(keys))
}

/// The CEF browser backend for `browser` sources (feature `cef`), painting on
/// the engine's GPU context, on its media adapter (on Linux pages hand the
/// engine CPU frames), with pages' audio stamped on their `clock`.
///
/// CEF runs only in the sandboxed browser helper, which starts when the first
/// page opens: the helper (`jstream-browser-helper.exe` and its DLL on Windows,
/// `jstream-browser-helper` on Linux) and CEF's runtime files go in the `browser` folder
/// beside the daemon's executable (or next to it), CEF's cache
/// in the data directory's `cef` folder
/// and its log in the log directory's `cef.log`. Neither a
/// missing data directory nor a device that won't open stops the daemon: without the
/// engine's GPU context, pages still play their audio and only their frames are dropped, and when the
/// daemon's own path is unknown, browser sources show nothing (both are logged).
#[cfg(all(
    any(windows, all(target_os = "linux", target_pointer_width = "64")),
    feature = "cef"
))]
fn cef_browser(
    engine: Engine,
    clock: Arc<dyn jstream_platform::MediaClock>,
    options: &Options,
) -> Engine {
    use jstream_browser::{CefBackend, CefConfig};
    let logs = options
        .log_dir
        .as_ref()
        .map(std::path::PathBuf::from)
        .or_else(crate::logs::default_dir);
    let Some(state) = jstream_platform::paths::data_dir().or_else(|| logs.clone()) else {
        tracing::warn!("no data directory for the browser's cache, so browser sources are off");
        return engine;
    };
    // A cache folder of its own: CEF refuses to start on a folder another process (the
    // app, running beside the daemon) is using (#1187).
    let mut config = match CefConfig::beside_exe(&state.join("daemon")) {
        Ok(config) => config,
        Err(error) => {
            tracing::warn!(%error, "browser sources are off");
            return engine;
        }
    };
    config.log_file = logs.map(|dir| dir.join("cef.log"));
    browse(engine, Arc::new(CefBackend::new(config, clock)))
}

/// Gives `engine` `browser` for its `browser` sources. The engine hands it its GPU
/// context first (`BrowserBackend::use_device`), so the first page's first
/// paint already has it.
#[cfg(any(
    all(
        any(windows, all(target_os = "linux", target_pointer_width = "64")),
        feature = "cef"
    ),
    test
))]
pub fn browse(engine: Engine, browser: Arc<dyn BrowserBackend>) -> Engine {
    engine.with_browser(browser)
}

/// Makes `engine` live through [`jstream_daemon::live::live`], with `keys` behind
/// [`Redacting`] for both the engine and the publish
/// opener, so every stream key stored (`output.set_key`) or read (each `output.start`)
/// is registered with `secrets`, the crash reports' redaction (#353). It wraps the store
/// here, before the library sees it.
#[cfg(any(
    windows,
    target_os = "macos",
    all(target_os = "linux", target_pointer_width = "64"),
    test
))]
fn live_redacting(
    engine: Engine,
    backends: Backends,
    keys: Arc<dyn StreamKeyStore>,
    connect: Connect,
    secrets: &Secrets,
) -> Arc<Engine> {
    live(
        engine,
        backends,
        Arc::new(Redacting::new(secrets.clone(), keys)),
        connect,
    )
}

/// Binds the server on `127.0.0.1:<port>`, serving `engine` behind `token` and the
/// devices paired in `device_file` (in memory without one), keeping the UI
/// settings in `ui_settings_file` (in memory without one), with MCP's
/// streamable-HTTP transport on, the web UI's files from `ui_dir` when given, and the
/// network listener when `network` is given (`--lan`). Each
/// connection and each MCP session gets its own session (its own `client_id`); all of
/// them share the engine.
pub async fn bind(
    engine: Arc<Engine>,
    port: u16,
    token: Token,
    device_file: Option<PathBuf>,
    ui_settings_file: Option<PathBuf>,
    ui_dir: Option<&Path>,
    network: Option<jstream_server::NetworkConfig>,
) -> Result<Server, jstream_server::ServerError> {
    let connector: Connector = Arc::new(move || Box::new(engine.connect()));
    let mut config = ServerConfig::new(token);
    config.bind = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    config.mcp = true;
    config.device_file = device_file;
    config.ui_settings_file = ui_settings_file;
    config.ui_dir = ui_dir.map(Path::to_path_buf);
    config.network = network;
    Server::bind(config, connector).await
}

/// Installs the handlers for the signals that stop the daemon, and returns a future
/// that completes on the first of them: Ctrl-C (SIGINT) or SIGTERM on Unix, Ctrl-C or
/// Ctrl-Break on Windows. Installing them up front makes a failure a startup error,
/// not a daemon that can't be stopped gracefully. Must run inside the tokio runtime.
#[cfg(unix)]
pub fn shutdown_signal() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::unix::{SignalKind, signal};
    let mut interrupt = signal(SignalKind::interrupt())?;
    let mut terminate = signal(SignalKind::terminate())?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = terminate.recv() => {}
        }
    })
}

/// See the Unix version.
#[cfg(windows)]
pub fn shutdown_signal() -> io::Result<impl Future<Output = ()> + Send + 'static> {
    use tokio::signal::windows::{ctrl_break, ctrl_c};
    let mut interrupt = ctrl_c()?;
    let mut break_ = ctrl_break()?;
    Ok(async move {
        tokio::select! {
            _ = interrupt.recv() => {}
            _ = break_.recv() => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::{bind, engine, live_redacting};
    use crate::args::Options;
    use futures_util::StreamExt;
    use jstream_control::protocol::{Action, OutputKind, ProtocolError, RtmpTarget, SecretString};
    use jstream_control::protocol::{
        Batch, Call, CallResult, Edit, Event, Hello, OutputId, OutputState, PROTOCOL_VERSION,
        Query, QueryResult, Rev, SceneId,
    };
    use jstream_control::{Control, ControlError, WsConfig, WsControl};
    use jstream_core::{AuditMemory, Engine};
    use jstream_crash::Secrets;
    use jstream_media::Timebase;
    use jstream_platform::fake::{FakeClock, MemoryKeyStore, backends};
    use jstream_server::Token;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;
    use tokio::sync::oneshot;

    const TOKEN: &str = "daemon-unit-token-0123";

    fn hello() -> Hello {
        Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "daemon-test".into(),
        }
    }

    /// Fails the test after 10 s instead of hanging.
    async fn timely<T>(future: impl Future<Output = T>) -> T {
        match tokio::time::timeout(Duration::from_secs(10), future).await {
            Ok(value) => value,
            Err(_) => panic!("timed out"),
        }
    }

    /// The engine the options describe, served on a free port: two clients share it, and
    /// a shutdown closes their connections.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn serves_one_engine_to_every_connection_until_shut_down() {
        let options = Options {
            outputs: vec![OutputId::new("out_1")],
            ..Options::default()
        };
        let token = Token::new(TOKEN).expect("a valid token");
        let server = bind(
            engine(
                &options,
                Arc::new(AuditMemory::new()),
                None,
                &Secrets::new(),
            )
            .expect("an engine"),
            0,
            token,
            None,
            None,
            None,
            None,
        )
        .await
        .expect("binds");
        assert!(server.local_addr().ip().is_loopback());
        assert_ne!(server.local_addr().port(), 0);
        assert_eq!(
            server.mcp_url(),
            Some(format!("http://{}/mcp", server.local_addr())),
            "serves MCP"
        );
        let url = server.ws_url();
        let (stop, stopped) = oneshot::channel::<()>();
        let serving = tokio::spawn(server.serve_with_shutdown(async move {
            let _ = stopped.await;
        }));

        let first = timely(WsControl::connect(WsConfig::new(url.clone(), TOKEN)))
            .await
            .expect("connects");
        let second = timely(WsControl::connect(WsConfig::new(url.clone(), TOKEN)))
            .await
            .expect("connects");
        let one = timely(first.hello(hello())).await.expect("welcome");
        let two = timely(second.hello(hello())).await.expect("welcome");
        assert_ne!(one.client_id, two.client_id, "one session per connection");
        let mut events = second.events();

        let batch = Batch::single(Edit::SceneCreate {
            scene_id: SceneId::new("main"),
            name: "Main".to_owned(),
            role: None,
        });
        let applied = timely(first.call(Call::Batch(batch)))
            .await
            .expect("applied");
        assert_eq!(applied.result, CallResult::batch(Rev(1)));
        match timely(events.next()).await {
            Some(Event::StateChanged { rev, client_id, .. }) => {
                assert_eq!((rev, client_id), (Rev(1), one.client_id.clone()));
            }
            other => panic!("expected state.changed, got {other:?}"),
        }
        // The first scene went on program.
        assert!(matches!(
            timely(events.next()).await,
            Some(Event::StudioChanged { .. })
        ));
        let status = timely(second.call(Call::Query {
            query: Query::OutputStatus {
                output_id: OutputId::new("out_1"),
            },
        }))
        .await
        .expect("answered");
        match status.result {
            CallResult::Query {
                result: QueryResult::OutputStatus { state, .. },
            } => {
                assert_eq!(state, OutputState::Stopped);
            }
            other => panic!("expected output.status, got {other:?}"),
        }

        let _ = stop.send(());
        timely(serving)
            .await
            .expect("joins")
            .expect("stops cleanly");
        assert_eq!(timely(events.next()).await, None, "the stream ends");
        match timely(first.call(Call::Query {
            query: Query::SceneList,
        }))
        .await
        {
            Err(ControlError::Disconnected { .. }) => {}
            other => panic!("expected Disconnected, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_port_in_use_fails_to_bind() {
        let token = Token::new(TOKEN).expect("a valid token");
        let server = bind(
            engine(
                &Options::default(),
                Arc::new(AuditMemory::new()),
                None,
                &Secrets::new(),
            )
            .expect("an engine"),
            0,
            token.clone(),
            None,
            None,
            None,
            None,
        )
        .await
        .expect("binds");
        let port = server.local_addr().port();
        let error = bind(
            engine(
                &Options::default(),
                Arc::new(AuditMemory::new()),
                None,
                &Secrets::new(),
            )
            .expect("an engine"),
            port,
            token,
            None,
            None,
            None,
            None,
        )
        .await
        .err()
        .expect("the port is taken");
        assert!(
            error.to_string().contains(&format!("127.0.0.1:{port}")),
            "{error}"
        );
    }

    /// A session on `engine`, past `hello`.
    async fn session(engine: &Engine) -> jstream_core::InProcessControl {
        let control = engine.connect();
        timely(control.hello(hello())).await.expect("welcome");
        control
    }

    fn rtmp(url: &str) -> OutputKind {
        OutputKind::Rtmp {
            target: RtmpTarget::Generic { url: url.into() },
        }
    }

    async fn create(control: &jstream_core::InProcessControl, id: &str, url: &str) {
        timely(control.call(Call::Batch(Batch::single(Edit::OutputCreate {
            output_id: OutputId::new(id),
            kind: rtmp(url),
        }))))
        .await
        .expect("output.create");
    }

    fn start(id: &str) -> Call {
        Call::Action {
            action: Action::OutputStart {
                output_id: OutputId::new(id),
            },
        }
    }

    fn reason(error: &ControlError) -> String {
        match error.protocol() {
            Some(ProtocolError::ActionFailed { reason }) => reason.clone(),
            other => panic!("expected action_failed, got {other:?}"),
        }
    }

    /// What a [`tracing`] subscriber writes, kept in memory.
    #[derive(Clone, Default)]
    struct Written(Arc<Mutex<Vec<u8>>>);

    impl std::io::Write for Written {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.0.lock().expect("written").extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// R-SEC-001 for the RTMP opener (#353): with the real `connect_rtmp` behind the
    /// opener, a start that can't reach the server, one the server hangs up on, and one
    /// whose server answers garbage all fail with reasons, events and log lines that
    /// never name the stream key. The key `output.set_key` stored is registered with the
    /// crash reports' redaction on the way into the store.
    #[tokio::test]
    async fn a_failing_rtmp_publish_never_names_the_key() {
        use std::io::Write as _;
        use std::net::TcpListener;
        const SECRET: &str = "live_RTMP-REDACT-ME-7f3a";

        // A port nothing listens on: bound, then released.
        let closed = TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port");
        // Servers that hang up at once, and that answer the handshake with junk (an RTMP
        // version of 255).
        let serve = |reply: &'static [u8]| {
            let listener = TcpListener::bind("127.0.0.1:0").expect("a loopback port");
            let addr = listener.local_addr().expect("an address");
            std::thread::spawn(move || {
                if let Ok((mut stream, _)) = listener.accept() {
                    let _ = stream.write_all(reply);
                }
            });
            addr
        };
        let hang_up = serve(b"");
        let garbage = serve(&[0xff; 64]);

        let written = Written::default();
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_ansi(false)
            .with_writer({
                let written = written.clone();
                move || written.clone()
            })
            .finish();
        let _logging = tracing::subscriber::set_default(subscriber);

        let clock = FakeClock::new(Timebase::MICROS);
        let keys = MemoryKeyStore::new();
        let secrets = Secrets::new();
        // The daemon's own wiring: the library's `live` and `rtmp` (the real
        // `connect_rtmp`), with the key store behind `Redacting` as `engine` builds it.
        let engine = live_redacting(
            Engine::new(),
            backends(&clock).expect("fake backends"),
            Arc::new(keys.clone()),
            jstream_daemon::live::rtmp(),
            &secrets,
        );
        let _ = Engine::clone(&engine).with_cpu_compositor();
        let control = session(&engine).await;
        let mut events = control.events();
        let mut seen = Vec::new();
        for (id, addr) in [
            ("closed", closed),
            ("hang_up", hang_up),
            ("garbage", garbage),
        ] {
            create(&control, id, &format!("rtmp://{addr}/live")).await;
            timely(control.call(Call::Action {
                action: Action::OutputSetKey {
                    output_id: OutputId::new(id),
                    key: SecretString::new(SECRET),
                },
            }))
            .await
            .expect("output.set_key");
            // On the first pass no start has read the key yet, so this checks that
            // `output.set_key` itself registered it.
            assert!(
                secrets.is_registered(SECRET),
                "output.set_key registers the key before any start reads it"
            );
            let refused = timely(control.call(start(id)))
                .await
                .expect_err("nothing to publish to");
            let why = reason(&refused);
            assert!(why.starts_with("opening the publish target: "), "{why}");
            seen.push(format!("{refused:?} {refused} {why}"));
        }
        assert!(
            secrets.is_registered(SECRET),
            "the stored key is registered for redaction"
        );
        assert_eq!(keys.len(), 3, "the keys reached the store");
        drop(control);
        drop(engine);
        let drained = timely(async {
            let mut drained = Vec::new();
            while let Some(event) = events.next().await {
                drained.push(event);
            }
            drained
        })
        .await;
        assert!(
            drained.iter().any(|e| matches!(
                e,
                Event::OutputStateChanged {
                    state: OutputState::Failed,
                    ..
                }
            )),
            "the starts failed: {drained:?}"
        );
        seen.extend(drained.iter().map(|e| format!("{e:?}")));
        let logged = String::from_utf8_lossy(&written.0.lock().expect("written")).into_owned();
        assert!(
            logged.contains("garbage"),
            "the engine logged the starts: {logged}"
        );
        seen.push(logged);
        for text in &seen {
            assert!(!text.contains("REDACT-ME"), "the key leaked: {text}");
        }
    }

    /// `--collection` loads the file and `collection.save` writes the changes to it,
    /// so a second engine on the same file starts where the first saved; the
    /// audit sink sees the batch.
    #[tokio::test]
    async fn the_collection_file_persists_and_every_call_is_audited() {
        let dir =
            std::env::temp_dir().join(format!("jstream-daemon-collection-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch directory");
        let file = dir.join("collection.json");
        let options = Options {
            collection: Some(file.to_str().expect("a UTF-8 path").to_owned()),
            ..Options::default()
        };
        let audit = Arc::new(AuditMemory::new());
        let first =
            engine(&options, Arc::clone(&audit) as _, None, &Secrets::new()).expect("an engine");
        assert!(file.exists(), "a missing file is created");
        let control = session(&first).await;
        timely(control.call(Call::Batch(Batch::single(Edit::SceneCreate {
            scene_id: SceneId::new("main"),
            name: "Main".to_owned(),
            role: None,
        }))))
        .await
        .expect("applied");
        let entries = audit.entries();
        assert_eq!(entries.len(), 1, "{entries:?}");
        assert_eq!(entries[0].call, "batch");
        assert_eq!(entries[0].edits, ["scene.create"]);
        assert_eq!(entries[0].rev_after, Rev(1));
        timely(control.call(Call::Action {
            action: jstream_protocol::Action::CollectionSave,
        }))
        .await
        .expect("saved");
        drop(control);
        drop(first);

        let second = engine(
            &options,
            Arc::new(AuditMemory::new()),
            None,
            &Secrets::new(),
        )
        .expect("an engine");
        let control = session(&second).await;
        match timely(control.call(Call::Query {
            query: Query::SceneList,
        }))
        .await
        .expect("answered")
        .result
        {
            CallResult::Query {
                result: QueryResult::SceneList { rev, scenes },
            } => {
                assert_eq!(rev, Rev(1), "the rev is saved too");
                assert_eq!(scenes.len(), 1);
                assert_eq!(scenes[0].scene_id.as_str(), "main");
            }
            other => panic!("expected scene.list, got {other:?}"),
        }

        // A file that holds no collection is an error that names it, and is left as it is.
        std::fs::write(&file, "not json").expect("written");
        let Err(error) = engine(
            &options,
            Arc::new(AuditMemory::new()),
            None,
            &Secrets::new(),
        ) else {
            panic!("an unloadable file was loaded");
        };
        let message = format!("{error:#}");
        assert!(
            message.starts_with("could not open the collection: cannot load the collection file"),
            "{message}"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("still there"),
            "not json"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The engine hands the backend its device before it opens any page, and the
    /// engine opens a page for a `browser` source through it.
    #[tokio::test]
    async fn browser_sources_open_pages_through_the_backend() {
        use jstream_browser::fake::FakeBrowser;
        use jstream_browser::{BrowserBackend, BrowserError, BrowserPage, PageSpec};
        use jstream_control::protocol::{Settings, SourceId, SourceKind};
        use jstream_platform::GpuContext;
        use std::sync::Mutex;

        /// The fake, recording the order of `use_device` and `open` calls.
        struct Recording {
            inner: Arc<FakeBrowser>,
            calls: Mutex<Vec<&'static str>>,
        }
        impl BrowserBackend for Recording {
            fn open(&self, spec: &PageSpec) -> Result<Box<dyn BrowserPage>, BrowserError> {
                self.calls.lock().expect("calls").push("open");
                self.inner.open(spec)
            }
            fn use_device(&self, gpu: Option<&GpuContext>) {
                self.calls.lock().expect("calls").push("use_device");
                self.inner.use_device(gpu);
            }
        }

        let browser = FakeBrowser::new();
        let recording = Arc::new(Recording {
            inner: browser.clone(),
            calls: Mutex::new(Vec::new()),
        });
        let page = |id: &str| {
            Call::Batch(Batch::single(Edit::SourceCreate {
                source_id: SourceId::new(id),
                name: id.to_owned(),
                kind: SourceKind::Builtin {
                    kind: "browser".into(),
                },
                settings: Settings(
                    [("url".to_owned(), "https://example.com/".into())]
                        .into_iter()
                        .collect(),
                ),
                duplicated_from: None,
            }))
        };

        // A source that exists before the backend arrives (as from `--collection`)
        // opens when it does, on the device the backend was already given.
        let engine = Engine::new();
        let control = session(&engine).await;
        timely(control.call(page("before")))
            .await
            .expect("source.create");
        let engine = super::browse(engine, recording.clone());
        /// Waits until `browser` has opened `count` pages.
        async fn pages(browser: &FakeBrowser, count: usize) {
            timely(async {
                while browser.pages().len() < count {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await;
        }
        pages(&browser, 1).await;
        assert_eq!(
            *recording.calls.lock().expect("calls"),
            ["use_device", "open"],
            "the device first, then the existing source's page"
        );
        assert!(!browser.has_device(), "no device was given");

        // A source added later opens too.
        timely(control.call(page("after")))
            .await
            .expect("source.create");
        pages(&browser, 2).await;
        assert!(browser.pages().iter().all(|page| !page.is_closed()));
        assert_eq!(
            *recording.calls.lock().expect("calls"),
            ["use_device", "open", "open"]
        );
        drop(engine);
    }
}
