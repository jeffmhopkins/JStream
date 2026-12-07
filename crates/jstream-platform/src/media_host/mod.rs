//! Media files decoded out of process: [`IsolatedMediaDecoders`] runs a platform's
//! [`MediaDecoders`] in a host process of its own, one per open file, so a crafted file
//! that crashes or takes over the OS's parsers (Media Foundation, AVFoundation,
//! VideoToolbox, OpenH264) reaches a process holding none of the engine's memory: no
//! stream keys, control token or collection held there, and a crash ends only that
//! source.
//!
//! The host is the app's own executable started again with [`HOST_ARG`]: a host's
//! `main` checks for it first and hands its standard input and output to [`serve`] with
//! its platform's backend, so no extra binary ships. The engine side starts one host per
//! [`MediaDecoders::open`], with a cleared environment keeping only the variables the
//! caller names (the OS's media stack needs a few, such as `SystemRoot` on Windows), and
//! talks to it over its standard input and output with [`wire`]'s framed messages: one
//! request, one reply. Frames are CPU frames, copied through the pipe.
//!
//! What the host sends is untrusted (`wire::read_reply` bounds and checks every field).
//! A host that crashes, closes its output, sends something malformed or takes longer
//! than [`REPLY_TIMEOUT`] to answer is killed, and that decoder fails every later call
//! with an error naming the host, as a decoder that can't go on does. Dropping a decoder
//! kills its host; a host whose input closes (the engine went away) exits.
//!
//! The process boundary is the isolation, and two seams narrow it further. A
//! [`HostLauncher`] starts the host: by default as a plain child process
//! ([`StdLauncher`]), or, where the OS can only confine a process as it starts it, in its
//! sandbox (on Windows, `AppContainerHosts` in `jstream-platform-windows`, which also
//! opens the file for the host and passes it the handle). And a host confines itself with
//! [`run_host_confined`]'s `confine` once it knows its file and before it parses it
//! (`confine_media_host` in each platform crate). A confined host also sends its replies
//! on a descriptor of its own rather than standard output, so a library that prints
//! can't corrupt one. Without either a host runs with the
//! person's own rights, so a parser taken over can still reach what that person can, such
//! as the credential store and the data folder.
//!
//! Only `std` is used (`std::process`, pipes and threads), so this stays free of OS
//! APIs like the rest of the crate.

pub mod wire;

use std::ffi::OsString;
use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, sync_channel};
use std::time::Duration;

use jstream_media::{AudioBuffer, MediaTime, VideoFrame};

use crate::{MediaDecoder, MediaDecoderConfig, MediaDecoders, MediaInfo, PlatformError};
use wire::{Names, Reply, Request, WireError};

/// The argument that starts the app's executable as a media-file host.
pub const HOST_ARG: &str = "--jstream-media-host";

/// The longest the engine waits for a host's answer before it kills it: far longer than
/// opening a file or decoding a frame takes, short enough that a hung parser doesn't
/// hold a source for ever.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(20);

/// The environment variables a host keeps on this platform, by default; every other one
/// is dropped, so a host never sees the engine's tokens or configuration. These are what
/// the OS's media stack and the data folder (where OpenH264 is kept on Linux) need. On
/// Linux, `LIBVA_DRIVER_NAME` and `LIBVA_DRIVERS_PATH` choose and find the VA-API driver,
/// and `LD_LIBRARY_PATH` finds libva itself where it isn't installed system-wide; without
/// them a host could pick another driver than the engine's encoder does. None holds a
/// secret.
pub const KEPT_ENV: &[&str] = if cfg!(windows) {
    &[
        "SystemRoot",
        "SystemDrive",
        "windir",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "LOCALAPPDATA",
        "APPDATA",
        "PROGRAMDATA",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "CommonProgramFiles",
        "NUMBER_OF_PROCESSORS",
        "PROCESSOR_ARCHITECTURE",
    ]
} else {
    &[
        "HOME",
        "TMPDIR",
        "XDG_DATA_HOME",
        "XDG_RUNTIME_DIR",
        "LANG",
        "LC_ALL",
        "LIBVA_DRIVER_NAME",
        "LIBVA_DRIVERS_PATH",
        "LD_LIBRARY_PATH",
    ]
};

/// Runs the host's side: reads requests from `input`, runs them on `backend`, and
/// writes each reply to `output`, until `input` closes. The first request must be an
/// open; a host serves one file.
///
/// # Errors
/// Reading a request or writing a reply failed, or a request was malformed. The input
/// closing after the open is the normal end, not an error.
pub fn serve(
    backend: &dyn MediaDecoders,
    input: impl Read,
    output: impl Write,
) -> Result<(), WireError> {
    serve_confined(backend, &|_| Ok(()), input, output)
}

/// [`serve`], with `confine` run on the file's path once the open request is read and
/// before `backend` opens it: the host's chance to give up for good what reading that
/// one file doesn't need. If `confine` fails, the open fails with its error and nothing
/// is parsed.
///
/// # Errors
/// As [`serve`].
pub fn serve_confined(
    backend: &dyn MediaDecoders,
    confine: &dyn Fn(&Path) -> Result<(), PlatformError>,
    input: impl Read,
    output: impl Write,
) -> Result<(), WireError> {
    let mut input = BufReader::new(input);
    let mut output = BufWriter::new(output);
    let mut decoder = match wire::read_request(&mut input)? {
        Request::Open { path, config } => {
            match confine(Path::new(&path)).and_then(|()| backend.open(Path::new(&path), &config)) {
                Ok(decoder) => {
                    wire::write_reply(&mut output, &Reply::Opened(*decoder.info()))?;
                    decoder
                }
                Err(error) => {
                    wire::write_reply(&mut output, &Reply::Failed(error))?;
                    return Ok(());
                }
            }
        }
        _ => return Err(WireError::Malformed("the first request isn't an open")),
    };
    loop {
        let request = match wire::read_request(&mut input) {
            Ok(request) => request,
            Err(WireError::Io(error)) if error.kind() == std::io::ErrorKind::UnexpectedEof => {
                return Ok(());
            }
            Err(error) => return Err(error),
        };
        let reply = match request {
            Request::Open { .. } => Reply::Failed(PlatformError::InvalidState {
                what: "opening a file",
                state: "this media-file host already has one open",
            }),
            Request::NextVideo => decoder
                .next_video()
                .map_or_else(Reply::Failed, Reply::Video),
            Request::NextAudio => decoder
                .next_audio()
                .map_or_else(Reply::Failed, Reply::Audio),
            Request::Seek(to) => decoder
                .seek(to)
                .map_or_else(Reply::Failed, |()| Reply::Sought),
        };
        wire::write_reply(&mut output, &reply)?;
    }
}

/// Serves one file on this process's standard input and output with `backend`, as a
/// host's `main` does when its first argument is [`HOST_ARG`], and says how the host
/// ended. A failure goes to standard error.
pub fn run_host(backend: &dyn MediaDecoders) -> ExitCode {
    finish(serve(
        backend,
        std::io::stdin().lock(),
        std::io::stdout().lock(),
    ))
}

/// [`run_host`], confining the host with `confine` before it opens the file
/// ([`serve_confined`]), and sending its replies on `reply` rather than standard output.
///
/// `reply` is the host's standard output moved to a descriptor of its own, with standard
/// output then pointed at standard error (`take_reply_channel` in each platform crate):
/// a library that prints to standard output would otherwise corrupt a reply, and the
/// engine would kill the host. Take it first thing, before any library is loaded. If it
/// can't be taken the host serves nothing.
pub fn run_host_confined(
    backend: &dyn MediaDecoders,
    confine: &dyn Fn(&Path) -> Result<(), PlatformError>,
    reply: Result<std::fs::File, PlatformError>,
) -> ExitCode {
    match reply {
        Ok(reply) => finish(serve_confined(
            backend,
            confine,
            std::io::stdin().lock(),
            reply,
        )),
        Err(error) => {
            // Best effort: the exit code reports the failure either way.
            let _ = writeln!(
                std::io::stderr().lock(),
                "media-file host: taking its reply channel: {error}"
            );
            ExitCode::FAILURE
        }
    }
}

/// The host's exit code for how serving ended; a failure goes to standard error.
fn finish(served: Result<(), WireError>) -> ExitCode {
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // Best effort: the exit code reports the failure either way.
            let _ = writeln!(std::io::stderr().lock(), "media-file host: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Whether this process was started as a media-file host: its first argument is
/// [`HOST_ARG`].
#[must_use]
pub fn is_host() -> bool {
    std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == HOST_ARG)
}

/// What a [`HostLauncher`] starts: the host's executable, its arguments, its whole
/// environment (already cleared down to the kept variables) and the file it will open.
#[derive(Clone, Copy, Debug)]
pub struct HostCommand<'a> {
    /// The executable.
    pub exe: &'a Path,
    /// Its arguments, [`HOST_ARG`] first.
    pub args: &'a [OsString],
    /// Every variable the host gets; it inherits none.
    pub env: &'a [(OsString, OsString)],
    /// The file the host is about to be asked to open. A launcher whose host can't open
    /// files itself opens it here and hands the host the result.
    pub file: &'a Path,
}

/// A started host: the pipes to its standard input and output, and the process.
pub struct HostProcess {
    /// Its standard input.
    pub stdin: Box<dyn Write + Send>,
    /// Its standard output.
    pub stdout: Box<dyn Read + Send>,
    /// The process, which ends when this is killed.
    pub process: Box<dyn HostChild>,
}

impl std::fmt::Debug for HostProcess {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostProcess").finish_non_exhaustive()
    }
}

/// A host's process, as the engine side holds it.
pub trait HostChild: Send {
    /// Ends the process, if it hasn't ended, and waits until it has.
    fn kill(&mut self);
    /// How the process ended, or `None` while it runs.
    fn exit_status(&mut self) -> Option<String>;
}

impl HostChild for Child {
    fn kill(&mut self) {
        let _ = Child::kill(self);
        let _ = self.wait();
    }

    fn exit_status(&mut self) -> Option<String> {
        self.try_wait()
            .ok()
            .flatten()
            .map(|status| status.to_string())
    }
}

/// Starts media-file hosts: the seam between a plain child process and one the OS
/// confines from its first instruction.
pub trait HostLauncher: Send + Sync + std::fmt::Debug {
    /// Starts a host as `command` says, with its standard input and output piped and its
    /// standard error the engine's.
    ///
    /// # Errors
    /// The process can't be started, or the launcher can't open `command.file` for it
    /// (a missing file is [`PlatformError::NotFound`], as the decoders say it).
    fn launch(&self, command: &HostCommand<'_>) -> Result<HostProcess, PlatformError>;
}

/// The default [`HostLauncher`]: a plain child process through `std::process`, which
/// opens its file itself.
#[derive(Clone, Copy, Debug, Default)]
pub struct StdLauncher;

impl HostLauncher for StdLauncher {
    fn launch(&self, command: &HostCommand<'_>) -> Result<HostProcess, PlatformError> {
        let mut child = Command::new(command.exe)
            .args(command.args)
            .env_clear()
            .envs(command.env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|error| PlatformError::Os {
                call: "starting the media-file host",
                code: error.raw_os_error().map(i32::cast_unsigned),
                message: format!("{}: {error}", command.exe.display()),
            })?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            HostChild::kill(&mut child);
            return Err(host_failed("its pipes could not be opened"));
        };
        Ok(HostProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            process: Box::new(child),
        })
    }
}

/// A [`MediaDecoders`] that opens every file in a host process of its own (module
/// docs).
#[derive(Clone, Debug)]
pub struct IsolatedMediaDecoders {
    exe: PathBuf,
    args: Vec<OsString>,
    kept_env: Vec<OsString>,
    timeout: Duration,
    names: Names,
    launcher: Arc<dyn HostLauncher>,
}

impl IsolatedMediaDecoders {
    /// Hosts started as `exe` with [`HOST_ARG`], keeping [`KEPT_ENV`], by [`StdLauncher`].
    pub fn new(exe: impl Into<PathBuf>) -> Self {
        Self::with_args(exe, [HOST_ARG])
    }

    /// Hosts started as this process's own executable, which must check [`is_host`]
    /// first thing in its `main`.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the OS can't say where the executable is.
    pub fn of_this_exe() -> Result<Self, PlatformError> {
        std::env::current_exe()
            .map(Self::new)
            .map_err(|error| PlatformError::Os {
                call: "current_exe",
                code: error
                    .raw_os_error()
                    .and_then(|code| u32::try_from(code).ok()),
                message: error.to_string(),
            })
    }

    /// Hosts started as `exe` with `args`, keeping [`KEPT_ENV`], by [`StdLauncher`]: for
    /// a host binary whose arguments differ, such as a test's.
    pub fn with_args(
        exe: impl Into<PathBuf>,
        args: impl IntoIterator<Item = impl Into<OsString>>,
    ) -> Self {
        Self {
            exe: exe.into(),
            args: args.into_iter().map(Into::into).collect(),
            kept_env: KEPT_ENV.iter().map(OsString::from).collect(),
            timeout: REPLY_TIMEOUT,
            names: Names::default(),
            launcher: Arc::new(StdLauncher),
        }
    }

    /// Starts each host with `launcher` instead of [`StdLauncher`].
    #[must_use]
    pub fn with_launcher(mut self, launcher: Arc<dyn HostLauncher>) -> Self {
        self.launcher = launcher;
        self
    }

    /// Waits `timeout` for a host's answer instead of [`REPLY_TIMEOUT`].
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Also keeps the variable `name` in each host's environment.
    #[must_use]
    pub fn keeping_env(mut self, name: impl Into<OsString>) -> Self {
        self.kept_env.push(name.into());
        self
    }

    fn spawn(&self, file: &Path) -> Result<HostProcess, PlatformError> {
        let env: Vec<(OsString, OsString)> = self
            .kept_env
            .iter()
            .filter_map(|name| std::env::var_os(name).map(|value| (name.clone(), value)))
            .collect();
        self.launcher.launch(&HostCommand {
            exe: &self.exe,
            args: &self.args,
            env: &env,
            file,
        })
    }
}

impl MediaDecoders for IsolatedMediaDecoders {
    fn open(
        &self,
        path: &Path,
        config: &MediaDecoderConfig,
    ) -> Result<Box<dyn MediaDecoder>, PlatformError> {
        let Some(path_text) = path.to_str() else {
            return Err(PlatformError::Unsupported {
                what: format!("a media file whose path isn't UTF-8: {}", path.display()),
            });
        };
        let process = self.spawn(path)?;
        let host = Host::new(
            Some(process.process),
            process.stdin,
            process.stdout,
            self.timeout,
            &self.names,
        );
        open_in(host, path_text, config)
    }
}

/// Opens `path` in `host`.
fn open_in(
    mut host: Host,
    path: &str,
    config: &MediaDecoderConfig,
) -> Result<Box<dyn MediaDecoder>, PlatformError> {
    let request = Request::Open {
        path: path.to_owned(),
        config: *config,
    };
    match host.call(&request)? {
        Reply::Opened(info) => Ok(Box::new(IsolatedDecoder { host, info })),
        Reply::Failed(error) => Err(error),
        _ => Err(host.fail("it answered an open with something else")),
    }
}

/// Reads the host's replies on a thread of its own, so a call can wait with a timeout.
fn reader(stdout: impl Read + Send + 'static, names: Names) -> Receiver<Result<Reply, WireError>> {
    let (sender, receiver) = sync_channel(1);
    let spawned = std::thread::Builder::new()
        .name("jstream-media-host-reader".into())
        .spawn(move || {
            let mut stdout = BufReader::new(stdout);
            loop {
                let reply = wire::read_reply(&mut stdout, &names);
                let failed = reply.is_err();
                if sender.send(reply).is_err() || failed {
                    return;
                }
            }
        });
    // With no reader thread, the sender is gone: the first call finds the channel
    // closed, and the host is killed.
    drop(spawned);
    receiver
}

fn host_failed(why: &str) -> PlatformError {
    PlatformError::Os {
        call: "the media-file host",
        code: None,
        message: why.to_owned(),
    }
}

/// One running host, as the engine side holds it.
struct Host {
    /// The process, or `None` for a host on a thread (tests).
    child: Option<Box<dyn HostChild>>,
    stdin: BufWriter<Box<dyn Write + Send>>,
    replies: Receiver<Result<Reply, WireError>>,
    timeout: Duration,
    /// Why the host can't be used any more, once it can't.
    broken: Option<String>,
}

impl Host {
    fn new(
        child: Option<Box<dyn HostChild>>,
        stdin: impl Write + Send + 'static,
        stdout: impl Read + Send + 'static,
        timeout: Duration,
        names: &Names,
    ) -> Self {
        Self {
            child,
            stdin: BufWriter::new(Box::new(stdin)),
            replies: reader(stdout, names.clone()),
            timeout,
            broken: None,
        }
    }

    /// Sends `request` and waits for the reply.
    fn call(&mut self, request: &Request) -> Result<Reply, PlatformError> {
        if let Some(why) = &self.broken {
            return Err(host_failed(why));
        }
        if let Err(error) = wire::write_request(&mut self.stdin, request) {
            return Err(self.fail(&format!("it stopped taking requests ({error})")));
        }
        match self.replies.recv_timeout(self.timeout) {
            Ok(Ok(reply)) => Ok(reply),
            Ok(Err(WireError::Io(error))) => {
                let status = self.status();
                Err(self.fail(&format!("it stopped ({error}{status})")))
            }
            Ok(Err(error)) => Err(self.fail(&format!("it sent {error}"))),
            Err(RecvTimeoutError::Timeout) => Err(self.fail(&format!(
                "it didn't answer within {} ms",
                self.timeout.as_millis()
            ))),
            Err(RecvTimeoutError::Disconnected) => {
                let status = self.status();
                Err(self.fail(&format!("it stopped{status}")))
            }
        }
    }

    /// How the process ended, if it has.
    fn status(&mut self) -> String {
        match self.child.as_mut().and_then(|child| child.exit_status()) {
            Some(status) => format!(", {status}"),
            None => String::new(),
        }
    }

    /// Kills the host and keeps it from being used again.
    fn fail(&mut self, why: &str) -> PlatformError {
        self.end();
        self.broken = Some(why.to_owned());
        host_failed(why)
    }
}

impl Host {
    /// Kills the process and reaps it.
    fn end(&mut self) {
        if let Some(child) = &mut self.child {
            child.kill();
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.end();
    }
}

/// One file open in a host.
struct IsolatedDecoder {
    host: Host,
    info: MediaInfo,
}

impl MediaDecoder for IsolatedDecoder {
    fn info(&self) -> &MediaInfo {
        &self.info
    }

    fn next_video(&mut self) -> Result<Option<VideoFrame>, PlatformError> {
        match self.host.call(&Request::NextVideo)? {
            Reply::Video(frame) => Ok(frame),
            Reply::Failed(error) => Err(error),
            _ => Err(self
                .host
                .fail("it answered a video read with something else")),
        }
    }

    fn next_audio(&mut self) -> Result<Option<AudioBuffer>, PlatformError> {
        match self.host.call(&Request::NextAudio)? {
            Reply::Audio(block) => Ok(block),
            Reply::Failed(error) => Err(error),
            _ => Err(self
                .host
                .fail("it answered an audio read with something else")),
        }
    }

    fn seek(&mut self, to: MediaTime) -> Result<(), PlatformError> {
        match self.host.call(&Request::Seek(to))? {
            Reply::Sought => Ok(()),
            Reply::Failed(error) => Err(error),
            _ => Err(self.host.fail("it answered a seek with something else")),
        }
    }
}

#[cfg(test)]
mod tests;
