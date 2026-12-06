//! The media-file host's sandbox on Windows: [`confine_media_host`] narrows the host,
//! for good, before it parses a byte of its file.
//!
//! In order, while the host still has the person's own rights:
//! 1. JStream's data folder (the control token, logs and collection) gets a
//!    medium-integrity label with no-read-up, inherited by everything in it, once: a
//!    process below medium integrity can then neither read nor write it. Every other
//!    JStream process runs at medium integrity, so nothing else changes.
//! 2. The host puts itself in a job object that allows no second process (so it can run
//!    no program) and keeps it from the clipboard, global atoms, other processes' window
//!    handles, the desktop and system settings.
//! 3. The host lowers its own token to low integrity. From then on it can't write any
//!    file, registry key or process at medium integrity (no-write-up), read the data
//!    folder or drive other windows.
//!
//! What it can still do is read files the person can, its own included, read the
//! person's saved credentials (Credential Manager answers a low integrity caller, so the
//! stream keys too), and use the network: Windows gives a process no way to give those
//! up by itself (an app container would, but it must be chosen when the process is
//! started, and it could read no media file the person hasn't shared with it). Every
//! reply it sends is checked by the engine.

/// Whether `sddl`, a descriptor's label part as SDDL text, already gives the object a
/// medium or higher integrity label with no-read-up that its children inherit.
#[cfg(any(windows, test))]
fn labelled_no_read_up(sddl: &str) -> bool {
    sddl.split('(')
        .filter_map(|ace| ace.split(')').next())
        .any(|ace| {
            let fields: Vec<&str> = ace.split(';').collect();
            matches!(fields.as_slice(), ["ML", flags, rights, _, _, level, ..]
                if flags.contains("OI")
                    && flags.contains("CI")
                    && rights.contains("NR")
                    && matches!(*level, "ME" | "MP" | "HI" | "SI"))
        })
}

#[cfg(windows)]
pub use os::confine_media_host;

#[cfg(windows)]
mod os {
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use jstream_platform::PlatformError;
    use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
    use windows::Win32::Security::Authorization::{
        ConvertSecurityDescriptorToStringSecurityDescriptorW,
        ConvertStringSecurityDescriptorToSecurityDescriptorW, ConvertStringSidToSidW,
        GetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
    };
    use windows::Win32::Security::{
        ACL, GetLengthSid, GetSecurityDescriptorSacl, LABEL_SECURITY_INFORMATION,
        PSECURITY_DESCRIPTOR, PSID, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel,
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
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    use windows::core::{PCWSTR, PWSTR, w};

    use super::labelled_no_read_up;
    use crate::com::OsResult;
    use crate::vcam::shared::Handle;

    /// Medium integrity, no-read-up (and the default no-write-up), inherited by files
    /// and folders.
    const DATA_FOLDER_LABEL: PCWSTR = w!("S:(ML;OICI;NWNR;;;ME)");
    /// `SE_GROUP_INTEGRITY` (`winnt.h`): the SID is an integrity level.
    const SE_GROUP_INTEGRITY: u32 = 0x20;
    /// The low integrity level's SID.
    const LOW_INTEGRITY: PCWSTR = w!("S-1-16-4096");

    /// Memory `LocalAlloc`ed by a Windows call, freed when dropped.
    struct Local(*mut core::ffi::c_void);

    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: the call that returned it allocated it with `LocalAlloc`, and it
                // is freed once, here.
                unsafe { LocalFree(Some(HLOCAL(self.0))) };
            }
        }
    }

    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }

    /// Confines this process, a media-file host about to open a file, for the rest of
    /// its life (module docs). Call it once, before the file is parsed.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when a step fails; the host then opens nothing. A data
    /// folder that doesn't exist yet, or whose label can't be set (a drive without
    /// security, such as FAT32), is left as it is and named on standard error.
    pub fn confine_media_host(_file: &Path) -> Result<(), PlatformError> {
        if let Some(folder) = jstream_platform::paths::data_dir().filter(|folder| folder.is_dir())
            && let Err(error) = label_data_folder(&folder)
        {
            use std::io::Write as _;
            // Best effort: the host's standard error is the engine's log.
            let _ = writeln!(
                std::io::stderr().lock(),
                "media-file host: the data folder keeps its access ({error})"
            );
        }
        confine_to_job()?;
        lower_integrity()
    }

    /// Gives `folder` [`DATA_FOLDER_LABEL`], unless it already has one like it.
    fn label_data_folder(folder: &Path) -> Result<(), PlatformError> {
        let name = wide(folder);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `name` is a NUL-terminated path that outlives the call, and
        // `descriptor` receives a buffer the call allocates, freed by `Local` below.
        unsafe {
            GetNamedSecurityInfoW(
                PCWSTR(name.as_ptr()),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                None,
                None,
                None,
                None,
                &raw mut descriptor,
            )
        }
        .ok()
        .os("GetNamedSecurityInfoW")?;
        let _descriptor = Local(descriptor.0);
        let mut text = PWSTR::null();
        // SAFETY: `descriptor` is the valid descriptor read above; `text` receives a
        // string the call allocates, freed by `Local` below.
        unsafe {
            ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                SDDL_REVISION_1,
                LABEL_SECURITY_INFORMATION,
                &raw mut text,
                None,
            )
        }
        .os("ConvertSecurityDescriptorToStringSecurityDescriptorW")?;
        let _text = Local(text.0.cast());
        // SAFETY: on success `text` is a NUL-terminated wide string.
        let sddl = unsafe { text.to_string() }.unwrap_or_default();
        if labelled_no_read_up(&sddl) {
            return Ok(());
        }
        let mut label = PSECURITY_DESCRIPTOR::default();
        // SAFETY: the SDDL is a constant NUL-terminated string; `label` receives a
        // buffer the call allocates, freed by `Local` below.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                DATA_FOLDER_LABEL,
                SDDL_REVISION_1,
                &raw mut label,
                None,
            )
        }
        .os("ConvertStringSecurityDescriptorToSecurityDescriptorW")?;
        let _label = Local(label.0);
        let mut present = windows::core::BOOL(0);
        let mut defaulted = windows::core::BOOL(0);
        let mut sacl: *mut ACL = std::ptr::null_mut();
        // SAFETY: `label` is the valid descriptor made above; the out pointers are valid,
        // and `sacl` points into `label`, which outlives its use.
        unsafe {
            GetSecurityDescriptorSacl(label, &raw mut present, &raw mut sacl, &raw mut defaulted)
        }
        .os("GetSecurityDescriptorSacl")?;
        // SAFETY: `name` is a NUL-terminated path and `sacl` a valid ACL, both alive for
        // the call. Setting the label (which needs only the owner's rights) carries it to
        // the folder's contents.
        unsafe {
            SetNamedSecurityInfoW(
                PCWSTR(name.as_ptr()),
                SE_FILE_OBJECT,
                LABEL_SECURITY_INFORMATION,
                None,
                None,
                None,
                Some(sacl),
            )
        }
        .ok()
        .os("SetNamedSecurityInfoW")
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

    /// Lowers this process's token to low integrity.
    fn lower_integrity() -> Result<(), PlatformError> {
        let mut token = HANDLE::default();
        // SAFETY: the current-process pseudo-handle is always valid; `token` receives a
        // handle owned by `Handle` below.
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_DEFAULT | TOKEN_QUERY,
                &raw mut token,
            )
        }
        .os("OpenProcessToken")?;
        let token = Handle(token);
        let mut sid = PSID::default();
        // SAFETY: the SID string is a NUL-terminated constant; `sid` receives a buffer
        // the call allocates, freed by `Local` below.
        unsafe { ConvertStringSidToSidW(LOW_INTEGRITY, &raw mut sid) }
            .os("ConvertStringSidToSidW")?;
        let _sid = Local(sid.0);
        let label = TOKEN_MANDATORY_LABEL {
            Label: SID_AND_ATTRIBUTES {
                Sid: sid,
                Attributes: SE_GROUP_INTEGRITY,
            },
        };
        // SAFETY: `sid` is the valid SID made above.
        let sid_len = unsafe { GetLengthSid(sid) };
        let size = u32::try_from(size_of::<TOKEN_MANDATORY_LABEL>()).unwrap_or(u32::MAX) + sid_len;
        // SAFETY: `token` was opened with TOKEN_ADJUST_DEFAULT; `label` and the SID it
        // points to live for the call. A process may always lower its own level.
        unsafe {
            SetTokenInformation(
                token.0,
                TokenIntegrityLevel,
                (&raw const label).cast(),
                size,
            )
        }
        .os("SetTokenInformation")
    }
}

#[cfg(test)]
mod tests;
