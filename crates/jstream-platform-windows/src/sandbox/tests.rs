//! The data folder's label, and, on Windows, a confined process that tries what the
//! sandbox refuses.

use super::labelled_no_read_up;

#[test]
fn a_data_folder_is_labelled_once() {
    assert!(labelled_no_read_up("S:(ML;OICI;NWNR;;;ME)"));
    assert!(labelled_no_read_up("S:AI(ML;OICIID;NR;;;HI)"));
    // No label, one without no-read-up, one its contents don't inherit, or a low one.
    assert!(!labelled_no_read_up(""));
    assert!(!labelled_no_read_up("S:(ML;;NW;;;ME)"));
    assert!(!labelled_no_read_up("S:(ML;OICI;NW;;;ME)"));
    assert!(!labelled_no_read_up("S:(ML;;NWNR;;;ME)"));
    assert!(!labelled_no_read_up("S:(ML;OICI;NWNR;;;LW)"));
}

#[cfg(windows)]
mod confined {
    use std::path::Path;
    use std::process::Command;

    use windows::Win32::Security::Credentials::{
        CRED_PERSIST_SESSION, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredFree, CredReadW,
        CredWriteW,
    };
    use windows::core::{HSTRING, PCWSTR, PWSTR};

    /// Where a child test finds its folder, and the name of the credential it may not
    /// read.
    const CHILD: &str = "JSTREAM_SANDBOX_TEST_DIR";
    const CREDENTIAL: &str = "JSTREAM_SANDBOX_TEST_CREDENTIAL";

    /// Runs [`a_confined_process_reaches_only_what_it_may`] in a process of its own, with
    /// its data folder inside a fresh folder and a credential of its user's to find: it
    /// passes only if every check there does.
    #[test]
    fn a_media_host_is_confined() {
        let dir = std::env::temp_dir().join(format!("jstream-sandbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("JStream")).expect("a data folder");
        std::fs::write(dir.join("clip.bin"), b"media").expect("the file");
        std::fs::write(dir.join("JStream/token"), b"secret").expect("a token");
        let target = HSTRING::from(format!("jstream-sandbox-test-{}", std::process::id()));
        let mut blob = *b"secret";
        let credential = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            TargetName: PWSTR(target.as_ptr().cast_mut()),
            CredentialBlobSize: u32::try_from(blob.len()).expect("a size"),
            CredentialBlob: blob.as_mut_ptr(),
            Persist: CRED_PERSIST_SESSION,
            ..Default::default()
        };
        // SAFETY: `credential` and the buffers it points to live for the call.
        unsafe { CredWriteW(&raw const credential, 0) }.expect("a credential");
        let exe = std::env::current_exe().expect("the test binary");
        let out = Command::new(exe)
            .args([
                "sandbox::tests::confined::a_confined_process_reaches_only_what_it_may",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, &dir)
            .env(CREDENTIAL, target.to_string())
            .env("APPDATA", &dir)
            .output()
            .expect("the child runs");
        // SAFETY: `target` is a NUL-terminated name that lives for the call.
        let _ = unsafe { CredDeleteW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None) };
        let _ = std::fs::remove_dir_all(&dir);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "the confined child failed:\n{stdout}\n{stderr}"
        );
    }

    /// The child's side of [`a_media_host_is_confined`]; on its own it does nothing.
    #[test]
    #[ignore = "run by a_media_host_is_confined in a process of its own"]
    fn a_confined_process_reaches_only_what_it_may() {
        let (Some(dir), Some(target)) = (std::env::var_os(CHILD), std::env::var_os(CREDENTIAL))
        else {
            return;
        };
        let dir = Path::new(&dir);
        let file = dir.join("clip.bin");
        super::super::confine_media_host(&file).expect("confines");
        assert_eq!(std::fs::read(&file).expect("its own file reads"), b"media");
        assert!(
            std::fs::read(dir.join("JStream/token")).is_err(),
            "read the data folder"
        );
        assert!(
            std::fs::write(dir.join("new"), b"x").is_err(),
            "wrote a file"
        );
        assert!(
            Command::new("cmd.exe")
                .args(["/c", "exit"])
                .status()
                .is_err(),
            "ran a program"
        );
        let target = HSTRING::from(target.to_string_lossy().as_ref());
        let mut found = std::ptr::null_mut::<CREDENTIALW>();
        // SAFETY: `target` is a NUL-terminated name that lives for the call, and `found`
        // receives a credential the call allocates, freed below.
        let read = unsafe {
            CredReadW(
                PCWSTR(target.as_ptr()),
                CRED_TYPE_GENERIC,
                None,
                &raw mut found,
            )
        };
        if read.is_ok() {
            // SAFETY: `found` was allocated by `CredReadW`.
            unsafe { CredFree(found.cast()) };
        }
        assert!(read.is_err(), "read a credential");
    }
}
