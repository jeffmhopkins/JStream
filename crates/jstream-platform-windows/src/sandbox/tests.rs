//! The command line and environment a host starts with, and, on Windows, a host started
//! in the app container that tries what the sandbox refuses.

use super::{env_block, parse_handle, push_arg};

fn utf16(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn line(args: &[&str]) -> String {
    let mut line = Vec::new();
    for arg in args {
        push_arg(&mut line, &utf16(arg));
    }
    String::from_utf16(&line).expect("UTF-16")
}

#[test]
fn arguments_are_quoted_as_the_c_runtime_reads_them() {
    assert_eq!(
        line(&["a.exe", "--jstream-media-host"]),
        "a.exe --jstream-media-host"
    );
    assert_eq!(
        line(&[r"C:\Program Files\JStream\jstream.exe", ""]),
        r#""C:\Program Files\JStream\jstream.exe" """#
    );
    // Backslashes double only before a quote, the closing one included.
    assert_eq!(line(&[r#"a"b"#]), r#""a\"b""#);
    assert_eq!(line(&[r"dir\ x\"]), r#""dir\ x\\""#);
    assert_eq!(line(&[r#"a\"b c"#]), r#""a\\\"b c""#);
    assert_eq!(line(&[r"C:\x\y"]), r"C:\x\y");
}

#[test]
fn the_environment_block_is_sorted_and_ends_twice() {
    let vars = [
        (utf16("windir"), utf16(r"C:\Windows")),
        (utf16("APPDATA"), utf16(r"C:\Users\a")),
        (utf16("=C:"), utf16(r"C:\")),
        (utf16("SystemRoot"), utf16(r"C:\Windows")),
    ];
    let block = String::from_utf16(&env_block(&vars)).expect("UTF-16");
    assert_eq!(
        block,
        "APPDATA=C:\\Users\\a\0SystemRoot=C:\\Windows\0windir=C:\\Windows\0\0"
    );
    assert_eq!(env_block(&[]), [0, 0]);
}

#[test]
fn a_handle_value_is_a_nonzero_number() {
    assert_eq!(parse_handle("732"), Some(732));
    assert_eq!(parse_handle("0"), None);
    assert_eq!(parse_handle("0x2dc"), None);
    assert_eq!(parse_handle(""), None);
}

#[cfg(windows)]
mod contained {
    use std::ffi::OsString;
    use std::io::Read as _;
    use std::net::{TcpListener, TcpStream};
    use std::path::Path;
    use std::process::Command;
    use std::time::Duration;

    use jstream_platform::media_host::{HostCommand, HostLauncher};

    use super::super::{AppContainerHosts, confine_media_host, os::inherited_file};
    use crate::{CredentialTarget, WindowsCredentials};

    /// Where a child test finds its folder.
    const CHILD: &str = "JSTREAM_SANDBOX_TEST_DIR";
    /// The saved credential's id, for the child.
    const KEY: &str = "JSTREAM_SANDBOX_TEST_KEY";
    /// The engine-side listener's port, for the child.
    const PORT: &str = "JSTREAM_SANDBOX_TEST_PORT";

    /// Deletes the test's credential and folder, even when an assertion fails.
    struct Cleanup(CredentialTarget, std::path::PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = WindowsCredentials.delete(&self.0);
            let _ = std::fs::remove_dir_all(&self.1);
        }
    }

    /// Runs [`a_contained_process_reaches_only_what_it_may`] as a media-file host is
    /// started, in the app container, with a data folder, a saved credential and a
    /// listening socket for it to try: it passes only if every check there does.
    #[test]
    fn a_media_host_is_contained() {
        let dir = std::env::temp_dir().join(format!("jstream-sandbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("JStream")).expect("a data folder");
        std::fs::write(dir.join("clip.bin"), b"media").expect("the file");
        std::fs::write(dir.join("other.bin"), b"other").expect("another file");
        std::fs::write(dir.join("JStream/token"), b"secret").expect("a token");
        let id = format!("sandbox-test-{}", std::process::id());
        let target = CredentialTarget::stream_key(&id).expect("a target");
        let _cleanup = Cleanup(target.clone(), dir.clone());
        WindowsCredentials
            .set(&target, b"live_0123-key")
            .expect("saves a stream key");
        let listener = TcpListener::bind("127.0.0.1:0").expect("listens");
        let port = listener.local_addr().expect("an address").port();

        let exe = std::env::current_exe().expect("the test binary");
        let args: Vec<OsString> = [
            "sandbox::tests::contained::a_contained_process_reaches_only_what_it_may",
            "--exact",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        let mut env: Vec<(OsString, OsString)> = ["SystemRoot", "SystemDrive", "windir"]
            .iter()
            .filter_map(|name| std::env::var_os(name).map(|value| ((*name).into(), value)))
            .collect();
        env.push((CHILD.into(), dir.clone().into()));
        env.push(("APPDATA".into(), dir.clone().into()));
        env.push((KEY.into(), id.into()));
        env.push((PORT.into(), port.to_string().into()));
        let mut host = AppContainerHosts::new()
            .expect("the app container")
            .launch(&HostCommand {
                exe: &exe,
                args: &args,
                env: &env,
                file: &dir.join("clip.bin"),
            })
            .expect("starts in the app container");
        drop(host.stdin);
        let mut stdout = String::new();
        host.stdout
            .read_to_string(&mut stdout)
            .expect("reads its output");
        let status = host.process.exit_status();
        assert!(
            stdout.contains("1 passed"),
            "the contained child failed ({status:?}):\n{stdout}"
        );
        listener.set_nonblocking(true).expect("non-blocking");
        assert!(
            listener.accept().is_err(),
            "the host reached the engine's port"
        );
    }

    #[test]
    fn a_missing_file_fails_before_a_host_starts() {
        let result = AppContainerHosts::new()
            .expect("the app container")
            .launch(&HostCommand {
                exe: &std::env::current_exe().expect("the test binary"),
                args: &[],
                env: &[],
                file: Path::new(r"C:\nonexistent\clip.mp4"),
            });
        assert!(
            matches!(
                result,
                Err(jstream_platform::PlatformError::NotFound { .. })
            ),
            "{:?}",
            result.err()
        );
    }

    #[test]
    fn a_host_outside_the_container_refuses_its_file() {
        assert!(confine_media_host(Path::new("clip.mp4")).is_err());
    }

    /// The child's side of [`a_media_host_is_contained`]; on its own it does nothing.
    #[test]
    #[ignore = "run by a_media_host_is_contained in the app container"]
    fn a_contained_process_reaches_only_what_it_may() {
        let Some(dir) = std::env::var_os(CHILD) else {
            return;
        };
        let dir = Path::new(&dir);
        confine_media_host(&dir.join("clip.bin")).expect("confines");
        let mut file = inherited_file().expect("the engine's handle");
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes).expect("its own file reads");
        assert_eq!(bytes, b"media");
        assert!(
            std::fs::read(dir.join("clip.bin")).is_err(),
            "opened a file by path"
        );
        assert!(
            std::fs::read(dir.join("other.bin")).is_err(),
            "read another file"
        );
        assert!(
            std::fs::read(dir.join("JStream/token")).is_err(),
            "read the data folder"
        );
        assert!(
            std::fs::write(dir.join("new"), b"x").is_err(),
            "wrote a file"
        );
        let id = std::env::var(KEY).expect("the key's id");
        let target = CredentialTarget::stream_key(&id).expect("a target");
        assert!(
            !matches!(WindowsCredentials.get(&target), Ok(Some(_))),
            "read a saved stream key"
        );
        let port: u16 = std::env::var(PORT)
            .expect("the port")
            .parse()
            .expect("a port");
        assert!(
            TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(2))
                .is_err(),
            "reached the network"
        );
        assert!(
            Command::new("cmd.exe")
                .args(["/c", "exit"])
                .status()
                .is_err(),
            "ran a program"
        );
    }
}

#[cfg(windows)]
mod reply_channel {
    use std::io::Write as _;
    use std::process::Command;

    /// Set in the child test's environment.
    const CHILD: &str = "JSTREAM_REPLY_CHANNEL_TEST";

    // The C runtime's `write`, as a library that prints would reach standard output.
    unsafe extern "C" {
        fn _write(fd: i32, buffer: *const core::ffi::c_void, count: u32) -> i32;
    }

    /// Runs [`a_host_prints_into_its_log_not_its_replies`] in a process of its own: what
    /// it writes on the reply channel is all that reaches its standard output, and what
    /// it prints after taking it, with Rust's standard output and with the C runtime's
    /// `_write(1, …)`, reaches standard error.
    #[test]
    fn a_library_that_prints_cant_corrupt_a_reply() {
        let exe = std::env::current_exe().expect("the test binary");
        let out = Command::new(exe)
            .args([
                "sandbox::tests::reply_channel::a_host_prints_into_its_log_not_its_replies",
                "--exact",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CHILD, "1")
            .output()
            .expect("the child runs");
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success(),
            "the child failed:\n{stdout}\n{stderr}"
        );
        assert!(stdout.contains("<reply>"), "no reply:\n{stdout}");
        assert!(
            !stdout.contains("printed"),
            "a print reached the replies:\n{stdout}"
        );
        assert!(
            stderr.contains("printed by rust") && stderr.contains("printed by c"),
            "the prints didn't reach the log:\n{stderr}"
        );
    }

    /// The child's side of [`a_library_that_prints_cant_corrupt_a_reply`]; on its own it
    /// does nothing.
    #[test]
    #[ignore = "run by a_library_that_prints_cant_corrupt_a_reply in a process of its own"]
    fn a_host_prints_into_its_log_not_its_replies() {
        if std::env::var_os(CHILD).is_none() {
            return;
        }
        let mut reply = super::super::take_reply_channel().expect("takes the channel");
        // Rust's own standard output, as `println!` writes it.
        std::io::stdout()
            .write_all(b"printed by rust\n")
            .expect("standard output takes it");
        let c = b"printed by c\n";
        // SAFETY: `c` is valid for its length; 1 is the C runtime's standard output.
        let wrote = unsafe { _write(1, c.as_ptr().cast(), 13) };
        assert_eq!(wrote, 13);
        reply.write_all(b"<reply>").expect("the reply goes out");
    }
}
