//! The media-file host's sandbox on macOS: [`confine_media_host`] puts the host under a
//! Seatbelt profile, for good, before it parses a byte of its file.
//!
//! The profile allows by default and refuses what reaches out of the process: the
//! network, running or forking a program, writing anywhere but `/dev/null` and the
//! per-user temporary folders the system's frameworks cache in, reading the person's
//! home folder (and with it the login keychain and JStream's data folder) or any other
//! person's, apart from the one file and the host's own app, and the Security services the Keychain is reached
//! through. It allows by default because what VideoToolbox, AVFoundation and Metal need
//! (their services, IOKit drivers and system files) isn't documented, and a profile that
//! misses one would fail every media file; what it refuses is what a parser taken over
//! could use against the person.

/// The Seatbelt profile (module docs), with `HOME`, `FILE` and `APP` (the folder the
/// host's own code is in, [`app_folder`]) as parameters.
#[cfg(any(target_os = "macos", test))]
const PROFILE: &str = r#"(version 1)
(allow default)
(deny network*)
(deny process-exec*)
(deny process-fork)
(deny file-write*)
(allow file-write* (literal "/dev/null") (subpath "/private/var/folders"))
(deny file-write* (subpath (param "HOME")))
(deny file-read-data (subpath "/Users") (subpath (param "HOME")))
(allow file-read-data (literal (param "FILE")) (subpath (param "APP")))
(deny mach-lookup
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.securityd")
  (global-name "com.apple.securityd.xpc")
  (global-name "com.apple.security.keychaind")
  (global-name "com.apple.security.keychain-sharing"))
"#;

/// The folder the host's own code and resources are in, which it may still read when it
/// is under the home folder: the `.app` bundle `exe` is inside, else `exe`'s folder.
#[cfg(any(target_os = "macos", test))]
fn app_folder(exe: &std::path::Path) -> Option<&std::path::Path> {
    exe.ancestors()
        .find(|folder| folder.extension().is_some_and(|ext| ext == "app"))
        .or_else(|| exe.parent())
}

#[cfg(target_os = "macos")]
pub use os::confine_media_host;

#[cfg(target_os = "macos")]
mod os {
    use std::ffi::{CStr, CString, c_char};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use jstream_platform::PlatformError;

    use super::{PROFILE, app_folder};

    // `sandbox.h`, in libSystem.
    unsafe extern "C" {
        /// Puts this process under `profile`, with `parameters` (key, value pairs, then a
        /// null) for its `(param …)`s; on failure `errorbuf` gets a message to free.
        fn sandbox_init_with_parameters(
            profile: *const c_char,
            flags: u64,
            parameters: *const *const c_char,
            errorbuf: *mut *mut c_char,
        ) -> i32;
        fn sandbox_free_error(errorbuf: *mut c_char);
    }

    fn c_string(bytes: &[u8]) -> Result<CString, PlatformError> {
        CString::new(bytes).map_err(|_| PlatformError::InvalidState {
            what: "confining the media-file host",
            state: "a path holds a NUL byte",
        })
    }

    /// Confines this process, a media-file host about to open `file`, for the rest of
    /// its life (module docs). Call it once, before the file is parsed.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when Seatbelt refuses the profile, and
    /// [`PlatformError::InvalidState`] when the home folder or the host's executable
    /// isn't known, or a path can't be named; the host then opens nothing.
    pub fn confine_media_host(file: &Path) -> Result<(), PlatformError> {
        // Seatbelt matches resolved paths (`/tmp` is `/private/tmp`).
        let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
        let home = std::env::var_os("HOME")
            .map(std::path::PathBuf::from)
            .filter(|home| home.is_absolute() && home != Path::new("/"))
            .ok_or(PlatformError::InvalidState {
                what: "confining the media-file host",
                state: "the home folder isn't known",
            })?;
        let home = std::fs::canonicalize(&home).unwrap_or(home);
        let exe = std::env::current_exe()
            .and_then(std::fs::canonicalize)
            .map_err(|_| PlatformError::InvalidState {
                what: "confining the media-file host",
                state: "its own executable can't be found",
            })?;
        let app = app_folder(&exe).unwrap_or(&exe);
        let profile = c_string(PROFILE.as_bytes())?;
        let names = [
            c_string(b"HOME")?,
            c_string(home.as_os_str().as_bytes())?,
            c_string(b"FILE")?,
            c_string(file.as_os_str().as_bytes())?,
            c_string(b"APP")?,
            c_string(app.as_os_str().as_bytes())?,
        ];
        let mut parameters: Vec<*const c_char> = names.iter().map(|name| name.as_ptr()).collect();
        parameters.push(std::ptr::null());
        let mut error: *mut c_char = std::ptr::null_mut();
        // SAFETY: `profile` and every parameter are NUL-terminated strings that outlive
        // the call, `parameters` ends in a null, and `error` is a valid place for the
        // message pointer.
        let rc = unsafe {
            sandbox_init_with_parameters(profile.as_ptr(), 0, parameters.as_ptr(), &raw mut error)
        };
        if rc == 0 {
            return Ok(());
        }
        let message = if error.is_null() {
            String::from("no message")
        } else {
            // SAFETY: on failure `error` is a NUL-terminated message Seatbelt allocated,
            // read once here and then freed with its own call.
            let message = unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned();
            // SAFETY: as above; nothing reads `error` after this.
            unsafe { sandbox_free_error(error) };
            message
        };
        Err(PlatformError::Os {
            call: "sandbox_init_with_parameters",
            code: u32::try_from(rc).ok(),
            message,
        })
    }
}

#[cfg(test)]
mod tests;
