//! The media-file host's sandbox on Linux: [`confine_media_host`] takes from the host,
//! for good, what reading one media file doesn't need, before it parses a byte.
//!
//! Two kernel features do it, as an unprivileged process can use them:
//! - **Landlock** limits the files the host can open: it may read the file it was given,
//!   system folders (libraries, VA-API drivers and their configuration) and nothing in
//!   the person's home, data or config folders, and may write only to the GPU's render
//!   nodes (`/dev/dri`) and `/dev/null`. It runs no program, binds or connects no TCP
//!   socket, reaches no abstract Unix socket outside itself and signals no other process
//!   (each as far as the kernel's Landlock version goes; one without Landlock keeps only
//!   the filter below, and the host says so on standard error).
//! - A **seccomp** filter refuses, with `EPERM`, the calls that reach out of the process
//!   other ways: opening any socket (so no D-Bus, and with it no Secret Service), running
//!   a program, tracing, reading or advising another process's memory or taking its
//!   descriptors, the kernel keyring, `io_uring` (whose operations a filter can't see)
//!   and `bpf`. A call made in another architecture's convention kills the host; an x32
//!   call on x86_64 is refused.
//!
//! The host's own rights end there; what it can still do is read system files and decode,
//! and every reply it sends is checked by the engine (`jstream_platform::media_host`).

#[cfg(any(target_os = "linux", all(test, unix)))]
use std::path::{Path, PathBuf};

/// The folders under `/` the host may read: every entry of `top` (the root's entries)
/// that doesn't hold one of `private` (the person's home, data and config folders) and
/// isn't `/home` or `/root`, which hold every person's.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn readable_roots(top: &[PathBuf], private: &[PathBuf]) -> Vec<PathBuf> {
    top.iter()
        .filter(|entry| {
            !matches!(entry.to_str(), Some("/home" | "/root"))
                && !private.iter().any(|folder| folder.starts_with(entry))
        })
        .cloned()
        .collect()
}

/// The folders a variable that lists them (`LD_LIBRARY_PATH`, `LIBVA_DRIVERS_PATH`)
/// names, as absolute paths, leaving out any that holds or is one of `private`: libraries
/// the person put outside the system folders.
#[cfg(any(target_os = "linux", all(test, unix)))]
fn listed_folders(list: &str, private: &[PathBuf]) -> Vec<PathBuf> {
    list.split(':')
        .map(Path::new)
        .filter(|folder| folder.is_absolute())
        .filter(|folder| !private.iter().any(|private| private.starts_with(folder)))
        .map(Path::to_path_buf)
        .collect()
}

#[cfg(target_os = "linux")]
pub use os::{confine_media_host, take_reply_channel};

#[cfg(target_os = "linux")]
mod os {
    use std::ffi::CString;
    use std::io::Write as _;
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::{Path, PathBuf};

    use jstream_platform::PlatformError;

    use super::{listed_folders, readable_roots};

    // Landlock's interface (`linux/landlock.h`), which the libc crate doesn't carry.
    const CREATE_RULESET_VERSION: u32 = 1;
    const RULE_PATH_BENEATH: libc::c_int = 1;
    const FS_EXECUTE: u64 = 1 << 0;
    const FS_WRITE_FILE: u64 = 1 << 1;
    const FS_READ_FILE: u64 = 1 << 2;
    const FS_READ_DIR: u64 = 1 << 3;
    /// Every right the first Landlock version handles, `EXECUTE` to `MAKE_SYM`.
    const FS_V1: u64 = (1 << 13) - 1;
    const FS_REFER: u64 = 1 << 13;
    const FS_TRUNCATE: u64 = 1 << 14;
    const NET_BIND_TCP: u64 = 1 << 0;
    const NET_CONNECT_TCP: u64 = 1 << 1;
    const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
    const SCOPE_SIGNAL: u64 = 1 << 1;

    #[repr(C)]
    struct RulesetAttr {
        handled_access_fs: u64,
        handled_access_net: u64,
        scoped: u64,
    }

    #[repr(C, packed)]
    struct PathBeneathAttr {
        allowed_access: u64,
        parent_fd: i32,
    }

    // `linux/audit.h`: the architecture a system call was made in, as seccomp sees it.
    #[cfg(target_arch = "x86_64")]
    const AUDIT_ARCH: u32 = 0xC000_003E;
    #[cfg(target_arch = "aarch64")]
    const AUDIT_ARCH: u32 = 0xC000_00B7;
    /// x32's calls on x86_64 carry this bit; the filter refuses them all.
    #[cfg(target_arch = "x86_64")]
    const X32_SYSCALL_BIT: u32 = 0x4000_0000;

    /// The system calls the host may not make.
    const REFUSED: &[libc::c_long] = &[
        libc::SYS_socket,
        libc::SYS_socketpair,
        libc::SYS_connect,
        libc::SYS_execve,
        libc::SYS_execveat,
        libc::SYS_ptrace,
        libc::SYS_process_vm_readv,
        libc::SYS_process_vm_writev,
        libc::SYS_pidfd_getfd,
        libc::SYS_process_madvise,
        libc::SYS_keyctl,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_io_uring_setup,
        libc::SYS_bpf,
    ];

    /// The error for a call that just failed, with its `errno`.
    fn failed(call: &'static str) -> PlatformError {
        let error = std::io::Error::last_os_error();
        PlatformError::Os {
            call,
            code: error
                .raw_os_error()
                .and_then(|code| u32::try_from(code).ok()),
            message: error.to_string(),
        }
    }

    /// Moves this process's standard output, a media-file host's reply channel, to a
    /// descriptor of its own, and points standard output at standard error, so whatever
    /// a library prints goes to the engine's log instead of into a reply. Call it once,
    /// first thing, before any library is loaded; the host replies on what it returns
    /// (`jstream_platform::media_host::run_host_confined`).
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the descriptor can't be copied or standard output
    /// can't be moved.
    pub fn take_reply_channel() -> Result<std::fs::File, PlatformError> {
        use std::os::fd::AsFd as _;
        let reply = std::io::stdout()
            .as_fd()
            .try_clone_to_owned()
            .map_err(|error| os_error("fcntl(F_DUPFD_CLOEXEC)", &error))?;
        // SAFETY: both are standard descriptors this process holds open; `dup2` only
        // makes 1 another name for 2's file, and `reply` keeps the old one.
        if unsafe { libc::dup2(libc::STDERR_FILENO, libc::STDOUT_FILENO) } < 0 {
            return Err(os_error("dup2", &std::io::Error::last_os_error()));
        }
        Ok(std::fs::File::from(reply))
    }

    /// The error for `call`, which failed with `error`.
    fn os_error(call: &'static str, error: &std::io::Error) -> PlatformError {
        PlatformError::Os {
            call,
            code: error
                .raw_os_error()
                .and_then(|code| u32::try_from(code).ok()),
            message: error.to_string(),
        }
    }

    /// Confines this process, a media-file host about to open `file`, for the rest of
    /// its life (module docs). Call it once, before the file is parsed.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the kernel refuses the filter or a Landlock call it
    /// claims to support; the host then opens nothing. A kernel with no Landlock is not
    /// an error: the filter still applies.
    pub fn confine_media_host(file: &Path) -> Result<(), PlatformError> {
        // SAFETY: PR_SET_NO_NEW_PRIVS takes plain integers and changes only this process;
        // it is what lets an unprivileged process install a filter and a Landlock ruleset.
        if unsafe { libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) } != 0 {
            return Err(failed("prctl(PR_SET_NO_NEW_PRIVS)"));
        }
        if !landlock(file)? {
            // Best effort: the host's standard error is the engine's log.
            let _ = writeln!(
                std::io::stderr().lock(),
                "media-file host: this kernel has no Landlock; only the system-call filter applies"
            );
        }
        filter()
    }

    /// The person's own folders, which the host never reads.
    fn private_folders() -> Vec<PathBuf> {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let mut folders: Vec<PathBuf> = [
            "XDG_DATA_HOME",
            "XDG_CONFIG_HOME",
            "XDG_STATE_HOME",
            "XDG_CACHE_HOME",
        ]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .filter(|folder| folder.is_absolute())
        .collect();
        folders.extend(home.filter(|home| home.is_absolute() && home != Path::new("/")));
        folders
    }

    /// Applies the Landlock ruleset: whether the kernel has Landlock.
    fn landlock(file: &Path) -> Result<bool, PlatformError> {
        // SAFETY: with a null attribute, size 0 and the VERSION flag the call only asks
        // the kernel for its Landlock version; it reads and writes no memory.
        let abi = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                std::ptr::null::<RulesetAttr>(),
                0_usize,
                CREATE_RULESET_VERSION,
            )
        };
        if abi < 1 {
            return Ok(false);
        }
        let mut fs = FS_V1;
        if abi >= 2 {
            fs |= FS_REFER;
        }
        if abi >= 3 {
            fs |= FS_TRUNCATE;
        }
        let attr = RulesetAttr {
            handled_access_fs: fs,
            handled_access_net: if abi >= 4 {
                NET_BIND_TCP | NET_CONNECT_TCP
            } else {
                0
            },
            scoped: if abi >= 6 {
                SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
            } else {
                0
            },
        };
        // The kernel reads only the fields its version knows.
        let size = match abi {
            1..=3 => 8_usize,
            4 | 5 => 16,
            _ => std::mem::size_of::<RulesetAttr>(),
        };
        // SAFETY: `attr` is a valid `landlock_ruleset_attr` at least `size` bytes long
        // for the duration of the call; the kernel only reads it.
        let ruleset = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &raw const attr,
                size,
                0_u32,
            )
        };
        let ruleset = libc::c_int::try_from(ruleset)
            .ok()
            .filter(|fd| *fd >= 0)
            .ok_or_else(|| failed("landlock_create_ruleset"))?;
        // SAFETY: the kernel just returned `ruleset` as a new descriptor that nothing else
        // owns.
        let ruleset = unsafe { OwnedFd::from_raw_fd(ruleset) };
        rules(&ruleset, file, fs)?;
        // SAFETY: `ruleset` is the open ruleset made above; restricting only narrows this
        // process's own rights.
        let rc =
            unsafe { libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0_u32) };
        if rc == 0 {
            Ok(true)
        } else {
            Err(failed("landlock_restrict_self"))
        }
    }

    /// Adds the host's rules to `ruleset`: reading the system folders and `file`, and
    /// reading and writing the render nodes and `/dev/null`.
    fn rules(ruleset: &OwnedFd, file: &Path, handled: u64) -> Result<(), PlatformError> {
        let private = private_folders();
        let mut top: Vec<PathBuf> = std::fs::read_dir("/")
            .map_err(|_| failed("reading /"))?
            .filter_map(|entry| entry.ok().map(|entry| entry.path()))
            .collect();
        top.sort();
        let read = FS_READ_FILE | FS_READ_DIR;
        let mut allowed: Vec<(PathBuf, u64)> = readable_roots(&top, &private)
            .into_iter()
            .map(|root| (root, read))
            .collect();
        for list in ["LD_LIBRARY_PATH", "LIBVA_DRIVERS_PATH"] {
            if let Some(list) = std::env::var_os(list) {
                let list = list.to_string_lossy();
                allowed.extend(
                    listed_folders(&list, &private)
                        .into_iter()
                        .map(|folder| (folder, read)),
                );
            }
        }
        allowed.push((PathBuf::from("/dev/dri"), read | FS_WRITE_FILE));
        allowed.push((PathBuf::from("/dev/null"), FS_READ_FILE | FS_WRITE_FILE));
        allowed.push((file.to_path_buf(), FS_READ_FILE));
        for (path, access) in allowed {
            add_rule(ruleset, &path, access & handled)?;
        }
        Ok(())
    }

    /// Lets the ruleset's process do `access` beneath `path`, or only its file rights
    /// when `path` isn't a folder. A path that doesn't exist is left out.
    fn add_rule(ruleset: &OwnedFd, path: &Path, access: u64) -> Result<(), PlatformError> {
        let Ok(name) = CString::new(path.as_os_str().as_bytes()) else {
            return Ok(());
        };
        // SAFETY: `name` is a NUL-terminated path that outlives the call; O_PATH opens
        // nothing for reading, only a handle to name the path by.
        let fd = unsafe { libc::open(name.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
        if fd < 0 {
            return Ok(());
        }
        // SAFETY: `open` just returned `fd` as a new descriptor that nothing else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let access = if std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) {
            access
        } else {
            access & (FS_EXECUTE | FS_WRITE_FILE | FS_READ_FILE | FS_TRUNCATE)
        };
        let rule = PathBeneathAttr {
            allowed_access: access,
            parent_fd: fd.as_raw_fd(),
        };
        // SAFETY: `rule` is a valid `landlock_path_beneath_attr` for the call, which only
        // reads it, and `ruleset` and `fd` are open descriptors.
        let rc = unsafe {
            libc::syscall(
                libc::SYS_landlock_add_rule,
                ruleset.as_raw_fd(),
                RULE_PATH_BENEATH,
                &raw const rule,
                0_u32,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(failed("landlock_add_rule"))
        }
    }

    /// Installs the system-call filter (module docs).
    fn filter() -> Result<(), PlatformError> {
        let statement = |code: u16, k: u32, jt: u8, jf: u8| libc::sock_filter { code, jt, jf, k };
        let ld = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
        let jeq = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
        let ret = (libc::BPF_RET | libc::BPF_K) as u16;
        // `struct seccomp_data`: the call's number, then its architecture.
        let nr_at = 0;
        let arch_at = 4;
        let refused = u8::try_from(REFUSED.len()).unwrap_or(u8::MAX);
        let mut program = vec![
            statement(ld, arch_at, 0, 0),
            statement(jeq, AUDIT_ARCH, 1, 0),
            statement(ret, libc::SECCOMP_RET_KILL_PROCESS, 0, 0),
            statement(ld, nr_at, 0, 0),
        ];
        #[cfg(target_arch = "x86_64")]
        program.push(statement(
            (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16,
            X32_SYSCALL_BIT,
            refused + 1,
            0,
        ));
        for (i, nr) in REFUSED.iter().enumerate() {
            let left = refused - u8::try_from(i).unwrap_or(u8::MAX);
            program.push(statement(
                jeq,
                u32::try_from(*nr).unwrap_or(u32::MAX),
                left,
                0,
            ));
        }
        program.push(statement(ret, libc::SECCOMP_RET_ALLOW, 0, 0));
        program.push(statement(
            ret,
            libc::SECCOMP_RET_ERRNO | u32::try_from(libc::EPERM).unwrap_or(1),
            0,
            0,
        ));
        let prog = libc::sock_fprog {
            len: u16::try_from(program.len()).unwrap_or(u16::MAX),
            filter: program.as_mut_ptr(),
        };
        // SAFETY: `prog` points at `program`, a valid classic BPF program of `len`
        // instructions that lives for the call; the kernel copies it. No-new-privs is set.
        let rc = unsafe {
            libc::prctl(
                libc::PR_SET_SECCOMP,
                libc::SECCOMP_MODE_FILTER,
                &raw const prog,
                0,
                0,
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(failed("prctl(PR_SET_SECCOMP)"))
        }
    }
}

#[cfg(all(test, unix))]
mod tests;
