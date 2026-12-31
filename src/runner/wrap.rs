//! `lyot wrap`: run a command as if Lyot was not there, and shorten its output only if that is
//! large, structured and kept.
//!
//! `lyot run` is for people who want a filter or an error. An agent did not ask for Lyot here, so
//! this never changes how the command ends, never touches its stderr, never runs it twice, and
//! prints the very same bytes whenever anything is not as it should be.
use super::{platform, reader};
use crate::{
    engine,
    harnesses::{
        guard::{Guard, Response, Seen, USUAL_CUT, source},
        spare,
    },
    store::KEPT_IN_HOOK,
};
use std::{
    env,
    ffi::OsString,
    io::{self, IsTerminal, Write},
    panic::{AssertUnwindSafe, catch_unwind},
    process::{Child, Command, ExitCode, ExitStatus, Stdio},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc::{Receiver, RecvTimeoutError},
    },
    time::{Duration, Instant},
};

/// By then it is clear whether the output has a structure. Until then it waits here.
const PEEK: usize = 64 * 1024;
const PEEK_FOR: Duration = Duration::from_millis(1000);
/// Longer than that nobody holds a complete answer back. The agent would give up first.
const HOLD_FOR: Duration = Duration::from_secs(30);
/// What the command left behind can keep the pipe open.
const AFTER_EXIT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Peek,
    /// It looks structured. Wait for all of it.
    Hold,
    /// It is none of Lyot's business. Pass it on as it comes.
    Pass,
}

/// The output on its way through.
struct Relay {
    held: Vec<u8>,
    mode: Mode,
    first: Option<Instant>,
}

impl Relay {
    /// Pass everything on from here.
    fn flush(&mut self) -> io::Result<()> {
        self.mode = Mode::Pass;
        let held = std::mem::take(&mut self.held);
        print(&held)
    }

    fn take(&mut self, chunk: &[u8]) -> io::Result<()> {
        if self.mode == Mode::Pass {
            return print(chunk);
        }
        self.first.get_or_insert_with(Instant::now);
        self.held.extend_from_slice(chunk);
        self.decide()
    }

    fn decide(&mut self) -> io::Result<()> {
        let since = self.first.map_or(Duration::ZERO, |first| first.elapsed());
        let done = match self.mode {
            Mode::Peek => {
                let start = self.held.trim_ascii_start().first();
                if matches!(start, Some(b'{' | b'[')) {
                    self.mode = Mode::Hold;
                } else if self.held.len() >= PEEK || since >= PEEK_FOR {
                    let text = String::from_utf8_lossy(&self.held);
                    if !engine::looks_structured_for_hook(&text) {
                        return self.flush();
                    }
                    self.mode = Mode::Hold;
                }
                self.held.len() > KEPT_IN_HOOK
            }
            Mode::Hold => self.held.len() > KEPT_IN_HOOK || since >= HOLD_FOR,
            Mode::Pass => false,
        };
        if done { self.flush() } else { Ok(()) }
    }
}

fn print(data: &[u8]) -> io::Result<()> {
    let mut out = io::stdout().lock();
    out.write_all(data)?;
    out.flush()
}

pub fn run(argv: &[OsString], guard: &Guard) -> ExitCode {
    let Some((program, args)) = argv.split_first() else {
        return ExitCode::from(2);
    };
    let mut command = Command::new(platform::program(program));
    command.args(args);
    let off = env::var_os("LYOT_DISABLED").is_some_and(|v| v == "1");
    // Programs print something else to a terminal. Nobody there needs a card.
    if off || io::stdout().is_terminal() {
        return platform::become_it(&mut command).unwrap_or_else(|e| unstarted(program, &e));
    }
    let Ok((give, chunks)) = reader() else {
        return platform::become_it(&mut command).unwrap_or_else(|e| unstarted(program, &e));
    };
    let asked = platform::notes();
    let mut child = match command.stdout(Stdio::piped()).spawn() {
        Ok(child) => child,
        Err(e) => return unstarted(program, &e),
    };
    if let Some(pipe) = child.stdout.take() {
        let _ = give.send(pipe);
    }
    drop(give);
    let mut relay = Relay {
        held: Vec::new(),
        mode: Mode::Peek,
        first: None,
    };
    // Whoever reads the output may stop, as `head` does. The command then finds out by itself.
    let open = follow(&mut relay, &mut child, chunks, &asked).is_ok();
    let status = child.wait();
    if open && !relay.held.is_empty() {
        let ended =
            status.as_ref().is_ok_and(ExitStatus::success) && asked.load(Ordering::SeqCst) == 0;
        let card = if ended && relay.mode != Mode::Pass {
            shortened(argv, &relay.held, guard)
        } else {
            None
        };
        let _ = print(card.as_deref().map_or(relay.held.as_slice(), str::as_bytes));
    }
    status.map_or(ExitCode::FAILURE, |status| {
        ExitCode::from(platform::code(status))
    })
}

/// Read the output to its end. An error means that nobody reads ours any more. This takes `chunks`
/// so that the pipe closes with it. Otherwise the command would wait for ever to print the rest.
#[expect(clippy::needless_pass_by_value)]
fn follow(
    relay: &mut Relay,
    child: &mut Child,
    chunks: Receiver<io::Result<Vec<u8>>>,
    asked: &AtomicUsize,
) -> io::Result<()> {
    let mut exited: Option<Instant> = None;
    let mut told = 0;
    loop {
        match chunks.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok(chunk)) => relay.take(&chunk)?,
            Ok(Err(_)) | Err(RecvTimeoutError::Disconnected) => return Ok(()),
            Err(RecvTimeoutError::Timeout) => {
                relay.decide()?;
                if exited.is_none() && matches!(child.try_wait(), Ok(Some(_))) {
                    exited = Some(Instant::now());
                }
                if exited.is_some_and(|at| at.elapsed() >= AFTER_EXIT) {
                    return Ok(());
                }
            }
        }
        let signal = asked.load(Ordering::SeqCst);
        if signal != told {
            told = signal;
            relay.flush()?;
            // A signal for the whole group reached the command already.
            std::thread::sleep(Duration::from_millis(20));
            if exited.is_none() && matches!(child.try_wait(), Ok(None)) {
                platform::pass_on(child, signal);
            }
        }
    }
}

/// The card for this output, or nothing if it has to stay as it is.
fn shortened(argv: &[OsString], held: &[u8], guard: &Guard) -> Option<String> {
    let text = std::str::from_utf8(held).ok()?;
    let program = argv.first()?.to_string_lossy();
    let source = source("", Some(&engine::shell(&program)));
    let response = Response {
        source: &source,
        text,
        seen: Seen::AtMost(USUAL_CUT),
        file: None,
        spare: Some(spare::keep),
    };
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));
    let card = catch_unwind(AssertUnwindSafe(|| guard.card(&response)));
    std::panic::set_hook(hook);
    card.ok()?.ok()
}

/// As a shell says it, with the codes that a shell uses.
fn unstarted(program: &OsString, error: &io::Error) -> ExitCode {
    let missing = error.kind() == io::ErrorKind::NotFound;
    let why = if missing {
        "command not found"
    } else {
        "cannot start this program"
    };
    let _ = writeln!(io::stderr(), "{}: {why}", program.to_string_lossy());
    ExitCode::from(if missing { 127 } else { 126 })
}
