//! `lyot doctor --hook`: start every hook that is set up, as its agent would, with a sample event.
use super::{ALL, Harness, Phase, card, env::Env, hooks, policy, profiles, sample};
use serde::Serialize;
use serde_json::Value;
use std::{
    fmt::Write as _,
    io::{Read, Write as _},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Settings of this shell that would lead the sample out of its empty home.
const VARIABLES: [&str; 15] = [
    "APPDATA",
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "GEMINI_CLI_HOME",
    "GROK_HOME",
    "LYOT_CACHE_HOURS",
    "LYOT_DISABLED",
    "LYOT_HOOK_MIN_TOKENS",
    "LYOT_ROUTES",
    "LYOT_WORKSPACE",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_CONTENT",
    "OPENCODE_CONFIG_DIR",
    "XDG_CONFIG_HOME",
];

/// Longer than any agent waits.
const LIMIT: Duration = Duration::from_secs(10);

#[derive(Debug, Serialize)]
struct Check {
    agent: &'static str,
    name: &'static str,
    path: String,
    command: String,
    phase: &'static str,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    latency_ms: Option<u64>,
    detail: String,
}

#[derive(Debug, Serialize)]
struct Report {
    ok: bool,
    /// A pass says that the handler works. It does not say that an agent ever called it.
    live_session_observed: bool,
    checks: Vec<Check>,
    warnings: Vec<String>,
}

/// A folder that goes away with this value.
struct Room(PathBuf);

impl Room {
    fn new() -> Result<Self, String> {
        let id = crate::store::run_id()?;
        let path = std::env::temp_dir().join(format!("lyot-doctor-{id}"));
        std::fs::create_dir(&path).map_err(|_| "Unable to create a temporary folder.")?;
        Ok(Self(path))
    }
}

impl Drop for Room {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Answer {
    out: String,
    took: Duration,
    /// What it says about a call that it left alone.
    why: String,
}

/// Read to the end beside everything else, so that no pipe fills up.
fn all(pipe: Option<impl Read + Send + 'static>) -> JoinHandle<Option<String>> {
    std::thread::spawn(move || {
        let mut out = String::new();
        pipe?.read_to_string(&mut out).ok()?;
        Some(out)
    })
}

/// Run a program with this input in an empty home, or say why it did not work.
fn run(words: &[String], input: &str, room: &Path) -> Result<Answer, String> {
    let (program, args) = words.split_first().ok_or("It is empty.")?;
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(room)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for name in VARIABLES {
        command.env_remove(name);
    }
    command
        .env("HOME", room)
        .env("USERPROFILE", room)
        .env("LYOT_HOME", room.join("lyot"))
        .env("LYOT_HOOK_DEBUG", "1");
    let start = Instant::now();
    let mut child = command.spawn().map_err(|_| "It does not start.")?;
    let (reader, said) = (all(child.stdout.take()), all(child.stderr.take()));
    let stdin = child.stdin.take();
    let input = input.to_owned();
    let writer = std::thread::spawn(move || stdin.map(|mut pipe| pipe.write_all(input.as_bytes())));
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < LIMIT => std::thread::sleep(Duration::from_millis(1)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("It took longer than 10 seconds.".into());
            }
        }
    };
    let took = start.elapsed();
    let _ = writer.join();
    let text = |thread: JoinHandle<Option<String>>| thread.join().ok().flatten();
    let out = text(reader).ok_or("Its answer is no text.")?;
    if !status.success() {
        return Err(format!(
            "It ended with {status}, which some agents take for a refusal."
        ));
    }
    let why = text(said).unwrap_or_default().trim().to_owned();
    Ok(Answer { out, took, why })
}

/// Every text in an answer.
fn texts(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => found.push(text.clone()),
        Value::Array(all) => all.iter().for_each(|v| texts(v, found)),
        Value::Object(all) => all.values().for_each(|v| texts(v, found)),
        _ => (),
    }
}

/// Send the sample, then nonsense, and look at both answers.
fn check(
    harness: &Harness,
    phase: Phase,
    command: &str,
    room: &Path,
) -> Result<(Duration, String), String> {
    let words = hooks::own(command).ok_or("It is no command of Lyot's.")?;
    // The shell has to read the command as Lyot meant it.
    let started = if cfg!(unix) {
        vec!["/bin/sh".to_owned(), "-c".to_owned(), command.to_owned()]
    } else {
        words.clone()
    };
    let original = sample::runs();
    // Somebody can have chosen a limit above that.
    let least = hooks::option(command, "--min-tokens")
        .and_then(|n| n.parse().ok())
        .unwrap_or(super::guard::MIN_TOKENS as usize);
    let count = crate::engine::tokens(&original, "o200k_base")?;
    let event = sample::event(harness.id, phase, &original);
    let Answer {
        out: answer,
        took,
        why,
    } = run(&started, &event.to_string(), room)?;
    let nothing = run(&started, "{\"hook_event_name\": oops", room)?;
    if !nothing.out.is_empty() {
        return Err("It answered an event that makes no sense.".into());
    }
    if phase == Phase::Post && least > count {
        return Ok((
            took,
            format!("leaves a sample of {count} tokens alone, below its limit of {least}"),
        ));
    }
    if phase == Phase::Pre && cfg!(windows) && answer.is_empty() {
        return Ok((took, "starts, and leaves commands alone on Windows".into()));
    }
    let answer: Value = serde_json::from_str(&answer)
        .map_err(|_| format!("It did not answer the sample event. {why}"))?;
    let mut found = Vec::new();
    texts(&answer, &mut found);
    if phase == Phase::Pre {
        let wrapped = found
            .iter()
            .any(|t| t.contains(" wrap") && t.ends_with(&format!(" -- {}", sample::COMMAND)));
        return if wrapped {
            Ok((took, "wraps a command".into()))
        } else {
            Err("It did not wrap the sample command.".into())
        };
    }
    let card = found
        .iter()
        .find_map(|t| Some(&t[t.find(card::FIRST)?..]))
        .ok_or("It did not shorten the sample.")?;
    let short = crate::engine::tokens(card, "o200k_base")?;
    let id = card
        .split_once("as run ")
        .and_then(|(_, rest)| rest.split_whitespace().next())
        .ok_or("Its card names no run.")?;
    let raw = [words[0].clone(), "raw".into(), id.to_owned()];
    let kept = run(&raw, "", room)?;
    if kept.out != original {
        return Err("The original did not come back.".into());
    }
    Ok((
        took,
        format!("{count} -> {short} tokens, and the original came back"),
    ))
}

/// The answer, and whether every hook works.
pub fn execute(env: &Env, machine: bool) -> Result<(String, bool), String> {
    let mut checks = Vec::new();
    let mut warnings = Vec::new();
    for harness in ALL.into_iter().filter(|h| h.automatic()) {
        let mut places = vec![
            (harness.place(env, false), false),
            (harness.place(env, true), true),
        ];
        places.extend(profiles(harness, env).into_iter().map(|path| (path, false)));
        let mut rewrites = false;
        for (path, project) in places {
            let shown = env.short(&path);
            let look = match harness.look(env, &path, project) {
                Ok(look) => look,
                Err(e) => {
                    warnings.push(format!("{}: {e}", harness.name));
                    continue;
                }
            };
            warnings.extend(
                look.problems
                    .iter()
                    .map(|p| format!("{}: {p} ({shown})", harness.name)),
            );
            if look.state == super::State::Edited {
                warnings.push(format!(
                    "{}: {shown} was edited, so updates leave it alone.",
                    harness.name
                ));
            }
            for command in look.commands {
                // A plugin has one command for both.
                let phases: &[Phase] = match (&harness.setup, harness.rules) {
                    (super::Setup::Plugin { .. }, Some(_)) => &[Phase::Pre, Phase::Post],
                    _ if command.contains(" pre") => &[Phase::Pre],
                    _ => &[Phase::Post],
                };
                for phase in phases {
                    let command = if phases.len() > 1 {
                        command.replace(" post", &format!(" {}", phase.name()))
                    } else {
                        command.clone()
                    };
                    rewrites |= *phase == Phase::Pre;
                    let room = Room::new()?;
                    let done = check(harness, *phase, &command, &room.0);
                    checks.push(Check {
                        agent: harness.id,
                        name: harness.name,
                        path: shown.clone(),
                        command,
                        phase: phase.name(),
                        ok: done.is_ok(),
                        latency_ms: done
                            .as_ref()
                            .ok()
                            .and_then(|(took, _)| u64::try_from(took.as_millis()).ok()),
                        detail: done.map_or_else(|e| e, |(_, detail)| detail),
                    });
                }
            }
        }
        let anything = |rules: fn(&Env, &[PathBuf]) -> policy::Rules| {
            policy::free(
                rules(env, std::slice::from_ref(&env.cwd)),
                "a program that no rule names",
            )
        };
        if rewrites && harness.rules.is_some_and(|rules| !anything(rules)) {
            warnings.push(format!(
                "{}: one of its permission rules has a pattern, or Lyot cannot read them, so shell commands stay as they are.",
                harness.name
            ));
        }
    }
    let ok = checks.iter().all(|c| c.ok);
    let report = Report {
        ok,
        live_session_observed: false,
        checks,
        warnings,
    };
    if machine {
        return Ok((
            serde_json::to_string(&report).map_err(|_| "Unable to serialize the result.")?,
            ok,
        ));
    }
    if report.checks.is_empty() {
        let mut out =
            "No hook is set up here, so there is nothing to test. Start with lyot init.".to_owned();
        for warning in &report.warnings {
            let _ = write!(out, "\n{warning}");
        }
        return Ok((out, ok));
    }
    let mut out = String::new();
    let width = report
        .checks
        .iter()
        .map(|c| c.name.len())
        .max()
        .unwrap_or(5);
    for c in &report.checks {
        let took = c
            .latency_ms
            .map_or_else(String::new, |ms| format!("{ms} ms"));
        let _ = writeln!(
            out,
            "{}  {:<width$}  {:<4}  {took:>7}  {}",
            if c.ok { "ok  " } else { "FAIL" },
            c.name,
            c.phase,
            c.detail
        );
        if !c.ok {
            let _ = writeln!(out, "      {}  in {}", c.command, c.path);
        }
    }
    for warning in &report.warnings {
        let _ = writeln!(out, "note  {warning}");
    }
    out.push_str(
        "This ran each hook on a sample. It does not show that an agent called one in a session.",
    );
    Ok((out, ok))
}
