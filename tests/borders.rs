//! Lyot at its borders with the operating system, checked with the built
//! program: the modes it leaves on disk, the processes it starts and the
//! signals it gets. `cargo test --release --locked --test borders` runs it.
//! Every run gets a temporary home. Nothing here uses the network.
#![cfg(unix)]

use std::{
    fs,
    io::Write,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

const LYOT: &str = env!("CARGO_BIN_EXE_lyot");

/// A private folder that stands in for a home, at its real path.
struct Home {
    _dir: tempfile::TempDir,
    path: PathBuf,
}

impl Home {
    fn new() -> Self {
        let made = tempfile::Builder::new()
            .prefix("lyot-borders-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .and_then(|dir| Ok((dir.path().canonicalize()?, dir)));
        let Ok((path, dir)) = made else {
            panic!("cannot make a temporary folder");
        };
        Self { _dir: dir, path }
    }

    /// A command that sees only this home.
    fn command(&self, program: &str) -> Command {
        let mut command = Command::new(program);
        command
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("HOME", &self.path)
            .env("LYOT_HOME", self.path.join("data"))
            .current_dir(&self.path);
        command
    }
}

/// Run to the end with this text on stdin.
fn finish(command: &mut Command, input: &str) -> Output {
    let started = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let Ok(mut child) = started else {
        panic!("cannot start {command:?}");
    };
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(input.as_bytes());
    }
    match child.wait_with_output() {
        Ok(done) => done,
        Err(e) => panic!("{command:?} did not end: {e}"),
    }
}

fn mode(path: &Path) -> u32 {
    match fs::metadata(path) {
        Ok(meta) => meta.permissions().mode() & 0o7777,
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

#[test]
fn a_umask_that_takes_from_the_owner_leaves_usable_data() {
    for umask in ["277", "200", "077", "022"] {
        let home = Home::new();
        let data = home.path.join("data");
        let deep = data.join("deeper").join("lyot");
        // Twice: what the first run leaves behind must serve the second.
        for round in 0..2 {
            let done = finish(
                home.command("sh")
                    .args(["-c", "umask \"$1\" && exec \"$0\"", LYOT, umask])
                    .env("LYOT_HOME", &deep),
                r#"{"a":1}"#,
            );
            let said = String::from_utf8_lossy(&done.stderr);
            assert!(done.status.success(), "umask {umask}, run {round}: {said}");
            assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), r#"{"a":1}"#);
        }
        for dir in [&data, &data.join("deeper"), &deep] {
            assert_eq!(mode(dir), 0o700, "umask {umask}: {}", dir.display());
        }
        assert_eq!(mode(&deep.join("default.sqlite3")), 0o600, "umask {umask}");
    }
}

/// Start a program in a sandbox that answers one system call with an error,
/// as a kernel that lacks the call or a container's filter does.
#[cfg(target_os = "linux")]
const WITHOUT_CALL: &str = r#"
import ctypes, os, struct, sys
number, error = int(sys.argv[1]), int(sys.argv[2])
ALLOW, ERRNO = 0x7FFF0000, 0x00050000
# Load the call number, compare it, then refuse or allow.
steps = [(0x20, 0, 0, 0), (0x15, 0, 1, number), (0x06, 0, 0, ERRNO | error), (0x06, 0, 0, ALLOW)]
code = b"".join(struct.pack("HBBI", *step) for step in steps)
held = ctypes.create_string_buffer(code)
program = struct.pack("HxxxxxxP", len(steps), ctypes.addressof(held))
libc = ctypes.CDLL(None, use_errno=True)
if libc.prctl(38, 1, 0, 0, 0) or libc.prctl(22, 2, program, 0, 0):
    sys.exit("cannot install the filter: " + os.strerror(ctypes.get_errno()))
os.execv(sys.argv[3], sys.argv[3:])
"#;

/// openat2 arrived in Linux 5.6. Before that the kernel answers ENOSYS, and
/// some container filters answer EPERM.
#[cfg(target_os = "linux")]
#[test]
fn a_rules_file_opens_without_openat2() {
    const OPENAT2: &str = "437";
    let home = Home::new();
    let rules = home.path.join("rules.json");
    let written = fs::write(&rules, r#"{"keep":["a"],"format":"compact"}"#);
    assert!(written.is_ok());
    let link = home.path.join("link.json");
    assert!(std::os::unix::fs::symlink(&rules, &link).is_ok());
    for error in ["38", "1"] {
        let lyot = |file: &Path| {
            finish(
                home.command("python3")
                    .args(["-I", "-c", WITHOUT_CALL, OPENAT2, error, LYOT])
                    .args(["--stateless", "--rules"])
                    .arg(file),
                r#"{"a":1,"b":2}"#,
            )
        };
        let done = lyot(&rules);
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(done.status.success(), "error {error}: {said}");
        assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), r#"{"a":1}"#);
        // Links are refused the slower way too.
        let done = lyot(&link);
        let said = String::from_utf8_lossy(&done.stderr);
        assert!(
            !done.status.success() && said.contains("without symlinks"),
            "{said}"
        );
    }
}
