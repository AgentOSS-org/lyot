//! Execute one requested argv, with a hard limit on captured output.
//! The browser has no path to this module.
mod wrap;
use crate::engine::{self, INPUT_LIMIT};
use std::{
    ffi::OsString,
    io::{self, Read},
    path::Path,
    process::{Command, Stdio},
    sync::{
        Arc, Mutex, PoisonError,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel, sync_channel},
    },
    time::{Duration, Instant},
};
pub use wrap::run as wrap;

/// Only include known command words. A free-form argument might be private.
#[derive(Debug)]
pub struct Match {
    pub key: String,
    pub kind: &'static str,
}
impl Match {
    pub fn explicit(key: &str) -> Self {
        Self {
            key: key.into(),
            kind: "explicit",
        }
    }
    pub fn stdin() -> Self {
        Self {
            key: "stdin".into(),
            kind: "unnamed-stdin",
        }
    }
    pub fn ambiguous(&self) -> bool {
        !matches!(self.kind, "explicit" | "operation")
    }
}
// The endings Windows runs, in the order it tries them.
const PROGRAMS: [&str; 4] = ["com", "exe", "bat", "cmd"];
fn is_program(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| PROGRAMS.iter().any(|kind| e.eq_ignore_ascii_case(kind)))
}
pub fn source(args: &[OsString]) -> Match {
    let mut words = args.iter().map(|s| s.to_str().unwrap_or_default());
    let program = Path::new(words.next().unwrap_or_default());
    // On Windows, gh.exe is the same program as gh.
    let program = if cfg!(windows) && is_program(program) {
        program.file_stem()
    } else {
        program.file_name()
    };
    let program = program.and_then(|p| p.to_str()).unwrap_or("");
    let a = words.next().unwrap_or_default();
    let b = words.next().unwrap_or_default();
    let key = match (program, a, b) {
        (
            "gh",
            "pr" | "issue" | "run" | "repo" | "release" | "workflow",
            "list" | "view" | "checks" | "status" | "search",
        ) => format!("gh.{a}.{b}"),
        ("gh", "api", _) => {
            return Match {
                key: "gh.api".into(),
                kind: "generic-api",
            };
        }
        ("onewire", "peek" | "pull" | "history" | "list", _) => format!("onewire.{a}"),
        ("docker" | "podman", "ps" | "images" | "inspect" | "stats", _) => format!("{program}.{a}"),
        ("kubectl", "get", "pods" | "deployments" | "services" | "nodes" | "events" | "jobs") => {
            format!("kubectl.get.{b}")
        }
        (
            "aws",
            "s3" | "s3api" | "ec2" | "lambda" | "ecs",
            "list-buckets" | "describe-instances" | "list-functions" | "list-clusters",
        ) => format!("aws.{a}.{b}"),
        ("npm" | "cargo", "audit" | "metadata" | "list" | "ls" | "view", _) => {
            format!("{program}.{a}")
        }
        _ => {
            return Match {
                key: if crate::valid_name(program) {
                    program.to_owned()
                } else {
                    "command".into()
                },
                kind: "executable",
            };
        }
    };
    // These flags can return a different structure for the same operation.
    // Never turn a template, query or arbitrary path into a persistent key.
    let custom = args.iter().skip(1).filter_map(|v| v.to_str()).any(|v| {
        let flag = v.split('=').next().unwrap_or("");
        matches!(
            flag,
            "--jq"
                | "--template"
                | "--query"
                | "--output"
                | "--format"
                | "--slurp"
                | "--paginate"
                | "--watch"
                | "--stream"
                | "--raw"
                | "--jsonpath"
        ) || (program == "gh" && (flag.starts_with("-q") || flag.starts_with("-t")))
            || (program == "kubectl" && flag.starts_with("-o") && v != "-o=json")
    });
    Match {
        key,
        kind: if custom {
            "output-variant"
        } else {
            "operation"
        },
    }
}

const TERMINAL: &str = "Command stopped because it asked for the terminal, which lyot run keeps for itself. Give it its input with a pipe or < FILE, or run it without lyot first if it asks a question.";

/// How the command ended, for the reader of an error.
#[derive(Debug, Default)]
pub struct Child {
    /// Nothing if it did not start, or if a signal or Lyot stopped it.
    pub exit: Option<i32>,
    /// The end of its stderr, safe to print. Only if somebody asked for it.
    pub stderr: Option<String>,
}

/// Most of stderr that is ever shown, and what is held to find that end.
const TAIL_LINES: usize = 20;
const TAIL_BYTES: usize = 2 * 1024;
const TAIL_HELD: usize = 4 * TAIL_BYTES;

/// The last lines of what a program wrote. It is not JSON and nobody checked
/// it, so what could change a screen is escaped.
fn tail(data: &[u8]) -> String {
    let mut lines = Vec::new();
    let mut room = TAIL_BYTES;
    let text = String::from_utf8_lossy(data);
    for line in text.trim_end().lines().rev().take(TAIL_LINES) {
        let mut shown = String::new();
        for c in line.trim_end().chars() {
            if c == '\t' {
                shown.push(' ');
            } else if engine::unsafe_char(c) {
                shown.extend(c.escape_unicode());
            } else {
                shown.push(c);
            }
        }
        if shown.len() > room {
            // The end of a line that is too long still says the most.
            let mut start = shown.len() - room;
            while !shown.is_char_boundary(start) {
                start += 1;
            }
            lines.push(shown.split_off(start));
            break;
        }
        room -= shown.len();
        lines.push(shown);
        room = room.saturating_sub(1);
    }
    lines.reverse();
    lines.join("\n")
}

/// Keeps the end of a stream while a thread reads it to its end, so that the
/// program can never block on it.
struct Tail {
    data: Arc<Mutex<Vec<u8>>>,
    over: Receiver<()>,
}

impl Tail {
    fn of(mut pipe: impl Read + Send + 'static) -> Result<Self, String> {
        let data = Arc::new(Mutex::new(Vec::new()));
        let (send, over) = channel();
        let held = Arc::clone(&data);
        std::thread::Builder::new()
            .spawn(move || {
                let mut buf = [0_u8; 4096];
                loop {
                    match pipe.read(&mut buf) {
                        Ok(0) => break,
                        Ok(n) => {
                            let mut held = held.lock().unwrap_or_else(PoisonError::into_inner);
                            held.extend_from_slice(&buf[..n]);
                            let extra = held.len().saturating_sub(TAIL_HELD);
                            held.drain(..extra);
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                        Err(_) => break,
                    }
                }
                let _ = send.send(());
            })
            .map_err(|_| "Cannot monitor command output.")?;
        Ok(Self { data, over })
    }

    /// A process that the command left behind can hold the stream open, so
    /// this does not wait for its end for long.
    fn end(self) -> String {
        let _ = self.over.recv_timeout(Duration::from_millis(500));
        tail(&self.data.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Someone quoted a whole command line. Lyot starts one program without a
/// shell, so it says how to write that instead. It never repeats the line.
fn unstarted(cmd: &OsString, alone: bool) -> String {
    let text = cmd.to_string_lossy();
    if alone && text.contains(['|', ';', '&', '<', '>', '$', '`']) {
        return "lyot run takes one program, not a shell pipeline. For a pipe: your-command | lyot --keep a,b".into();
    }
    if alone && text.trim().contains(' ') {
        return "lyot run takes a program and its arguments, not one quoted line. Leave out the quotes: lyot run -- PROGRAM ARGS".into();
    }
    "Command could not start. Check PATH and executable permissions.".into()
}

/// Run a command once and return its stdout. `child` learns how it ended.
pub fn capture(
    args: &[OsString],
    seconds: u64,
    show_stderr: bool,
    report: &mut Child,
) -> Result<String, String> {
    let Some((cmd, argv)) = args.split_first() else {
        return Err("Supply a command after --.".into());
    };
    if !(1..=3600).contains(&seconds) {
        return Err("Timeout must be 1 to 3600 seconds.".into());
    }
    let tree = platform::Tree::new()?;
    let start = Instant::now();
    let limit = Duration::from_secs(seconds);
    let mut command = Command::new(platform::program(cmd));
    command
        .args(argv)
        .env_remove("LYOT_TEAM_TOKEN")
        .env_remove("LYOT_TEAM_TOKEN_FILE")
        .env_remove("FIELDKEEP_TEAM_TOKEN")
        .env_remove("FIELDKEEP_TEAM_TOKEN_FILE")
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(if show_stderr {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let mut child = tree
        .start(&mut command)
        .map_err(|_| unstarted(cmd, argv.is_empty()))?;
    let mut stderr = None;
    let mut ended = false;
    let result = (|| -> Result<Vec<u8>, String> {
        let pipe = child.stdout.take().ok_or("Could not capture stdout.")?;
        let chunks = read(pipe)?;
        stderr = child.stderr.take().map(Tail::of).transpose()?;
        let mut data = Vec::new();
        let mut open = true;
        loop {
            if tree.interrupted() {
                return Err("Command interrupted. Check upstream state before retrying.".into());
            }
            let left = limit.saturating_sub(start.elapsed());
            if left.is_zero() {
                return Err("Command timed out. Verify upstream state before retrying.".into());
            }
            if open {
                match chunks.recv_timeout(left.min(Duration::from_millis(50))) {
                    Ok(Ok(chunk)) if data.len() + chunk.len() <= INPUT_LIMIT => data.extend(chunk),
                    Ok(Ok(_)) => return Err(
                        "Command exceeded 64 MiB. Check upstream state and ask for fewer records."
                            .into(),
                    ),
                    Ok(Err(_)) => return Err("Could not read command output.".into()),
                    Err(RecvTimeoutError::Timeout) if tree.waits_for_terminal(&child) => {
                        return Err(TERMINAL.into());
                    }
                    Err(RecvTimeoutError::Timeout) => (),
                    Err(RecvTimeoutError::Disconnected) => open = false,
                }
                continue;
            }
            match child
                .try_wait()
                .map_err(|_| "Could not check command status.")?
            {
                Some(status) => {
                    ended = true;
                    report.exit = status.code();
                    if status.success() {
                        return Ok(data);
                    }
                    return Err(if show_stderr {
                        format!("Command failed ({status}). Discarded stdout.")
                    } else {
                        format!(
                            "Command failed ({status}). Discarded stdout and stderr. If it is safe to run again, lyot run --show-stderr prints the end of stderr."
                        )
                    });
                }
                None if tree.waits_for_terminal(&child) => return Err(TERMINAL.into()),
                None => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    })();
    // A command that ended may leave a background process running.
    if ended {
        tree.release();
    } else {
        tree.kill(&mut child);
    }
    report.stderr = stderr.map(Tail::end).filter(|text| !text.is_empty());
    engine::text(result?).ok_or_else(|| "Command returned invalid UTF-8.".into())
}

fn read(pipe: impl Read + Send + 'static) -> Result<Chunks, String> {
    let (give, chunks) = reader()?;
    let _ = give.send(pipe);
    Ok(chunks)
}

type Chunks = Receiver<io::Result<Vec<u8>>>;

// A read cannot be interrupted on every system, so it gets a thread. The
// thread ends with the pipe, or with this process. It starts before there is
// a pipe, so that a command only starts once somebody can read it.
fn reader<P: Read + Send + 'static>() -> Result<(Sender<P>, Chunks), String> {
    let (give, pipe) = channel::<P>();
    let (send, chunks) = sync_channel(4);
    std::thread::Builder::new()
        .spawn(move || {
            let Ok(mut pipe) = pipe.recv() else {
                return;
            };
            let mut buf = [0_u8; 65536];
            loop {
                let chunk = match pipe.read(&mut buf) {
                    Ok(0) => return,
                    Ok(n) => Ok(buf[..n].to_vec()),
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => Err(e),
                };
                let failed = chunk.is_err();
                if send.send(chunk).is_err() || failed {
                    return;
                }
            }
        })
        .map_err(|_| "Cannot monitor command output.")?;
    Ok((give, chunks))
}

/// The command and every process it starts.
#[cfg(unix)]
mod platform {
    use rustix::process::{
        Pid, Signal, WaitId, WaitIdOptions, getpid, kill_process, kill_process_group, waitid,
    };
    use signal_hook::{
        consts::{SIGCHLD, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTTIN, SIGTTOU},
        flag,
        low_level::{self, emulate_default_handler},
    };
    use std::{
        ffi::{OsStr, OsString},
        io,
        os::unix::process::{CommandExt, ExitStatusExt},
        process::{Child, Command, ExitCode, ExitStatus},
        sync::{
            Arc,
            atomic::{AtomicBool, AtomicUsize, Ordering},
        },
    };

    /// `asked` holds the signal that asked Lyot to stop, or 0. `over` says
    /// that the command is gone. `adopted` says that whatever the command
    /// leaves behind becomes a child of Lyot, and that Lyot has no others.
    pub(super) struct Tree {
        asked: Arc<AtomicUsize>,
        over: Arc<AtomicBool>,
        adopted: bool,
    }

    impl Tree {
        // While the command runs, a signal only leaves a note, so that Lyot
        // can stop the command before it ends itself. Afterwards a signal
        // ends Lyot as it ends any program. Ctrl+\ is on the list because it
        // would otherwise end Lyot alone and leave the command running.
        //
        // The first process of a sandbox, as the program a container
        // starts, cannot end that way: the system lets no signal of its own
        // end it, and the attempt ends in a crash. There Lyot leaves by
        // itself, with the status a shell reports for the signal.
        //
        // A signal that was ignored when Lyot started stays ignored: its
        // caller asked for that, as `nohup` does and a shell for `command &`.
        pub(super) fn new() -> Result<Self, String> {
            let failed = "Could not register cancellation handlers.";
            let asked = Arc::new(AtomicUsize::new(0));
            let over = Arc::new(AtomicBool::new(false));
            let left = left_alone();
            for signal in [SIGTERM, SIGINT, SIGHUP, SIGQUIT] {
                if left & (1 << (signal - 1)) != 0 {
                    continue;
                }
                let number = usize::try_from(signal).map_err(|_| failed)?;
                let ends = if getpid().is_init() {
                    flag::register_conditional_shutdown(signal, 128 + signal, Arc::clone(&over))
                } else {
                    flag::register_conditional_default(signal, Arc::clone(&over))
                };
                ends.and_then(|_| flag::register_usize(signal, Arc::clone(&asked), number))
                    .map_err(|_| failed)?;
            }
            // A caller can start Lyot with SIGCHLD ignored. The system then
            // forgets a child the moment it ends: Lyot could not ask how
            // the command ended, and the number of the child could go to
            // another process while Lyot still uses it. A handler turns
            // that off. It has nothing else to do.
            flag::register(SIGCHLD, Arc::new(AtomicBool::new(false))).map_err(|_| failed)?;
            let adopted = orphans::adopt();
            Ok(Self {
                asked,
                over,
                adopted,
            })
        }
        pub(super) fn start(&self, command: &mut Command) -> io::Result<Child> {
            command.process_group(0).spawn()
        }
        pub(super) fn interrupted(&self) -> bool {
            self.asked.load(Ordering::SeqCst) != 0
        }
        // The command is in a group of its own, in the background of the
        // terminal. When it reads the terminal or changes its settings, the
        // system stops the whole group until somebody brings it forward.
        // Nobody will, so do not wait for the time limit. The look takes
        // nothing away from what `try_wait` gets to see later.
        pub(super) fn waits_for_terminal(&self, child: &Child) -> bool {
            let look = WaitIdOptions::STOPPED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            let stopped = waitid(WaitId::Pid(Pid::from_child(child)), look);
            let by = stopped.ok().flatten().and_then(|s| s.stopping_signal());
            by == Some(SIGTTIN) || by == Some(SIGTTOU)
        }
        // A signal may have come after the last look at the note. Lyot was
        // asked to stop, so it does not go on to print the result.
        pub(super) fn release(self) {
            self.over.store(true, Ordering::SeqCst);
            if let Ok(signal @ 1..) = i32::try_from(self.asked.load(Ordering::SeqCst)) {
                if getpid().is_init() {
                    low_level::exit(128 + signal);
                }
                let _ = emulate_default_handler(signal);
            }
        }
        // The child is not reaped yet, even if it ended. That keeps its
        // process ID taken, so the group cannot be another one.
        pub(super) fn kill(self, child: &mut Child) {
            let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
            let _ = child.kill();
            let _ = child.wait();
            if self.adopted {
                orphans::stop();
            }
        }
    }

    impl Drop for Tree {
        fn drop(&mut self) {
            self.over.store(true, Ordering::SeqCst);
        }
    }

    /// The signals that Lyot leaves as it finds them, one bit each, the
    /// lowest for signal 1: those that were ignored when Lyot started. Linux
    /// says so in a file.
    #[cfg(target_os = "linux")]
    fn left_alone() -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let ignored = status.lines().find_map(|line| line.strip_prefix("SigIgn:"));
        let ignored = ignored.and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok());
        ignored.unwrap_or(0)
    }

    /// Other systems tell a program what is ignored only through code that
    /// the compiler cannot check. There Lyot takes the three signals that
    /// 0.1.4 took, ignored or not, and leaves Ctrl+\ alone as 0.1.4 did:
    /// taking it would stop the command of a caller that has it ignored.
    /// The price is that Ctrl+\ there still ends Lyot and not the command.
    #[cfg(not(target_os = "linux"))]
    fn left_alone() -> u64 {
        1 << (SIGQUIT - 1)
    }

    /// A process can leave the group of the command, as the `timeout` of
    /// GNU and a shell with job control do with what they start. Stopping
    /// the group misses it. Linux can hand every process that loses its
    /// parent to Lyot, so that whatever is left of the command shows up as
    /// a child of Lyot.
    ///
    /// That is only safe while Lyot has no children of its own. It has some
    /// when a shell turned into Lyot, as `exec lyot run` does and as bash
    /// does by itself for the last command of `-c`: the background jobs of
    /// that shell are then children of Lyot, and what they leave behind
    /// would come to Lyot as well. Nothing here may touch them.
    #[cfg(target_os = "linux")]
    mod orphans {
        use rustix::process::{
            Pid, Signal, WaitId, WaitIdOptions, WaitOptions, getpid, kill_process,
            set_child_subreaper, wait, waitid,
        };
        use std::{fs, thread::sleep, time::Duration};

        /// Ask for the orphans, before the command starts. Says no, and asks
        /// for nothing, when Lyot has children already or cannot tell.
        pub(super) fn adopt() -> bool {
            counts_as_lyot_does()
                && children().is_some_and(|mine| mine.is_empty())
                && set_child_subreaper(Some(getpid())).is_ok()
        }

        /// Whether `/proc` numbers the processes as the system does for
        /// Lyot. A sandbox can give Lyot process numbers of its own and
        /// still show the `/proc` from outside. The numbers in there then
        /// name other processes in the sandbox, or none.
        fn counts_as_lyot_does() -> bool {
            let me = getpid().as_raw_nonzero().to_string();
            let named =
                fs::read_link("/proc/self").is_ok_and(|link| link.as_os_str() == me.as_str());
            // `NSpid` has one number for each way of counting, from the one
            // of `/proc` down to the one of Lyot. Old systems leave it out.
            let ways = fs::read_to_string("/proc/self/status").ok().map(|status| {
                let numbers = status.lines().find_map(|line| line.strip_prefix("NSpid:"));
                numbers.map_or(1, |numbers| numbers.split_ascii_whitespace().count())
            });
            named && ways == Some(1)
        }

        /// The children of this process, or nothing if the list cannot be
        /// read in full. Linux lists them for each thread.
        fn children() -> Option<Vec<Pid>> {
            let mut found = Vec::new();
            for thread in fs::read_dir("/proc/self/task").ok()? {
                let list = fs::read_to_string(thread.ok()?.path().join("children")).ok()?;
                for number in list.split_ascii_whitespace() {
                    found.push(Pid::from_raw(number.parse().ok()?)?);
                }
            }
            Some(found)
        }

        /// Stop what is left of the command in the session of Lyot, and what
        /// that leaves behind in turn. Only for a `Tree` that adopted: then
        /// every child comes from the command. A second is enough for
        /// thousands of processes, and bounds the wait for one that keeps
        /// starting more.
        ///
        /// A process that made a session of its own asked to outlive its
        /// caller, as a daemon does that is there for other programs too.
        /// It stays, and so does what it started, as with 0.1.4.
        ///
        /// A number from the list is only used once the system agrees that
        /// it is a child of Lyot. A child keeps its number until Lyot takes
        /// it off the list below, so the signal cannot reach another
        /// process.
        pub(super) fn stop() {
            let look = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            let Some(mine) = session("self") else {
                return;
            };
            for _ in 0..1000 {
                let listed = children();
                // A list that cannot be read now may be readable next time.
                let mut left = listed.is_none();
                for pid in listed.into_iter().flatten() {
                    let number = pid.as_raw_nonzero().to_string();
                    if waitid(WaitId::Pid(pid), look).is_ok() && session(&number) == Some(mine) {
                        left = true;
                        let _ = kill_process(pid, Signal::KILL);
                    }
                }
                // Take the ones that ended off the list. `wait` reaps any child,
                // not only those in Lyot's own process group.
                while matches!(wait(WaitOptions::NOHANG), Ok(Some(_))) {}
                if !left {
                    return;
                }
                sleep(Duration::from_millis(1));
            }
        }

        /// The session of a process, named by its number or `self`, as
        /// `/proc` has it: 0 for a session that began outside the sandbox.
        /// The system call says the same, but the library cannot hold a 0.
        fn session(of: &str) -> Option<i32> {
            let stat = fs::read_to_string(format!("/proc/{of}/stat")).ok()?;
            // After the name of the program, which may hold anything, come
            // the state, the parent, the group and the session.
            let fields = stat.rsplit_once(')')?.1;
            fields.split_ascii_whitespace().nth(3)?.parse().ok()
        }
    }

    #[cfg(not(target_os = "linux"))]
    mod orphans {
        pub(super) fn adopt() -> bool {
            false
        }
        pub(super) fn stop() {}
    }

    pub(super) fn program(name: &OsStr) -> OsString {
        name.to_owned()
    }

    /// Give the process to another program. This only returns if that fails.
    pub(super) fn become_it(command: &mut Command) -> io::Result<ExitCode> {
        Err(command.exec())
    }

    /// Note a signal in place of ending. One that was ignored stays ignored, and a child can be
    /// waited for even if the caller ignores its own.
    pub(super) fn notes() -> Arc<AtomicUsize> {
        let asked = Arc::new(AtomicUsize::new(0));
        let left = left_alone();
        for signal in [SIGTERM, SIGINT, SIGHUP, SIGQUIT] {
            if left & (1 << (signal - 1)) == 0
                && let Ok(number) = usize::try_from(signal)
            {
                let _ = flag::register_usize(signal, Arc::clone(&asked), number);
            }
        }
        let _ = flag::register(SIGCHLD, Arc::new(AtomicBool::new(false)));
        asked
    }

    /// The child is not reaped here, so its number is still its own.
    pub(super) fn pass_on(child: &Child, signal: usize) {
        let signal = i32::try_from(signal).ok().and_then(Signal::from_named_raw);
        if let Some(signal) = signal {
            let _ = kill_process(Pid::from_child(child), signal);
        }
    }

    /// How a shell reports the end of a command.
    pub(super) fn code(status: ExitStatus) -> u8 {
        let code = status
            .code()
            .or_else(|| status.signal().map(|signal| 128 + signal));
        code.and_then(|code| u8::try_from(code).ok()).unwrap_or(1)
    }
}

/// The command and every process it starts.
#[cfg(windows)]
mod platform {
    use lyot_windows::Job;
    use std::{
        env,
        ffi::{OsStr, OsString},
        io,
        path::Path,
        process::{Child, Command, ExitCode, ExitStatus},
        sync::{Arc, atomic::AtomicUsize},
    };

    // Ctrl+C ends this process, and the job then ends the rest.
    pub(super) struct Tree(&'static Job);

    impl Tree {
        pub(super) fn new() -> Result<Self, String> {
            Job::hold()
                .map(Self)
                .map_err(|_| "Could not group the command with the processes it starts.".into())
        }
        pub(super) fn start(&self, command: &mut Command) -> io::Result<Child> {
            command.spawn().inspect_err(|_| {
                let _ = self.0.release();
            })
        }
        pub(super) fn interrupted(&self) -> bool {
            false
        }
        pub(super) fn waits_for_terminal(&self, _: &Child) -> bool {
            false
        }
        pub(super) fn release(self) {
            let _ = self.0.release();
        }
        // The command stops here. What it started stops when this process
        // prints the error and exits, because that closes the job.
        pub(super) fn kill(self, child: &mut Child) {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    pub(super) fn become_it(command: &mut Command) -> io::Result<ExitCode> {
        command.status().map(|status| ExitCode::from(code(status)))
    }

    // Ctrl+C reaches every program of the console.
    pub(super) fn notes() -> Arc<AtomicUsize> {
        Arc::default()
    }

    pub(super) fn pass_on(_: &Child, _: usize) {}

    // The codes here can be larger than what Rust lets a program return.
    pub(super) fn code(status: ExitStatus) -> u8 {
        let code = status.code().unwrap_or(1);
        u8::try_from(code).unwrap_or(1)
    }

    // Windows itself looks only for .exe files. Tools such as npm and az are
    // .cmd files, so look for those too, in the order of PATH.
    pub(super) fn program(name: &OsStr) -> OsString {
        let path = Path::new(name);
        if path.components().count() == 1
            && !super::is_program(path)
            && let Some(dirs) = env::var_os("PATH")
        {
            for dir in env::split_paths(&dirs).filter(|d| d.is_absolute()) {
                for kind in super::PROGRAMS {
                    let mut file = dir.join(name).into_os_string();
                    file.push(".");
                    file.push(kind);
                    if Path::new(&file).is_file() {
                        return file;
                    }
                }
            }
        }
        name.to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn run(line: &str, seconds: u64) -> Result<String, String> {
        let shell = if cfg!(windows) {
            ["cmd", "/c"]
        } else {
            ["sh", "-c"]
        };
        let args: Vec<_> = shell
            .into_iter()
            .chain([line])
            .map(OsString::from)
            .collect();
        capture(&args, seconds, false, &mut Child::default())
    }

    #[test]
    fn captures_output_and_reports_failure() {
        assert_eq!(run("echo {}", 60).unwrap().trim(), "{}");
        let error = run("echo {}&& exit 3", 60).unwrap_err();
        assert!(error.contains("Discarded stdout and stderr."), "{error}");
        let missing = [OsString::from("lyot-no-such-program")];
        let mut child = Child::default();
        let error = capture(&missing, 60, true, &mut child).unwrap_err();
        assert!(error.contains("PATH") && child.exit.is_none(), "{error}");
    }

    #[test]
    fn the_end_of_stderr_is_short_and_safe_to_print() {
        assert_eq!(tail(b""), "");
        assert_eq!(
            tail(b"one\r\n\x1b[31mtwo\x07\xff\n\n"),
            "one\n\\u{1b}[31mtwo\\u{7}\u{fffd}"
        );
        let many: String = (0..100).map(|n| format!("line {n}\n")).collect();
        let shown = tail(many.as_bytes());
        assert!(shown.starts_with("line 80\n") && shown.ends_with("\nline 99"));
        for long in ["\u{e9}".repeat(4000), "\u{1b}".repeat(4000)] {
            let shown = tail(format!("start {long} end").as_bytes());
            assert!(shown.len() <= TAIL_BYTES && shown.ends_with(" end"));
            assert!(shown.len() > TAIL_BYTES - 4, "{}", shown.len());
        }
        let lines = tail(format!("{}\n", "x".repeat(300)).repeat(30).as_bytes());
        assert!(lines.len() <= TAIL_BYTES, "{}", lines.len());
    }

    #[test]
    fn a_process_that_keeps_the_pipe_open_cannot_delay_the_timeout() {
        let line = if cfg!(windows) {
            "start /b ping -n 30 127.0.0.1"
        } else {
            "sleep 30 & echo {}"
        };
        let start = Instant::now();
        let error = run(line, 1).unwrap_err();
        assert!(error.contains("timed out"), "{error}");
        assert!(start.elapsed() < Duration::from_secs(10));
    }

    #[cfg(windows)]
    #[test]
    fn windows_programs_keep_their_plain_names() {
        for (cmd, expected) in [
            (r"C:\tools\GH.EXE pr list", "GH"),
            ("gh.exe pr list", "gh.pr.list"),
            ("npm.cmd audit", "npm.audit"),
            ("report.py", "report.py"),
        ] {
            let args: Vec<_> = cmd.split(' ').map(OsString::from).collect();
            assert_eq!(source(&args).key, expected);
        }
        assert!(
            platform::program("cmd".as_ref())
                .to_string_lossy()
                .contains(':')
        );
    }

    #[test]
    fn infer_safely() {
        for (cmd, expected) in [
            ("/opt/bin/gh pr list -R private", "gh.pr.list"),
            ("gh api /secret", "gh.api"),
            ("onewire pull --json", "onewire.pull"),
            ("curl https://private", "curl"),
            ("mytool unsafe_arg", "mytool"),
        ] {
            assert_eq!(
                source(
                    &cmd.split_whitespace()
                        .map(OsString::from)
                        .collect::<Vec<_>>()
                )
                .key,
                expected
            );
        }
    }
}
