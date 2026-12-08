//! The media-file host's sandbox on Windows: an app container, chosen as the host is
//! started, which it can't leave.
//!
//! **Starting a host** ([`AppContainerHosts`], the engine's [`HostLauncher`]):
//! 1. The engine opens the file itself, for reading, and the host inherits that one
//!    handle: the host can't open the person's files, so it reads its own through it
//!    ([`MfMediaDecoders::open_file`](crate::MfMediaDecoders::open_file)). The handle's
//!    value is in the host's environment as [`FILE_ENV`]. A missing file fails here, as
//!    `NotFound`.
//! 2. The host starts in the app container [`APP_CONTAINER`], with no capabilities: the
//!    person's profile, documents and the data folder (with the control token, logs and
//!    collection) aren't open to it, nor the network, loopback included. Windows creates the
//!    container's profile the first time, and gives the container read and execute on the
//!    host's executable, the only file it is given (a folder that has no security, such as
//!    on FAT32, needs nothing, and one under Program Files is open to every app container
//!    already). It inherits only its pipes, the engine's standard error and the file,
//!    through an explicit handle list, starts in the system folder with no console (a
//!    console host would be a child process), and may start no process (the
//!    child-process policy). Its environment always has `LOCALAPPDATA`, which Windows
//!    points at the container's own folder and won't start a container process without.
//!
//! **In the host** ([`confine_media_host`], before it parses a byte): it checks it is in
//! an app container, and refuses to open the file if it isn't, so a host started some
//! other way never parses one with the person's rights. Then it puts itself in a job
//! object that allows no second process and keeps it from the clipboard, global atoms,
//! other processes' window handles, the desktop and system settings.
//!
//! What it can still do: read what Windows opens to every app (the system folder, the
//! machine's registry, Program Files), use the GPU and the codecs Media Foundation loads,
//! and send replies, which the engine checks. Saved credentials, stream keys among them,
//! aren't readable from an app container (the sandbox tests check a real one).
//!
//! While a host starts, its pipe ends and the file handle are briefly inheritable: a
//! process another thread starts at that moment without a handle list inherits copies,
//! which it can't use for more than the host could.

/// The app container media-file hosts run in. Windows derives its SID from the name.
#[cfg(windows)]
pub const APP_CONTAINER: &str = "JStream.MediaHost";

/// The environment variable that gives a host its file's inherited handle, in decimal.
#[cfg(windows)]
pub const FILE_ENV: &str = "JSTREAM_MEDIA_FILE";

/// Appends `arg` to a command line as the C runtime's parser reads it back: quoted when it
/// is empty or has a space, tab or quote, with backslashes doubled only before a quote.
#[cfg(any(windows, test))]
fn push_arg(line: &mut Vec<u16>, arg: &[u16]) {
    const QUOTE: u16 = b'"' as u16;
    const BACKSLASH: u16 = b'\\' as u16;
    if !line.is_empty() {
        line.push(u16::from(b' '));
    }
    let plain = !arg.is_empty()
        && !arg
            .iter()
            .any(|&c| c == QUOTE || c == u16::from(b' ') || c == u16::from(b'\t'));
    if plain {
        line.extend_from_slice(arg);
        return;
    }
    line.push(QUOTE);
    let mut backslashes = 0;
    for &c in arg {
        if c == BACKSLASH {
            backslashes += 1;
            continue;
        }
        let doubled = if c == QUOTE {
            backslashes * 2 + 1
        } else {
            backslashes
        };
        line.extend(std::iter::repeat_n(BACKSLASH, doubled));
        backslashes = 0;
        line.push(c);
    }
    line.extend(std::iter::repeat_n(BACKSLASH, backslashes * 2));
    line.push(QUOTE);
}

/// A `CREATE_UNICODE_ENVIRONMENT` block: `name=value` strings, each NUL-ended, sorted by
/// name without regard to case as Windows expects, then one more NUL. Names that hold `=`
/// or are empty are left out.
#[cfg(any(windows, test))]
fn env_block(vars: &[(Vec<u16>, Vec<u16>)]) -> Vec<u16> {
    let upper = |name: &[u16]| -> Vec<u16> {
        name.iter()
            .map(|&c| match u8::try_from(c) {
                Ok(byte) => u16::from(byte.to_ascii_uppercase()),
                Err(_) => c,
            })
            .collect()
    };
    let mut sorted: Vec<&(Vec<u16>, Vec<u16>)> = vars
        .iter()
        .filter(|(name, _)| !name.is_empty() && !name.contains(&u16::from(b'=')))
        .collect();
    sorted.sort_by_key(|(name, _)| upper(name));
    let mut block = Vec::new();
    for (name, value) in sorted {
        block.extend_from_slice(name);
        block.push(u16::from(b'='));
        block.extend_from_slice(value);
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// The handle value in [`FILE_ENV`]'s text.
#[cfg(any(windows, test))]
fn parse_handle(text: &str) -> Option<usize> {
    text.parse::<usize>().ok().filter(|&value| value != 0)
}

#[cfg(windows)]
pub use os::{AppContainerHosts, InheritedFileDecoders, confine_media_host, take_reply_channel};

#[cfg(windows)]
mod os {
    use std::fs::File;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::sync::{Mutex, PoisonError};

    use jstream_platform::media_host::{HostChild, HostCommand, HostLauncher, HostProcess};
    use jstream_platform::{MediaDecoder, MediaDecoderConfig, MediaDecoders, PlatformError};
    use windows::Win32::Foundation::{
        DUPLICATE_SAME_ACCESS, DuplicateHandle, ERROR_ALREADY_EXISTS, ERROR_SUCCESS, HANDLE,
        HANDLE_FLAG_INHERIT, HANDLE_FLAGS, HLOCAL, LocalFree, STILL_ACTIVE, SetHandleInformation,
        WAIT_ABANDONED, WAIT_OBJECT_0,
    };
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW,
        EXPLICIT_ACCESS_W, GRANT_ACCESS, GetNamedSecurityInfoW, NO_MULTIPLE_TRUSTEE,
        SDDL_REVISION_1, SE_FILE_OBJECT, SetEntriesInAclW, SetNamedSecurityInfoW, TRUSTEE_IS_SID,
        TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
    };
    use windows::Win32::Security::Isolation::{
        CreateAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
    };
    use windows::Win32::Security::{
        ACL, DACL_SECURITY_INFORMATION, FreeSid, GetTokenInformation, NO_INHERITANCE,
        PSECURITY_DESCRIPTOR, PSID, SECURITY_CAPABILITIES, TOKEN_QUERY, TokenIsAppContainer,
    };
    use windows::Win32::Storage::FileSystem::{
        FILE_GENERIC_EXECUTE, FILE_GENERIC_READ, FILE_TYPE_DISK, GetFileType,
    };
    use windows::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE, SetStdHandle,
    };
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS,
        JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_UILIMIT_DESKTOP,
        JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS,
        JOB_OBJECT_UILIMIT_GLOBALATOMS, JOB_OBJECT_UILIMIT_HANDLES,
        JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
        JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_UI_RESTRICTIONS,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions,
        JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows::Win32::System::Threading::{
        CREATE_UNICODE_ENVIRONMENT, CreateMutexW, CreateProcessW, DETACHED_PROCESS,
        DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
        GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
        LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcessToken, PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
        PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
        PROCESS_INFORMATION, ReleaseMutex, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess,
        UpdateProcThreadAttribute, WaitForSingleObject,
    };
    use windows::core::{PCWSTR, PWSTR, w};

    use super::{APP_CONTAINER, FILE_ENV, env_block, parse_handle, push_arg};
    use crate::com::OsResult;
    use crate::vcam::shared::Handle;

    /// `PROCESS_CREATION_CHILD_PROCESS_RESTRICTED` (`winbase.h`): the process may create
    /// no child process.
    const CHILD_PROCESS_RESTRICTED: u32 = 1;
    /// What [`PlatformError::NotFound`] names, as the decoders do.
    const KIND: &str = "media file";

    fn wide(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().collect()
    }

    fn nul(text: &std::ffi::OsStr) -> Vec<u16> {
        text.encode_wide().chain(Some(0)).collect()
    }

    fn io_error(call: &'static str, error: &std::io::Error) -> PlatformError {
        PlatformError::Os {
            call,
            code: error.raw_os_error().map(i32::cast_unsigned),
            message: error.to_string(),
        }
    }

    /// Memory `LocalAlloc`ed by a Windows call, freed when dropped.
    struct Local(*mut core::ffi::c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the call that returned it allocated it with `LocalAlloc`, and
                // it is freed once, here.
                unsafe { LocalFree(Some(HLOCAL(self.0))) };
            }
        }
    }

    /// The app container's SID, as the profile calls return it, freed with `FreeSid`.
    struct ContainerSid(PSID);

    // SAFETY: the SID is plain memory this value owns and never changes.
    unsafe impl Send for ContainerSid {}
    // SAFETY: as above; it is only read.
    unsafe impl Sync for ContainerSid {}

    impl Drop for ContainerSid {
        fn drop(&mut self) {
            // SAFETY: both profile calls return a SID to be freed with `FreeSid`, once.
            unsafe { FreeSid(self.0) };
        }
    }

    /// Starts media-file hosts in the app container [`APP_CONTAINER`] (module docs): the
    /// engine's [`HostLauncher`] on Windows.
    pub struct AppContainerHosts {
        sid: ContainerSid,
        /// The SID as text, to find it in a file's access list.
        sid_text: String,
        /// The executables already opened to the container.
        granted: Mutex<Vec<PathBuf>>,
    }

    impl std::fmt::Debug for AppContainerHosts {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("AppContainerHosts")
                .field("sid", &self.sid_text)
                .finish_non_exhaustive()
        }
    }

    /// The named mutex every JStream process holds while it creates or finds the
    /// container's profile, so none launches into a profile another is still creating.
    struct ProfileLock(Handle);

    impl ProfileLock {
        fn acquire() -> Result<Self, PlatformError> {
            // SAFETY: the name is a NUL-terminated constant; no security attributes.
            let mutex = Handle(
                unsafe { CreateMutexW(None, false, w!("Local\\JStream.MediaHost.Profile")) }
                    .os("CreateMutexW")?,
            );
            // SAFETY: the mutex handle is live. An abandoned mutex (its holder died) is
            // still ours, and the profile call after it is safe to repeat.
            let waited = unsafe { WaitForSingleObject(mutex.0, INFINITE) };
            if waited != WAIT_OBJECT_0 && waited != WAIT_ABANDONED {
                return Err(PlatformError::Os {
                    call: "WaitForSingleObject",
                    code: Some(waited.0),
                    message: "waiting for the media-file host's profile lock".into(),
                });
            }
            Ok(Self(mutex))
        }
    }

    impl Drop for ProfileLock {
        fn drop(&mut self) {
            // SAFETY: this thread owns the mutex (acquired above) and releases it once.
            let _ = unsafe { ReleaseMutex(self.0.0) };
        }
    }

    impl AppContainerHosts {
        /// The launcher, creating the container's profile if this user has none yet.
        ///
        /// # Errors
        /// [`PlatformError::Os`] when Windows can't derive the container's SID.
        pub fn new() -> Result<Self, PlatformError> {
            let name = nul(APP_CONTAINER.as_ref());
            let display = nul("JStream media-file host".as_ref());
            // Another thread or process may be creating the profile now; a SID derived
            // before it is done names a container Windows can't start a process in yet.
            let _creating = ProfileLock::acquire()?;
            // SAFETY: the strings are NUL-terminated and outlive the call; no
            // capabilities are given.
            let created = unsafe {
                CreateAppContainerProfile(
                    PCWSTR(name.as_ptr()),
                    PCWSTR(display.as_ptr()),
                    PCWSTR(display.as_ptr()),
                    None,
                )
            };
            let sid = match created {
                Ok(sid) => sid,
                Err(error) => {
                    // The profile exists already (or, should another creator slip past
                    // the lock, Windows answers E_UNEXPECTED). Either way the SID is
                    // derived from the name; a profile that truly can't be made shows
                    // when a host fails to start.
                    if error.code() != ERROR_ALREADY_EXISTS.to_hresult() {
                        tracing::debug!(%error, "CreateAppContainerProfile; deriving the SID");
                    }
                    // SAFETY: as above.
                    unsafe { DeriveAppContainerSidFromAppContainerName(PCWSTR(name.as_ptr())) }
                        .os("DeriveAppContainerSidFromAppContainerName")?
                }
            };
            let sid = ContainerSid(sid);
            let mut text = PWSTR::null();
            // SAFETY: `sid` is valid; `text` receives a string freed by `Local` below.
            unsafe { ConvertSidToStringSidW(sid.0, &raw mut text) }.os("ConvertSidToStringSidW")?;
            let _text = Local(text.0.cast());
            // SAFETY: on success `text` is a NUL-terminated wide string.
            let sid_text = unsafe { text.to_string() }.unwrap_or_default();
            Ok(Self {
                sid,
                sid_text,
                granted: Mutex::new(Vec::new()),
            })
        }

        /// Gives the container read and execute on `exe`, once per launcher, unless its
        /// access list names the container already. A failure is logged and the start
        /// goes on: on a drive without security, or under Program Files, none is needed,
        /// and otherwise the start itself fails and says so.
        fn open_to_container(&self, exe: &Path) {
            let mut granted = self.granted.lock().unwrap_or_else(PoisonError::into_inner);
            if granted.iter().any(|done| done == exe) {
                return;
            }
            match grant(exe, &self.sid, &self.sid_text) {
                Ok(()) => granted.push(exe.to_owned()),
                Err(error) => tracing::warn!(
                    %error,
                    exe = %exe.display(),
                    "could not open the media-file host's executable to its app container"
                ),
            }
        }
    }

    /// Adds an access-allowed entry for `sid` (read and execute) to `exe`'s access list,
    /// unless one is there.
    fn grant(exe: &Path, sid: &ContainerSid, sid_text: &str) -> Result<(), PlatformError> {
        let name = nul(exe.as_os_str());
        let mut dacl: *mut ACL = std::ptr::null_mut();
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `name` is a NUL-terminated path; `descriptor` receives a buffer freed
        // by `Local` below, and `dacl` points into it.
        unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(name.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(&raw mut dacl),
                None,
                &raw mut descriptor,
            )
        }
        .ok()
        .os("GetNamedSecurityInfoW")?;
        let _descriptor = Local(descriptor.0);
        let mut text = PWSTR::null();
        // SAFETY: `descriptor` is valid; `text` receives a string freed below.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                DACL_SECURITY_INFORMATION,
                &raw mut text,
                None,
            )
        }
        .os("ConvertSecurityDescriptorToStringSecurityDescriptorW")?;
        let _text = Local(text.0.cast());
        // SAFETY: on success `text` is a NUL-terminated wide string.
        let sddl = unsafe { text.to_string() }.unwrap_or_default();
        if dacl.is_null() || sddl.contains(sid_text) {
            // No access list at all lets everyone in.
            return Ok(());
        }
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: (FILE_GENERIC_READ | FILE_GENERIC_EXECUTE).0,
            grfAccessMode: GRANT_ACCESS,
            grfInheritance: NO_INHERITANCE,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: std::ptr::null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: PWSTR(sid.0.0.cast()),
            },
        };
        let mut merged: *mut ACL = std::ptr::null_mut();
        // SAFETY: `entry` names a live SID; `dacl` is the file's list read above, and
        // `merged` receives a new list freed by `Local` below.
        let status = unsafe { SetEntriesInAclW(Some(&[entry]), Some(dacl), &raw mut merged) };
        if status != ERROR_SUCCESS {
            return Err(PlatformError::Os {
                call: "SetEntriesInAclW",
                code: Some(status.0),
                message: windows::core::Error::from(status.to_hresult()).message(),
            });
        }
        let _merged = Local(merged.cast());
        // SAFETY: `name` and `merged` are valid for the call. Only the explicit entries
        // change; inherited ones are kept.
        unsafe {
            SetNamedSecurityInfoW(
                PCWSTR(name.as_ptr()),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                None,
                None,
                Some(merged),
                None,
            )
        }
        .ok()
        .os("SetNamedSecurityInfoW")
    }

    /// Makes `handle` inheritable, or not.
    fn inheritable(handle: HANDLE, on: bool) -> Result<(), PlatformError> {
        let flags = if on {
            HANDLE_FLAG_INHERIT
        } else {
            HANDLE_FLAGS(0)
        };
        // SAFETY: `handle` is a live handle this process owns.
        unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, flags) }
            .os("SetHandleInformation")
    }

    /// A process attribute list, deleted when dropped. The values it points to must
    /// outlive it.
    struct Attributes {
        buffer: Vec<usize>,
    }

    impl Attributes {
        fn new(count: u32) -> Result<Self, PlatformError> {
            let mut size = 0usize;
            // SAFETY: a size query: no list, `size` receives the bytes needed. It
            // "fails" with ERROR_INSUFFICIENT_BUFFER by design.
            let _ = unsafe { InitializeProcThreadAttributeList(None, count, None, &raw mut size) };
            let mut buffer = vec![0usize; size.div_ceil(size_of::<usize>())];
            let list = LPPROC_THREAD_ATTRIBUTE_LIST(buffer.as_mut_ptr().cast());
            // SAFETY: `buffer` has at least `size` bytes, pointer-aligned.
            unsafe { InitializeProcThreadAttributeList(Some(list), count, None, &raw mut size) }
                .os("InitializeProcThreadAttributeList")?;
            Ok(Self { buffer })
        }

        fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
            LPPROC_THREAD_ATTRIBUTE_LIST(self.buffer.as_mut_ptr().cast())
        }

        /// Sets `attribute` to the `size` bytes at `value`, which must outlive the list.
        fn set(
            &mut self,
            attribute: u32,
            value: *const core::ffi::c_void,
            size: usize,
        ) -> Result<(), PlatformError> {
            // SAFETY: the list was initialised in `new`; the caller keeps `value` alive
            // for as long as the list is used.
            unsafe {
                UpdateProcThreadAttribute(
                    self.list(),
                    0,
                    attribute as usize,
                    Some(value),
                    size,
                    None,
                    None,
                )
            }
            .os("UpdateProcThreadAttribute")
        }
    }

    impl Drop for Attributes {
        fn drop(&mut self) {
            // SAFETY: the list was initialised in `new` and is deleted once.
            unsafe { DeleteProcThreadAttributeList(self.list()) };
        }
    }

    /// A host process started in the container.
    struct ContainedChild(Handle);

    impl HostChild for ContainedChild {
        fn kill(&mut self) {
            // SAFETY: the process handle is live and has terminate and synchronize
            // rights (its creator's). Ending an ended process fails harmlessly.
            unsafe {
                let _ = TerminateProcess(self.0.0, 1);
                let _ = WaitForSingleObject(self.0.0, INFINITE);
            }
        }

        fn exit_status(&mut self) -> Option<String> {
            // SAFETY: plain call on the live process handle.
            if unsafe { WaitForSingleObject(self.0.0, 0) } != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0u32;
            // SAFETY: as above; `code` is a valid out-pointer.
            unsafe { GetExitCodeProcess(self.0.0, &raw mut code) }.ok()?;
            (code != STILL_ACTIVE.0.cast_unsigned()).then(|| format!("exit code: {code:#x}"))
        }
    }

    impl HostLauncher for AppContainerHosts {
        fn launch(&self, command: &HostCommand<'_>) -> Result<HostProcess, PlatformError> {
            let file = File::open(command.file).map_err(|error| {
                if error.kind() == std::io::ErrorKind::NotFound {
                    PlatformError::NotFound {
                        kind: KIND,
                        id: command.file.display().to_string(),
                    }
                } else {
                    io_error("opening the media file", &error)
                }
            })?;
            self.open_to_container(command.exe);
            let (host_in, engine_in) = std::io::pipe().map_err(|e| io_error("CreatePipe", &e))?;
            let (engine_out, host_out) = std::io::pipe().map_err(|e| io_error("CreatePipe", &e))?;
            let host_in = OwnedHandle::from(host_in);
            let host_out = OwnedHandle::from(host_out);
            let file = OwnedHandle::from(file);
            let stderr = inheritable_stderr();
            let mut handles = vec![
                HANDLE(host_in.as_raw_handle()),
                HANDLE(host_out.as_raw_handle()),
                HANDLE(file.as_raw_handle()),
            ];
            for &handle in &handles {
                inheritable(handle, true)?;
            }
            if let Some(stderr) = &stderr {
                handles.push(stderr.0);
            }

            let mut env: Vec<(Vec<u16>, Vec<u16>)> = command
                .env
                .iter()
                .filter(|(name, _)| name != FILE_ENV)
                .map(|(name, value)| (wide(name), wide(value)))
                .collect();
            // Windows points LOCALAPPDATA at the container's own folder as it starts the
            // process, and refuses to start it without the variable to rewrite.
            if !env
                .iter()
                .any(|(name, _)| name == &wide("LOCALAPPDATA".as_ref()))
                && let Some(value) = std::env::var_os("LOCALAPPDATA")
            {
                env.push((wide("LOCALAPPDATA".as_ref()), wide(&value)));
            }
            let handle_value = file.as_raw_handle() as usize;
            env.push((
                wide(FILE_ENV.as_ref()),
                wide(handle_value.to_string().as_ref()),
            ));
            let env = env_block(&env);

            let mut line = Vec::new();
            push_arg(&mut line, &wide(command.exe.as_os_str()));
            for arg in command.args {
                push_arg(&mut line, &wide(arg));
            }
            line.push(0);

            let system = command
                .env
                .iter()
                .find(|(name, _)| name.eq_ignore_ascii_case("SystemRoot"))
                .map(|(_, value)| PathBuf::from(value))
                .or_else(|| std::env::var_os("SystemRoot").map(PathBuf::from))
                .unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
                .join("System32");
            let system = nul(system.as_os_str());
            let exe = nul(command.exe.as_os_str());

            let capabilities = SECURITY_CAPABILITIES {
                AppContainerSid: self.sid.0,
                Capabilities: std::ptr::null_mut(),
                CapabilityCount: 0,
                Reserved: 0,
            };
            let policy = CHILD_PROCESS_RESTRICTED;
            let mut attributes = Attributes::new(3)?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
                (&raw const capabilities).cast(),
                size_of::<SECURITY_CAPABILITIES>(),
            )?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                handles.as_ptr().cast(),
                size_of_val(handles.as_slice()),
            )?;
            attributes.set(
                PROC_THREAD_ATTRIBUTE_CHILD_PROCESS_POLICY,
                (&raw const policy).cast(),
                size_of::<u32>(),
            )?;

            let mut startup = STARTUPINFOEXW::default();
            startup.StartupInfo.cb = u32::try_from(size_of::<STARTUPINFOEXW>()).unwrap_or(u32::MAX);
            startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
            startup.StartupInfo.hStdInput = HANDLE(host_in.as_raw_handle());
            startup.StartupInfo.hStdOutput = HANDLE(host_out.as_raw_handle());
            startup.StartupInfo.hStdError = stderr.as_ref().map_or(HANDLE::default(), |h| h.0);
            startup.lpAttributeList = attributes.list();
            let mut info = PROCESS_INFORMATION::default();
            // SAFETY: every string is NUL-terminated and, like the attribute list and the
            // values it points to, lives until the call returns; `line` is writable, as
            // CreateProcessW needs; `info` receives two handles owned below.
            let started = unsafe {
                CreateProcessW(
                    PCWSTR(exe.as_ptr()),
                    Some(PWSTR(line.as_mut_ptr())),
                    None,
                    None,
                    true,
                    EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | DETACHED_PROCESS,
                    Some(env.as_ptr().cast()),
                    PCWSTR(system.as_ptr()),
                    &raw const startup.StartupInfo,
                    &raw mut info,
                )
            };
            drop(attributes);
            started.map_err(|error| PlatformError::Os {
                call: "starting the media-file host in its app container",
                code: Some(error.code().0.cast_unsigned()),
                message: format!("{}: {}", command.exe.display(), error.message()),
            })?;
            drop(Handle(info.hThread));
            // The host has its copies; the engine's close with these.
            drop((host_in, host_out, file, stderr));
            Ok(HostProcess {
                stdin: Box::new(engine_in),
                stdout: Box::new(engine_out),
                process: Box::new(ContainedChild(Handle(info.hProcess))),
            })
        }
    }

    /// An inheritable copy of this process's standard error, if it has one.
    fn inheritable_stderr() -> Option<Handle> {
        let own = HANDLE(std::io::stderr().as_raw_handle());
        if own.is_invalid() || own.0.is_null() {
            return None;
        }
        let mut copy = HANDLE::default();
        // SAFETY: both process handles are the current-process pseudo-handle; `own` is
        // this process's live standard error, and `copy` receives a handle owned below.
        unsafe {
            DuplicateHandle(
                GetCurrentProcess(),
                own,
                GetCurrentProcess(),
                &raw mut copy,
                0,
                true,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .ok()?;
        Some(Handle(copy))
    }

    /// The media-file host's decoders: Media Foundation on the file the engine opened
    /// for it and passed as [`FILE_ENV`]. Each host serves one file, so the first open
    /// takes the handle; there is no second. The path an open names is only the file's
    /// name, for its extension and for errors: nothing is opened by path.
    #[derive(Debug)]
    pub struct InheritedFileDecoders {
        file: Mutex<Option<File>>,
    }

    impl InheritedFileDecoders {
        /// The decoders on the file this process inherited, if [`FILE_ENV`] names a disk
        /// file's handle.
        pub fn from_env() -> Self {
            Self {
                file: Mutex::new(inherited_file()),
            }
        }
    }

    impl MediaDecoders for InheritedFileDecoders {
        fn open(
            &self,
            path: &Path,
            config: &MediaDecoderConfig,
        ) -> Result<Box<dyn MediaDecoder>, PlatformError> {
            let file = self
                .file
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .ok_or(PlatformError::InvalidState {
                    what: "opening a media file",
                    state: "this media-file host wasn't given one, or has opened it",
                })?;
            crate::MfMediaDecoders::new().open_file(file, path, config)
        }
    }

    /// The file this process inherited, from [`FILE_ENV`]: only a handle to a disk file
    /// is taken.
    pub(super) fn inherited_file() -> Option<File> {
        let value = parse_handle(&std::env::var(FILE_ENV).ok()?)?;
        let handle = HANDLE(value as *mut core::ffi::c_void);
        // SAFETY: plain query; an invalid handle answers "unknown".
        if unsafe { GetFileType(handle) } != FILE_TYPE_DISK {
            return None;
        }
        // Don't pass it on to anything this process starts.
        inheritable(handle, false).ok()?;
        // SAFETY: the engine passed this handle for this process to own, and it is a
        // live disk file's (checked above); nothing else here takes it.
        Some(unsafe { File::from_raw_handle(handle.0) })
    }

    // The C runtime's descriptor calls (`io.h`), for what a library prints with `printf`.
    unsafe extern "C" {
        fn _dup2(from: i32, to: i32) -> i32;
        fn _close(fd: i32) -> i32;
    }

    /// Moves this process's standard output, a media-file host's reply channel, to a
    /// handle of its own, and points standard output (the process's and the C runtime's)
    /// at standard error, so whatever a library prints goes to the engine's log instead
    /// of into a reply. Call it once, first thing, before any library is loaded; the host
    /// replies on what it returns (`jstream_platform::media_host::run_host_confined`).
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the handle can't be copied or standard output can't be
    /// moved.
    pub fn take_reply_channel() -> Result<File, PlatformError> {
        use std::os::windows::io::AsHandle as _;
        let reply = std::io::stdout()
            .as_handle()
            .try_clone_to_owned()
            .map_err(|error| io_error("DuplicateHandle", &error))?;
        // SAFETY: both calls only read or write this process's standard-handle slots.
        let stderr = unsafe { GetStdHandle(STD_ERROR_HANDLE) }.os("GetStdHandle")?;
        // SAFETY: as above.
        unsafe { SetStdHandle(STD_OUTPUT_HANDLE, stderr) }.os("SetStdHandle")?;
        // SAFETY: plain C-runtime descriptor numbers. If standard error has no
        // descriptor, standard output's is closed instead, so a `printf` fails rather
        // than writing into a reply; `reply` is a copy, so closing doesn't touch it.
        unsafe {
            if _dup2(2, 1) != 0 {
                _close(1);
            }
        }
        Ok(File::from(reply))
    }

    /// Confines this process, a media-file host about to open a file (module docs). Call
    /// it once, before the file is parsed.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] when this process isn't in an app container, and
    /// [`PlatformError::Os`] when a step fails; the host then opens nothing.
    pub fn confine_media_host(_file: &Path) -> Result<(), PlatformError> {
        if !in_app_container()? {
            return Err(PlatformError::Unsupported {
                what: "a media-file host outside its app container".into(),
            });
        }
        confine_to_job()
    }

    /// Whether this process's token is an app container's.
    fn in_app_container() -> Result<bool, PlatformError> {
        let mut token = HANDLE::default();
        // SAFETY: the current-process pseudo-handle is always valid; `token` receives a
        // handle owned by `Handle` below.
        unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw mut token) }
            .os("OpenProcessToken")?;
        let token = Handle(token);
        let mut contained = 0u32;
        let mut written = 0u32;
        // SAFETY: `token` was opened for query; `contained` is the u32 this class
        // returns, with its size.
        unsafe {
            GetTokenInformation(
                token.0,
                TokenIsAppContainer,
                Some((&raw mut contained).cast()),
                u32::try_from(size_of::<u32>()).unwrap_or(u32::MAX),
                &raw mut written,
            )
        }
        .os("GetTokenInformation")?;
        Ok(contained != 0)
    }

    /// Puts this process in a job that allows no second process and no shared UI state.
    fn confine_to_job() -> Result<(), PlatformError> {
        // SAFETY: plain call; no security attributes, no name.
        let job = Handle(unsafe { CreateJobObjectW(None, None) }.os("CreateJobObjectW")?);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        // SAFETY: `limits` is the struct this information class takes, and lives for the
        // call; the size passed is its size.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                u32::try_from(size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>())
                    .unwrap_or(u32::MAX),
            )
        }
        .os("SetInformationJobObject")?;
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
            UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
                | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
                | JOB_OBJECT_UILIMIT_EXITWINDOWS
                | JOB_OBJECT_UILIMIT_GLOBALATOMS
                | JOB_OBJECT_UILIMIT_HANDLES
                | JOB_OBJECT_UILIMIT_READCLIPBOARD
                | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
                | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
        };
        // SAFETY: as above, for the UI restrictions' struct.
        unsafe {
            SetInformationJobObject(
                job.0,
                JobObjectBasicUIRestrictions,
                (&raw const ui).cast(),
                u32::try_from(size_of::<JOBOBJECT_BASIC_UI_RESTRICTIONS>()).unwrap_or(u32::MAX),
            )
        }
        .os("SetInformationJobObject")?;
        // SAFETY: the job handle is live, and the current-process pseudo-handle always is.
        // The job lives on while this process is in it, after `job` closes.
        unsafe { AssignProcessToJobObject(job.0, GetCurrentProcess()) }
            .os("AssignProcessToJobObject")
    }
}

#[cfg(test)]
mod tests;
