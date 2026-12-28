//! Lyot at its borders with the operating system, checked with the built
//! program: the modes it leaves on disk, the processes it starts and the
//! signals it gets. `cargo test --release --locked --test borders` runs it.
//! Every run gets a temporary home. Nothing here uses the network.
#![cfg(unix)]

use rustix::process::{Pid, Signal, kill_process, test_kill_process};
use std::{
    fs,
    io::Write,
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Output, Stdio},
    thread::sleep,
    time::{Duration, Instant},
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

/// Look every few milliseconds, for at most ten seconds.
fn wait_for<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let start = Instant::now();
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(start.elapsed() < Duration::from_secs(10), "no {what}");
        sleep(Duration::from_millis(5));
    }
}

/// The process numbers a command wrote to this file, once all are there.
fn pids(file: &Path, count: usize) -> Vec<Pid> {
    wait_for("process numbers", || {
        let text = fs::read_to_string(file).ok()?;
        let found: Vec<Pid> = text
            .split_whitespace()
            .filter_map(|n| Pid::from_raw(n.parse().ok()?))
            .collect();
        (text.ends_with('\n') && found.len() == count).then_some(found)
    })
}

fn gone(pid: Pid) -> bool {
    test_kill_process(pid).is_err()
}

/// Whether all of these end within five seconds. What is left is stopped,
/// so that a failed check leaves nothing running.
fn all_gone(pids: &[Pid]) -> bool {
    let start = Instant::now();
    while !pids.iter().all(|pid| gone(*pid)) {
        if start.elapsed() > Duration::from_secs(5) {
            for pid in pids {
                let _ = kill_process(*pid, Signal::KILL);
            }
            return false;
        }
        sleep(Duration::from_millis(5));
    }
    true
}

/// How the program ended, or nothing if it still ran after five seconds.
fn ended(child: &mut Child) -> Option<ExitStatus> {
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) if start.elapsed() < Duration::from_secs(5) => {
                sleep(Duration::from_millis(5));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
}

/// A program, started with one signal ignored (`SIG_IGN`) or left to do what
/// it usually does (`SIG_DFL`). Lyot keeps a signal ignored that its caller
/// ignored, so a test that sends one sets it first. The tests then do not
/// depend on what their own caller ignores.
fn with_signal(home: &Home, signal: Signal, how: &str, program: &str) -> Command {
    let line = setting(signal, how, program);
    let mut command = home.command(&line[0]);
    command.args(&line[1..]);
    command
}

/// The start of a command line that sets one signal and turns into `program`.
fn setting(signal: Signal, how: &str, program: &str) -> Vec<String> {
    let set = "import os, signal, sys
signal.signal(int(sys.argv[2]), getattr(signal, sys.argv[1]))
os.execvp(sys.argv[3], sys.argv[3:])";
    let number = signal.as_raw().to_string();
    ["python3", "-I", "-c", set, how, &number, program]
        .map(String::from)
        .to_vec()
}

/// The parent of a process, or nothing if there is no such process.
fn parent(pid: Pid) -> Option<i32> {
    let number = pid.as_raw_nonzero();
    #[cfg(target_os = "linux")]
    let text = {
        // The name of the program is in brackets and may hold anything.
        let all = fs::read_to_string(format!("/proc/{number}/stat")).ok()?;
        let after = all.rsplit_once(')')?.1;
        after.split_whitespace().nth(1)?.to_owned()
    };
    #[cfg(not(target_os = "linux"))]
    let text = {
        let seen = Command::new("ps")
            .args(["-o", "ppid=", "-p", &number.to_string()])
            .output()
            .ok()?;
        String::from_utf8_lossy(&seen.stdout).trim().to_owned()
    };
    text.parse().ok()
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

#[test]
fn every_signal_that_stops_lyot_stops_the_command() {
    // The last one is Ctrl+\ on a keyboard. Lyot takes it only where it can
    // tell that its caller did not have it ignored, and only Linux says.
    let quit = cfg!(target_os = "linux").then_some(Signal::QUIT);
    let signals = [Signal::INT, Signal::TERM, Signal::HUP];
    for signal in signals.into_iter().chain(quit) {
        let home = Home::new();
        let list = home.path.join("pids");
        let started = with_signal(&home, signal, "SIG_DFL", LYOT)
            .args(["--stateless", "run", "--timeout", "30", "--", "sh", "-c"])
            .arg("sleep 600 & echo $$ $! > \"$0\"; wait")
            .arg(&list)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut lyot) = started else {
            panic!("cannot start lyot");
        };
        let command = pids(&list, 2);
        assert!(kill_process(Pid::from_child(&lyot), signal).is_ok());
        let status = ended(&mut lyot);
        assert!(all_gone(&command), "{signal:?} left the command running");
        // Lyot ends itself, after it stopped the command and said so.
        assert_eq!(status.and_then(|s| s.code()), Some(1), "{signal:?}");
    }
}

#[test]
fn once_the_command_is_over_a_signal_ends_lyot_as_usual() {
    for signal in [Signal::TERM, Signal::INT, Signal::HUP] {
        let home = Home::new();
        let (list, data) = (home.path.join("pids"), home.path.join("data.json"));
        // More than a pipe holds, so Lyot has to wait for a reader.
        let rows: Vec<String> = (0..8000)
            .map(|n| format!(r#"{{"id":{n},"name":"row {n}","state":"waiting"}}"#))
            .collect();
        assert!(fs::write(&data, format!("[{}]", rows.join(","))).is_ok());
        let started = with_signal(&home, signal, "SIG_DFL", LYOT)
            .args(["--stateless", "run", "--", "sh", "-c"])
            .arg("echo $$ > \"$1\"; exec cat \"$0\"")
            .args([&data, &list])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut lyot) = started else {
            panic!("cannot start lyot");
        };
        // Lyot has taken the command's exit status, so the command is over.
        let command = pids(&list, 1);
        wait_for("end of the command", || gone(command[0]).then_some(()));
        sleep(Duration::from_millis(300));
        assert!(
            matches!(lyot.try_wait(), Ok(None)),
            "nobody reads, so Lyot waits"
        );
        assert!(kill_process(Pid::from_child(&lyot), signal).is_ok());
        let status = ended(&mut lyot);
        assert!(status.is_some(), "{signal:?} did not end Lyot");
        assert_eq!(status.and_then(|s| s.signal()), Some(signal.as_raw()));
    }
}

/// The first process of a sandbox, as the program a container starts, cannot
/// be ended by a signal the way other programs are: the system only lets it
/// leave by itself. Lyot then leaves with the status a shell reports for
/// that signal, and does not crash.
#[cfg(target_os = "linux")]
#[test]
fn as_the_first_process_of_a_sandbox_lyot_leaves_by_itself() {
    let test = "as_the_first_process_of_a_sandbox_lyot_leaves_by_itself";
    if !own_numbers_allowed(test) {
        return;
    }
    // The helper waits until Lyot has taken the command's exit status, and
    // then sends the signal from inside the sandbox, where Lyot is 1.
    let script = r#"setsid sh -c 'while kill -0 "$0" 2> /dev/null; do sleep 0.05; done
        sleep 0.3; kill -s "$1" 1' $$ "$1" > /dev/null 2>&1 &
        exec cat "$0""#;
    for signal in [Signal::TERM, Signal::INT, Signal::HUP] {
        let home = Home::new();
        let data = home.path.join("data.json");
        // More than a pipe holds, so Lyot has to wait for a reader.
        let rows: Vec<String> = (0..8000)
            .map(|n| format!(r#"{{"id":{n},"name":"row {n}","state":"waiting"}}"#))
            .collect();
        assert!(fs::write(&data, format!("[{}]", rows.join(","))).is_ok());
        let number = signal.as_raw();
        // The signal is set inside the sandbox: `unshare` of util-linux
        // 2.37 starts its program with SIGINT and SIGTERM ignored.
        let started = home
            .command("unshare")
            .args(["-Urpf", "--mount-proc"])
            .args(setting(signal, "SIG_DFL", LYOT))
            .args(["--stateless", "run", "--"])
            .args(["sh", "-c", script])
            .arg(&data)
            .arg(number.to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let Ok(mut sandbox) = started else {
            panic!("cannot start unshare");
        };
        let status = ended(&mut sandbox);
        assert!(status.is_some(), "{signal:?} did not end Lyot");
        assert_eq!(
            status.and_then(|s| s.code()),
            Some(128 + number),
            "{signal:?}: {status:?}"
        );
    }
}

/// Whether all of these still run a moment later. They are stopped then, so
/// that the test leaves nothing behind.
#[cfg(target_os = "linux")]
fn all_stay(pids: &[Pid]) -> bool {
    sleep(Duration::from_millis(200));
    let stay = pids.iter().all(|pid| !gone(*pid));
    for pid in pids {
        let _ = kill_process(*pid, Signal::KILL);
    }
    stay
}

/// What left the command's process group but not its session is stopped with
/// the command: GNU `timeout` and a shell with job control put what they
/// start in groups of their own. What made a session of its own, as `setsid`
/// does, asked to outlive its caller. It stays, as with 0.1.4, and so does
/// what it started. Only Linux can find such processes again.
#[cfg(target_os = "linux")]
#[test]
fn a_process_that_left_the_group_does_not_outlive_the_command() {
    // A group of its own as GNU timeout makes one, a session of its own, and
    // a child of each. $0 and $1 are the files for their process numbers.
    let escape = "timeout 600 sh -c 'sleep 600 & echo $$ $! > \"$0\"; wait' \"$0\" &
        setsid sh -c 'sleep 600 & echo $$ $! > \"$0\"; wait' \"$1\" > /dev/null &
        wait";
    for stop in ["timeout", "signal"] {
        let home = Home::new();
        let (group, session) = (home.path.join("group"), home.path.join("session"));
        let started = with_signal(&home, Signal::TERM, "SIG_DFL", LYOT)
            .args(["--stateless", "run", "--timeout"])
            .arg(if stop == "timeout" { "1" } else { "30" })
            .args(["--", "sh", "-c", escape])
            .args([&group, &session])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut lyot) = started else {
            panic!("cannot start lyot");
        };
        let (left_the_group, left_the_session) = (pids(&group, 2), pids(&session, 2));
        if stop == "signal" {
            assert!(kill_process(Pid::from_child(&lyot), Signal::TERM).is_ok());
        }
        let status = ended(&mut lyot);
        let stay = all_stay(&left_the_session);
        assert!(all_gone(&left_the_group), "a {stop} left processes running");
        assert!(stay, "a {stop} stopped a session of its own");
        assert_eq!(status.and_then(|s| s.code()), Some(1), "{stop}");
    }
}

/// Becomes a daemon in the usual way: the program that was started returns
/// at once, and what goes on has a session of its own, is not the first
/// process in it and holds none of the streams it got.
#[cfg(target_os = "linux")]
const DAEMON: &str = r#"
import os, sys, time
if os.fork():
    os._exit(0)
os.setsid()
if os.fork():
    os._exit(0)
nothing = os.open(os.devnull, os.O_RDWR)
for stream in (0, 1, 2):
    os.dup2(nothing, stream)
with open(sys.argv[1], "w") as said:
    said.write(f"{os.getpid()}\n")
time.sleep(600)
"#;

/// A command may start a daemon that is there for other programs too, and
/// for later: gpg-agent, a shared ssh connection, a build server. Such a
/// daemon is no part of the command. A time limit or a signal stops the
/// command and leaves the daemon running, as with 0.1.4.
#[cfg(target_os = "linux")]
#[test]
fn a_daemon_that_the_command_started_lives_on() {
    for stop in ["timeout", "signal"] {
        let home = Home::new();
        let list = home.path.join("pids");
        let started = with_signal(&home, Signal::TERM, "SIG_DFL", LYOT)
            .args(["--stateless", "run", "--timeout"])
            .arg(if stop == "timeout" { "2" } else { "30" })
            .args(["--", "sh", "-c"])
            .arg("python3 -I -c \"$0\" \"$1\"; sleep 600")
            .arg(DAEMON)
            .arg(&list)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(mut lyot) = started else {
            panic!("cannot start lyot");
        };
        let daemon = pids(&list, 1);
        if stop == "signal" {
            assert!(kill_process(Pid::from_child(&lyot), Signal::TERM).is_ok());
        }
        let status = ended(&mut lyot);
        assert!(all_stay(&daemon), "a {stop} stopped the daemon");
        assert_eq!(status.and_then(|s| s.code()), Some(1), "{stop}");
    }
}

/// A shell can turn into Lyot: `exec lyot run` does, and bash does it by
/// itself for the last command of `-c`. The jobs that shell started are then
/// children of Lyot. They are no part of its command, and neither is what
/// they leave behind. Lyot stops its command and nothing else.
#[test]
fn the_jobs_of_a_shell_that_became_lyot_are_left_alone() {
    // $0 is Lyot, $1 the list for the command, $2 the time limit. The
    // command writes down Lyot and itself, and never ends.
    let run = r#""$0" --stateless run --timeout "$2" -- sh -c 'echo $PPID $$ > "$0"; exec sleep 600' "$1""#;
    let job = r#"sleep 600 & echo $! > "$1.jobs";"#;
    // A job that starts a child and ends as soon as the command runs.
    let leaves = r#"sh -c 'sleep 600 & echo $$ $! > "$0.jobs"; until [ -s "$0" ]; do sleep 0.05; done' "$1" &"#;
    let mut wrong = Vec::new();
    for (name, shell, script, count) in [
        (
            "the last command of bash -c",
            "bash",
            format!("{job} {run}"),
            1,
        ),
        ("exec", "sh", format!("{job} exec {run}"), 1),
        ("a job that ends", "sh", format!("{leaves} exec {run}"), 2),
    ] {
        for stop in ["timeout", "signal"] {
            let home = Home::new();
            let list = home.path.join("pids");
            let started = with_signal(&home, Signal::TERM, "SIG_DFL", shell)
                .args(["-c", &script, LYOT])
                .arg(&list)
                .arg(if stop == "timeout" { "3" } else { "30" })
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn();
            let Ok(mut lyot) = started else {
                panic!("cannot start {shell}");
            };
            let jobs = pids(&home.path.join("pids.jobs"), count);
            let command = pids(&list, 2);
            let kept = jobs[jobs.len() - 1];
            if let [first, _] = jobs[..] {
                // Its parent ends while the command runs.
                let first = first.as_raw_nonzero().get();
                wait_for("end of the parent", || parent(kept).filter(|p| *p != first));
                assert!(matches!(lyot.try_wait(), Ok(None)), "the command is over");
            }
            if stop == "signal" {
                assert!(kill_process(command[0], Signal::TERM).is_ok());
            }
            let status = ended(&mut lyot);
            let stopped = all_gone(&command[1..]);
            sleep(Duration::from_millis(200));
            if gone(kept) {
                wrong.push(format!("{name}, {stop}: the job of the shell was stopped"));
            }
            let _ = kill_process(kept, Signal::KILL);
            if !stopped {
                wrong.push(format!("{name}, {stop}: the command still runs"));
            }
            if status.and_then(|s| s.code()) != Some(1) {
                wrong.push(format!("{name}, {stop}: ended with {status:?}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// Whether this system lets a program make process numbers of its own.
/// Where it does not, this writes a line that starts with SKIPPED, so that
/// nobody takes a test that was left out for one that ran.
#[cfg(target_os = "linux")]
fn own_numbers_allowed(test: &str) -> bool {
    let tried = Command::new("unshare")
        .args(["-Urpf", "--mount-proc", "true"])
        .stdin(Stdio::null())
        .output();
    let allowed = tried.is_ok_and(|done| done.status.success());
    if !allowed {
        // Written past the test harness, which hides what a passing test prints.
        let _ = writeln!(
            std::io::stderr(),
            "SKIPPED {test}: this system does not allow `unshare -Urpf --mount-proc`"
        );
    }
    allowed
}

/// The outer sandbox has process numbers and a `/proc` of its own. It uses
/// up some numbers, so that the inner sandbox counts differently.
#[cfg(target_os = "linux")]
const OUTSIDE_PROC: &str = r#"
i=0; while [ $i -lt 100 ]; do (:) & i=$((i + 1)); done; wait
exec unshare -pf sh -c "$2" "$0" "$1"
"#;

/// The inner sandbox has numbers of its own again, but `/proc` is still the
/// one from outside. $0 is Lyot, $1 a folder. The command starts a helper
/// in a group of its own and writes down the number `/proc` has for it. Then
/// this shell starts a job of its own that has the same number in here.
#[cfg(target_os = "linux")]
const STALE_PROC: &str = r#"
"$0" --stateless run --timeout 3 -- sh -c '
    timeout 611 sleep 611 > /dev/null 2>&1 &
    for list in /proc/self/task/*/children; do read -r helper < "$list"; done
    echo "$helper" > "$0/helper"
    exec sleep 612' "$1" > /dev/null 2> "$1/said" &
lyot=$!
tries=0
until [ -s "$1/helper" ] || [ $tries -gt 40 ]; do sleep 0.05; tries=$((tries + 1)); done
read -r helper < "$1/helper"
last=0
while [ "$last" -lt "$((helper - 1))" ]; do (:) & last=$!; wait $last; done
sleep 613 &
job=$!
echo "helper $helper job $job"
wait $lyot
echo "lyot $?"
sleep 0.3
if kill -0 $job 2> /dev/null; then echo "the job runs"; else echo "the job was stopped"; fi
"#;

/// A sandbox can give Lyot process numbers of its own and still show the
/// `/proc` from outside: `unshare -pf` without `--mount-proc` does, and so
/// does `bwrap --dev-bind / / --unshare-pid`. The numbers in that `/proc`
/// name other processes in the sandbox. Lyot must not stop those.
#[cfg(target_os = "linux")]
#[test]
fn numbers_from_the_proc_of_another_sandbox_stop_nothing() {
    if !own_numbers_allowed("numbers_from_the_proc_of_another_sandbox_stop_nothing") {
        return;
    }
    let home = Home::new();
    let done = finish(
        home.command("unshare")
            .args(["-Urpf", "--mount-proc", "sh", "-c", OUTSIDE_PROC, LYOT])
            .arg(&home.path)
            .arg(STALE_PROC),
        "",
    );
    let said = String::from_utf8_lossy(&done.stdout);
    let errors = String::from_utf8_lossy(&done.stderr);
    let lines: Vec<&str> = said.lines().collect();
    let [numbers, lyot, job] = lines[..] else {
        panic!("the sandbox said: {said}{errors}");
    };
    // Without this the test shows nothing: the two numbers have to meet.
    let met: Vec<&str> = numbers.split(' ').collect();
    assert!(
        matches!(met[..], ["helper", a, "job", b] if a == b),
        "{numbers}"
    );
    assert_eq!(lyot, "lyot 1", "{said}{errors}");
    assert_eq!(job, "the job runs", "{said}{errors}");
}

/// Some supervisors and scripts start their tools with SIGCHLD ignored. The
/// system then forgets a child the moment it ends, and gives its number to
/// the next process that needs one. Lyot has to learn how its command ended
/// all the same.
#[test]
fn a_caller_that_ignores_sigchld_gets_the_result() {
    let home = Home::new();
    let done = finish(
        with_signal(&home, Signal::CHILD, "SIG_IGN", LYOT)
            .args(["--stateless", "run", "--", "sh", "-c"])
            .arg(r#"echo '{"ok":1}'"#),
        "",
    );
    let errors = String::from_utf8_lossy(&done.stderr);
    assert!(done.status.success(), "{errors}");
    assert_eq!(
        String::from_utf8_lossy(&done.stdout).trim(),
        r#"{"ok":1}"#,
        "{errors}"
    );
}

/// `nohup` starts its program with SIGHUP ignored, and a shell without job
/// control starts `command &` with Ctrl+C and Ctrl+\ ignored, so that the
/// keys do not reach what runs in the background. A signal that was ignored
/// when Lyot started stays ignored, and the run goes on. Only Linux tells
/// Lyot what its caller ignored.
#[cfg(target_os = "linux")]
#[test]
fn a_signal_the_caller_ignored_stays_ignored() {
    for signal in [Signal::HUP, Signal::INT, Signal::QUIT, Signal::TERM] {
        let home = Home::new();
        let list = home.path.join("pids");
        let started = with_signal(&home, signal, "SIG_IGN", LYOT)
            .args(["--stateless", "run", "--timeout", "20", "--", "sh", "-c"])
            .arg(r#"echo $$ > "$0"; sleep 0.5; echo '{"ok":1}'"#)
            .arg(&list)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn();
        let Ok(lyot) = started else {
            panic!("cannot start lyot");
        };
        // The command runs, so Lyot is there and has made its arrangements.
        let command = pids(&list, 1);
        assert!(kill_process(Pid::from_child(&lyot), signal).is_ok());
        let Ok(done) = lyot.wait_with_output() else {
            panic!("lyot did not end");
        };
        let errors = String::from_utf8_lossy(&done.stderr);
        assert!(all_gone(&command), "{signal:?}: the command still runs");
        assert!(done.status.success(), "{signal:?}: {errors}");
        assert_eq!(
            String::from_utf8_lossy(&done.stdout).trim(),
            r#"{"ok":1}"#,
            "{signal:?}: {errors}"
        );
    }
}

/// A command that ends in time may leave a helper running, as before.
#[test]
fn a_helper_of_a_command_that_ended_keeps_running() {
    let home = Home::new();
    let list = home.path.join("pids");
    let done = finish(
        home.command(LYOT)
            .args(["--stateless", "run", "--", "sh", "-c"])
            .arg("sleep 600 >/dev/null 2>&1 & echo $! > \"$0\"; echo '{\"a\":1}'")
            .arg(&list),
        "",
    );
    assert!(done.status.success());
    assert_eq!(String::from_utf8_lossy(&done.stdout).trim(), r#"{"a":1}"#);
    let helper = pids(&list, 1);
    sleep(Duration::from_millis(200));
    assert!(!gone(helper[0]), "the helper was stopped");
    assert!(kill_process(helper[0], Signal::KILL).is_ok());
}

/// Start a program in a terminal of its own and type one line. Print how
/// many seconds it took to end, how it ended and what it wrote.
const IN_A_TERMINAL: &str = r#"
import os, pty, select, sys, time
pid, terminal = pty.fork()
if pid == 0:
    os.execv(sys.argv[1], sys.argv[1:])
start, said = time.time(), b""
time.sleep(0.3)
os.write(terminal, b"typed\n")
while time.time() - start < 15:
    if select.select([terminal], [], [], 0.05)[0]:
        # Once the program has ended, Linux reports an error and macOS an empty read.
        try:
            part = os.read(terminal, 4096)
        except OSError:
            break
        if not part:
            break
        said += part
    elif os.waitpid(pid, os.WNOHANG)[0]:
        pid = 0
        break
if pid:
    try:
        os.kill(pid, 9)
    except OSError:
        pass
print(round(time.time() - start), said.decode("utf-8", "replace"))
"#;

/// The system stops a command that reads the terminal from the background.
/// Lyot must say so, not wait for the time limit and blame that.
#[test]
fn a_command_that_asks_the_terminal_is_reported_at_once() {
    let home = Home::new();
    for command in ["read answer; echo '{}'", "stty -echo; echo '{}'"] {
        let done = finish(
            home.command("python3")
                .args(["-I", "-c", IN_A_TERMINAL, LYOT, "--stateless", "run"])
                .args(["--timeout", "10", "--", "sh", "-c", command]),
            "",
        );
        let said = String::from_utf8_lossy(&done.stdout);
        let seconds: u64 = said
            .split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(99);
        assert!(said.contains("asked for the terminal"), "{command}: {said}");
        assert!(seconds < 5, "{command} took {seconds} seconds: {said}");
    }
}
