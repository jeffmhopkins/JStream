//! The media-file host's profile, and, on macOS, a confined process that tries what the
//! sandbox refuses.

use std::path::Path;

use super::{PROFILE, app_folder};

#[test]
fn the_profile_is_balanced_and_names_its_parameters() {
    let mut depth = 0_i32;
    for c in PROFILE.chars() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        assert!(depth >= 0, "a `)` closes nothing");
    }
    assert_eq!(depth, 0, "a `(` is never closed");
    for param in ["HOME", "FILE", "APP", "TEMP", "CACHE"] {
        assert!(PROFILE.contains(&format!("(param \"{param}\")")), "{param}");
    }
    // Refused before anything is allowed back.
    let at = |rule: &str| PROFILE.find(rule).unwrap_or_else(|| panic!("{rule}"));
    assert!(at("(deny file-read-data") < at("(allow file-read-data"));
    assert!(at("(deny file-write*)") < at("(allow file-write*"));
}

#[test]
fn the_hosts_own_code_is_its_app_bundle_or_its_folder() {
    assert_eq!(
        app_folder(Path::new(
            "/Users/ana/Applications/JStream.app/Contents/MacOS/jstream"
        )),
        Some(Path::new("/Users/ana/Applications/JStream.app"))
    );
    assert_eq!(
        app_folder(Path::new("/Users/ana/src/target/debug/jstreamd")),
        Some(Path::new("/Users/ana/src/target/debug"))
    );
}

#[cfg(target_os = "macos")]
mod confined {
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
        std::fs::write(dir.join("home/clip.bin"), b"media").expect("the file");
        std::fs::write(dir.join("home/token"), b"secret").expect("a secret");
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
        let file = dir.join("home/clip.bin");
        super::super::confine_media_host(&file).expect("confines");
        assert_eq!(std::fs::read(&file).expect("its own file reads"), b"media");
        assert!(
            std::fs::read(dir.join("home/token")).is_err(),
            "read a file at home"
        );
        assert!(
            std::fs::write(dir.join("home/new"), b"x").is_err(),
            "wrote a file"
        );
        assert!(std::fs::read_dir("/System").is_ok(), "system folders read");
        assert!(
            std::fs::read_dir("/Volumes").is_err(),
            "listed other volumes"
        );
        // The test's folder is in the person's temporary folder, outside its home.
        assert!(
            std::fs::write(dir.join("scratch"), b"x").is_ok(),
            "the temporary folder writes"
        );
        let beside = dir
            .ancestors()
            .nth(2)
            .expect("the temporary folder's parent")
            .join("jstream-sandbox-escape");
        assert!(
            std::fs::write(&beside, b"x").is_err(),
            "wrote beside the temporary folder"
        );
        assert!(
            std::fs::write("/dev/null", b"x").is_ok(),
            "/dev/null writes"
        );
        assert!(
            std::net::TcpStream::connect(("127.0.0.1", 9)).is_err(),
            "opened a socket"
        );
        assert!(
            Command::new("/usr/bin/true").status().is_err(),
            "ran a program"
        );
    }
}

#[cfg(target_os = "macos")]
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
