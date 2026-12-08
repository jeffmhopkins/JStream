//! Which folders the media-file host may read, and, on Linux, a confined process that
//! tries what the sandbox refuses.

use std::path::PathBuf;

use super::{listed_folders, readable_roots};

fn paths(list: &[&str]) -> Vec<PathBuf> {
    list.iter().map(PathBuf::from).collect()
}

#[test]
fn the_host_reads_no_folder_that_holds_a_persons_own() {
    let top = paths(&[
        "/bin", "/data", "/etc", "/home", "/root", "/tmp", "/usr", "/var",
    ]);
    // The home folder, and data kept somewhere else.
    let private = paths(&["/var/home/ana", "/data/xdg/share"]);
    assert_eq!(
        readable_roots(&top, &private),
        paths(&["/bin", "/etc", "/tmp", "/usr"])
    );
    // Every person's home is left out even when this one's isn't there.
    assert_eq!(
        readable_roots(&top, &[]),
        paths(&["/bin", "/data", "/etc", "/tmp", "/usr", "/var"])
    );
}

#[test]
fn listed_library_folders_are_read_unless_they_hold_a_persons_own() {
    let private = paths(&["/home/ana", "/home/ana/.local/share"]);
    assert_eq!(
        listed_folders(
            "/opt/va/lib::relative:/home/ana/.local/share/lib:/home/ana:/home",
            &private
        ),
        paths(&["/opt/va/lib", "/home/ana/.local/share/lib"])
    );
}

#[cfg(target_os = "linux")]
mod confined {
    use std::io::Read as _;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::process::Command;

    /// Where a child test finds its folder.
    const CHILD: &str = "JSTREAM_SANDBOX_TEST_DIR";

    /// Runs [`a_confined_process_reaches_only_its_file`] in a process of its own, with its
    /// home inside a fresh folder: it passes only if every check there does.
    #[test]
    fn a_media_host_is_confined_to_its_file() {
        let dir = std::env::temp_dir().join(format!("jstream-sandbox-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("home")).expect("a folder");
        std::fs::write(dir.join("clip.bin"), b"media").expect("the file");
        std::fs::write(dir.join("home/token"), b"secret").expect("a secret");
        std::fs::write(dir.join("other.bin"), b"other").expect("another file");
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).expect("readable");
        let exe = std::env::current_exe().expect("the test binary");
        let out = Command::new(exe)
            .args([
                "sandbox::tests::confined::a_confined_process_reaches_only_its_file",
                "--exact",
                "--ignored",
                "--nocapture",
            ])
            .env(CHILD, &dir)
            .env("HOME", dir.join("home"))
            .output()
            .expect("the child runs");
        let _ = std::fs::remove_dir_all(&dir);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "the confined child failed:\n{stdout}\n{stderr}"
        );
    }

    /// The child's side of [`a_media_host_is_confined_to_its_file`]; on its own it does
    /// nothing.
    #[test]
    #[ignore = "run by a_media_host_is_confined_to_its_file in a process of its own"]
    fn a_confined_process_reaches_only_its_file() {
        let Some(dir) = std::env::var_os(CHILD) else {
            return;
        };
        let dir = Path::new(&dir);
        let file = dir.join("clip.bin");
        super::super::confine_media_host(&file).expect("confines");

        let mut read = String::new();
        std::fs::File::open(&file)
            .and_then(|mut f| f.read_to_string(&mut read))
            .expect("its own file reads");
        assert_eq!(read, "media");
        assert!(
            std::fs::read(dir.join("home/token")).is_err(),
            "read a file at home"
        );
        assert!(
            std::fs::read(dir.join("other.bin")).is_err(),
            "read another file beside it"
        );
        assert!(
            std::fs::write(dir.join("new"), b"x").is_err(),
            "wrote a file"
        );
        assert!(std::fs::write(&file, b"x").is_err(), "wrote its own file");
        assert!(std::fs::read_dir("/usr").is_ok(), "system folders read");
        assert!(
            std::fs::write("/dev/null", b"x").is_ok(),
            "/dev/null writes"
        );

        let refused = |error: std::io::Error| error.raw_os_error() == Some(libc::EPERM);
        let unix = std::os::unix::net::UnixStream::connect(dir.join("bus"));
        assert!(unix.is_err_and(refused), "opened a Unix socket");
        let tcp = std::net::TcpStream::connect(("127.0.0.1", 9));
        assert!(tcp.is_err_and(refused), "opened a TCP socket");
        assert!(Command::new("/bin/true").status().is_err(), "ran a program");
    }
}

#[cfg(target_os = "linux")]
mod reply_channel {
    use std::io::Write as _;
    use std::process::Command;

    /// Set in the child test's environment.
    const CHILD: &str = "JSTREAM_REPLY_CHANNEL_TEST";

    /// Runs [`a_host_prints_into_its_log_not_its_replies`] in a process of its own: what
    /// it writes on the reply channel is all that reaches its standard output, and what
    /// it prints after taking it, with Rust's standard output and with a raw `write(1, …)` as
    /// a C library would, reaches standard error.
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
        // SAFETY: `c` is valid for its length; fd 1 is this process's standard output.
        let wrote = unsafe { libc::write(libc::STDOUT_FILENO, c.as_ptr().cast(), c.len()) };
        assert_eq!(usize::try_from(wrote).ok(), Some(c.len()));
        reply.write_all(b"<reply>").expect("the reply goes out");
    }
}
