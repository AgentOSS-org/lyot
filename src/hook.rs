//! `lyot hook`: shorten large structured results before an agent reads them.
//!
//! `src/harnesses` knows the agents. Here are the commands that set hooks up, and the entry that
//! the agents call. That entry never fails, whatever it gets: some agents take a failing hook for
//! a refusal, and would block the tool.
use crate::{
    engine::INPUT_LIMIT,
    harnesses::{
        self, ALL, Harness, Options, Phase, State,
        env::Env,
        event::Call,
        guard::{self, Guard, Pass},
        init::{self, names, program},
        quoted,
    },
    runner,
};
use clap::{Args, Subcommand};
use serde::Serialize;
use serde_json::{Value, json};
use std::{
    env,
    ffi::OsString,
    fmt::Write as _,
    io::{self, IsTerminal, Read, Write as _},
    ops::RangeInclusive,
    path::PathBuf,
    process::ExitCode,
    sync::mpsc::channel,
    time::Duration,
};

const TOKENS: RangeInclusive<i64> = 100..=1_000_000;

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Install the automatic large-payload hook. Without --agent, for Claude Code.
    #[command(
        after_help = "Adds a PostToolUse hook to ~/.claude/settings.json (or .claude/settings.local.json
with --project). Existing settings and other hooks are preserved, and the file
as it was stays next to it as settings.json.lyot.bak.
  lyot hook install
  lyot hook install --min-tokens 4000
  lyot hook install --agent codex,cursor
Set up every agent at once with lyot init."
    )]
    Install(Install),
    /// Remove Lyot's hooks. Other settings and hooks stay intact.
    Uninstall(Uninstall),
    /// Show whether Lyot's hooks are installed.
    Status(Place),
    /// List every agent that Lyot knows and what a hook can do there.
    Coverage,
    /// Handle one Claude Code PostToolUse event on stdin (invoked by Claude Code).
    #[command(hide = true)]
    Claude(Handler),
    /// Handle one event of an agent on stdin (invoked by the agent).
    #[command(hide = true)]
    Run {
        agent: String,
        phase: String,
        #[command(flatten)]
        options: Handler,
    },
}

#[derive(Debug, Args)]
pub struct Place {
    /// Use the settings of the current folder instead of your own.
    #[arg(long)]
    pub project: bool,
    /// Choose agents, separated by commas, or all.
    #[arg(long, value_delimiter = ',', value_name = "NAME", value_parser = names())]
    pub agent: Vec<String>,
}

#[derive(Debug, Args)]
pub struct Install {
    #[command(flatten)]
    pub place: Place,
    /// Intercept structured outputs at or above this token count (default: 2500).
    #[arg(long, default_value_t = guard::MIN_TOKENS, value_parser = clap::value_parser!(u32).range(TOKENS))]
    pub min_tokens: u32,
    /// Explicit path to the `lyot` executable to put in the settings.
    #[arg(long, value_name = "PATH")]
    pub bin: Option<PathBuf>,
    /// Show what would change without changing it.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct Uninstall {
    #[command(flatten)]
    pub place: Place,
    /// Show what would change without changing it.
    #[arg(long)]
    pub dry_run: bool,
}

#[derive(Debug, Args)]
pub struct Handler {
    /// Intercept structured outputs at or above this token count.
    #[arg(long, default_value_t = guard::MIN_TOKENS, value_parser = clap::value_parser!(u32).range(TOKENS))]
    pub min_tokens: u32,
}

/// What a hook in a file does, or would do.
#[derive(Debug, Default, Serialize)]
struct Hook {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    min_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cache_hours: Option<u32>,
}

impl Hook {
    fn new(state: State, commands: &[String]) -> Self {
        let Some(command) = commands.first().filter(|_| state != State::Absent) else {
            return Self {
                state: State::Absent.name(),
                ..Self::default()
            };
        };
        let number = |name, usual| {
            let value = harnesses::hooks::option(command, name).and_then(|v| v.parse().ok());
            Some(value.unwrap_or(usual))
        };
        Self {
            state: state.name(),
            min_tokens: number("--min-tokens", guard::MIN_TOKENS),
            cache_hours: number("--cache-hours", guard::CACHE_HOURS),
            command: Some(command.clone()),
        }
    }
}

#[derive(Debug, Serialize)]
struct Report {
    agent: &'static str,
    path: String,
    /// What is in the file now. After a dry run that is what was there before it.
    #[serde(flatten)]
    now: Hook,
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    dry_run: Option<bool>,
    /// What a dry run would leave in the file.
    #[serde(skip_serializing_if = "Option::is_none")]
    planned: Option<Hook>,
    preserved_hooks: usize,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    problems: Vec<String>,
}

fn machine_text(value: &impl Serialize) -> Result<String, String> {
    serde_json::to_string(value).map_err(|_| "Unable to serialize status.".into())
}

fn chosen(place: &Place) -> Vec<&'static Harness> {
    let picked = |h: &&'static Harness| {
        if place.agent.is_empty() {
            h.id == "claude"
        } else {
            place
                .agent
                .iter()
                .any(|a| a == h.id || a == "all" && h.automatic())
        }
    };
    ALL.into_iter().filter(picked).collect()
}

pub fn execute(
    action: &Command,
    cache_hours: Option<u32>,
    machine: bool,
) -> Result<String, String> {
    match action {
        Command::Install(args) => {
            let options = Options {
                min_tokens: args.min_tokens,
                cache_hours: cache_hours.unwrap_or(guard::CACHE_HOURS),
                bin: program(
                    args.bin.as_deref(),
                    args.place.project && !args.place.agent.is_empty(),
                )?,
            };
            each(&args.place, machine, |h, env| {
                install(h, env, args, &options, machine)
            })
        }
        Command::Uninstall(args) => each(&args.place, machine, |h, env| {
            uninstall(h, env, args, machine)
        }),
        Command::Status(place) => status(place, machine),
        Command::Coverage => coverage(machine),
        // `intercept` answered these already.
        Command::Claude(_) | Command::Run { .. } => Ok(String::new()),
    }
}

/// One agent answers as before. For several there is a list.
fn each(
    place: &Place,
    machine: bool,
    change: impl Fn(&'static Harness, &Env) -> Result<String, String>,
) -> Result<String, String> {
    let env = Env::real()?;
    let mut done = Vec::new();
    for harness in chosen(place) {
        match change(harness, &env) {
            Ok(text) => done.push(text),
            Err(e) if done.is_empty() => return Err(e),
            Err(e) => return Err(format!("{e} The agents before {} are done.", harness.name)),
        }
    }
    if !machine {
        Ok(done.join("\n\n"))
    } else if place.agent.len() > 1 || place.agent.iter().any(|a| a == "all") {
        Ok(format!("{{\"agents\":[{}]}}", done.join(",")))
    } else {
        Ok(done.concat())
    }
}

/// Check whether Lyot's user-level Claude Code hook is currently installed.
pub fn is_installed() -> Result<bool, String> {
    let env = Env::real()?;
    let harness = harnesses::by_id("claude").ok_or("Unknown agent.")?;
    let look = harness.look(&env, &harness.place(&env, false), false)?;
    Ok(look.state != State::Absent)
}

/// Install or uninstall the user-level Claude Code hook.
pub fn set_enabled(enable: bool) -> Result<bool, String> {
    let env = Env::real()?;
    let harness = harnesses::by_id("claude").ok_or("Unknown agent.")?;
    let path = harness.place(&env, false);
    if enable {
        harness.install(&env, &path, false, &Options::usual(), false)?;
    } else {
        harness.uninstall(&env, &path, false, false)?;
    }
    Ok(enable)
}

fn install(
    harness: &'static Harness,
    env: &Env,
    args: &Install,
    options: &Options,
    machine: bool,
) -> Result<String, String> {
    let (path, project) = (harness.place(env, args.place.project), args.place.project);
    let done = harness.install(env, &path, project, options, args.dry_run)?;
    let after = Hook::new(State::Installed, &done.commands);
    let (now, planned) = if args.dry_run {
        (
            Hook::new(done.before.state, &done.before.commands),
            Some(after),
        )
    } else {
        (after, None)
    };
    let report = Report {
        agent: harness.id,
        path: path.display().to_string(),
        now,
        action: Some(done.action),
        dry_run: args.dry_run.then_some(true),
        planned,
        preserved_hooks: done.before.others,
        problems: Vec::new(),
    };
    if machine {
        return machine_text(&report);
    }
    let kept = match report.preserved_hooks {
        0 => String::new(),
        1 => "\nKept 1 other hook in that file.".into(),
        n => format!("\nKept {n} other hooks in that file."),
    };
    if args.dry_run {
        return Ok(format!(
            "Dry run. Nothing changed. {} hook now: {}, in {}\nAction: {}.{kept}",
            harness.name,
            report.now.state,
            report.path,
            done.action.replace('_', " "),
        ));
    }
    let remove = match (harness.id, project) {
        ("claude", false) => "lyot hook uninstall".to_owned(),
        ("claude", true) => "lyot hook uninstall --project".to_owned(),
        (id, false) => format!("lyot hook uninstall --agent {id}"),
        (id, true) => format!("lyot hook uninstall --project --agent {id}"),
    };
    let event = if harness.id == "claude" {
        " PostToolUse"
    } else {
        ""
    };
    Ok(format!(
        "{}{event} hook {} in {}\nIntercepts structured tool output (JSON, JSONL, YAML, XML, TOML, CSV) >= {} tokens (cached locally for {}h).{kept}\n{} Remove with: {remove}",
        harness.name,
        done.action,
        report.path,
        options.min_tokens,
        options.cache_hours,
        harness.next
    ))
}

fn uninstall(
    harness: &'static Harness,
    env: &Env,
    args: &Uninstall,
    machine: bool,
) -> Result<String, String> {
    let path = harness.place(env, args.place.project);
    let done = harness.uninstall(env, &path, args.place.project, args.dry_run)?;
    let absent = || Hook::new(State::Absent, &[]);
    let (now, planned) = if args.dry_run {
        (
            Hook::new(done.before.state, &done.before.commands),
            Some(absent()),
        )
    } else {
        (absent(), None)
    };
    let had = done.before.state != State::Absent;
    let report = Report {
        agent: harness.id,
        path: path.display().to_string(),
        now,
        action: Some(done.action),
        dry_run: args.dry_run.then_some(true),
        planned,
        preserved_hooks: done.before.others,
        problems: Vec::new(),
    };
    if machine {
        machine_text(&report)
    } else if had {
        let action = done.action.replace('_', " ");
        Ok(format!(
            "{} hook {action} from {}.",
            harness.name, report.path
        ))
    } else {
        Ok(format!("No Lyot hook found in {}.", report.path))
    }
}

/// The first agent's fields are at the top, as they were when there was only one.
fn status(place: &Place, machine: bool) -> Result<String, String> {
    let env = Env::real()?;
    let main = chosen(place)
        .first()
        .copied()
        .filter(|_| place.agent.len() == 1 && place.agent[0] != "all");
    let main = main
        .or_else(|| harnesses::by_id("claude"))
        .ok_or("Unknown agent.")?;
    let path = main.place(&env, place.project);
    let look = main.look(&env, &path, place.project);
    let look = if main.automatic() {
        look?
    } else {
        look.unwrap_or_else(|_| nothing())
    };
    let picked = |h: &&'static Harness| {
        place.agent.is_empty() || place.agent.iter().any(|a| a == h.id || a == "all")
    };
    let rows: Vec<init::Row> = ALL
        .into_iter()
        .filter(picked)
        .map(|h| init::row(h, &env, &h.place(&env, place.project), place.project))
        .collect();
    let report = Report {
        agent: main.id,
        path: path.display().to_string(),
        now: Hook::new(look.state, &look.commands),
        action: None,
        dry_run: None,
        planned: None,
        preserved_hooks: look.others,
        problems: look.problems,
    };
    let profiles: Vec<Value> = harnesses::profiles(main, &env)
        .into_iter()
        .filter(|_| !place.project)
        .map(|path| {
            let state = main
                .look(&env, &path, false)
                .map_or("blocked", |look| look.state.name());
            json!({"path": path.display().to_string(), "state": state})
        })
        .collect();
    if machine {
        let mut out = json!(report);
        out["other_profiles"] = json!(profiles);
        out["harnesses"] = json!(rows);
        return Ok(out.to_string());
    }
    let mut out = match &report.now.command {
        Some(command) => format!(
            "{} hook: {} ({})\n  command: {command}\n  threshold: {} tokens, cache: {}h",
            main.name,
            report.now.state,
            report.path,
            report.now.min_tokens.unwrap_or(guard::MIN_TOKENS),
            report.now.cache_hours.unwrap_or(guard::CACHE_HOURS)
        ),
        None => format!(
            "{} hook: absent ({})\nInstall with: lyot hook install{}",
            main.name,
            report.path,
            if place.project { " --project" } else { "" }
        ),
    };
    for problem in &report.problems {
        let _ = write!(out, "\n  problem: {problem}");
    }
    for profile in &profiles {
        let _ = write!(
            out,
            "\n  other profile: {} ({})",
            profile["path"].as_str().unwrap_or_default(),
            profile["state"].as_str().unwrap_or_default()
        );
    }
    let others: Vec<&init::Row> = rows
        .iter()
        .filter(|row| row.agent != main.id && row.here())
        .collect();
    if !others.is_empty() {
        out.push_str("\nOther agents here:");
        for row in others {
            let _ = write!(out, "\n  {}: {}, {}", row.name, row.state, row.mode);
        }
        out.push_str("\nDetails: lyot init --status");
    }
    Ok(out)
}

fn nothing() -> harnesses::Look {
    harnesses::Look {
        state: State::Absent,
        commands: Vec::new(),
        others: 0,
        problems: Vec::new(),
    }
}

fn coverage(machine: bool) -> Result<String, String> {
    let all = harnesses::coverage(&Env::real()?);
    if machine {
        return machine_text(&json!({"harnesses": all}));
    }
    let names = all.iter().map(|c| c.name.len()).max().unwrap_or(5);
    let modes = all.iter().map(|c| c.mode.len()).max().unwrap_or(4);
    let mut out = format!("{:<names$}  {:<modes$}  --agent", "AGENT", "MODE");
    for c in &all {
        let _ = write!(out, "\n{:<names$}  {:<modes$}  {}", c.name, c.mode, c.agent);
    }
    out.push_str("\n\nReplace-After changes the result of a tool. Rewrite-Before puts lyot wrap in front\nof a command that reads. Limits and evidence: lyot hook coverage --json");
    Ok(out)
}

/// Options that take a value, so that the value is not read as a command.
const VALUES: [&str; 18] = [
    "--workspace",
    "--cache-hours",
    "--min-tokens",
    "--source",
    "--format",
    "--input",
    "--tokenizer",
    "--max-tokens",
    "--rules",
    "--keep",
    "--include",
    "--rows",
    "--where",
    "--exclude",
    "--retain",
    "--sort",
    "--limit",
    "--save",
];

/// The command line as far as a hook needs it. What it does not know, it skips.
#[derive(Default)]
struct Line {
    words: Vec<String>,
    workspace: Option<String>,
    cache_hours: Option<String>,
    min_tokens: Option<String>,
    /// Where the program begins that `lyot wrap` starts.
    program: Option<usize>,
}

impl Line {
    fn read(argv: &[OsString]) -> Option<Self> {
        let mut line = Self::default();
        let mut at = 1;
        while let Some(word) = argv.get(at) {
            let word = word.to_string_lossy();
            let wraps = line.words.first().is_some_and(|w| w == "wrap");
            at += 1;
            if word == "--" {
                line.program = Some(at);
                break;
            }
            if matches!(word.as_ref(), "--help" | "-h" | "--version" | "-V") {
                return None;
            }
            if !word.starts_with('-') || word == "-" {
                if wraps {
                    line.program = Some(at - 1);
                    break;
                }
                line.words.push(word.into_owned());
                continue;
            }
            let (name, value) = match word.split_once('=') {
                Some((name, value)) => (name.to_owned(), Some(value.to_owned())),
                None if VALUES.contains(&word.as_ref()) => {
                    at += 1;
                    (
                        word.into_owned(),
                        argv.get(at - 1).map(|v| v.to_string_lossy().into_owned()),
                    )
                }
                None => continue,
            };
            match name.as_str() {
                "--workspace" => line.workspace = value,
                "--cache-hours" => line.cache_hours = value,
                "--min-tokens" => line.min_tokens = value,
                _ => (),
            }
        }
        Some(line)
    }

    /// The options, or the usual one in place of any that makes no sense.
    fn guard(&self) -> Guard {
        let pick = |name: &str, given: &Option<String>, fits: RangeInclusive<u32>, usual: u32| {
            let read = |text: &String| text.trim().parse().ok().filter(|n| fits.contains(n));
            let set = env::var(name).ok().as_ref().and_then(read);
            set.or_else(|| given.as_ref().and_then(read))
                .unwrap_or(usual)
        };
        let least = pick(
            "LYOT_HOOK_MIN_TOKENS",
            &self.min_tokens,
            100..=1_000_000,
            guard::MIN_TOKENS,
        );
        Guard {
            min_tokens: least as usize,
            hours: pick(
                "LYOT_CACHE_HOURS",
                &self.cache_hours,
                0..=720,
                guard::CACHE_HOURS,
            ),
            // One that makes no sense fails later, when nothing depends on it.
            workspace: lyot::compat::workspace(self.workspace.clone()).unwrap_or_default(),
            named: self.workspace.is_some(),
        }
    }

    /// `lyot wrap` with the options that this hook has.
    fn wrapper(&self) -> String {
        let mut out = format!("{} wrap", quoted(&Options::usual().bin));
        for (name, value) in [
            ("--min-tokens", &self.min_tokens),
            ("--cache-hours", &self.cache_hours),
        ] {
            if let Some(value) = value
                .as_ref()
                .filter(|v| v.bytes().all(|b| b.is_ascii_digit()))
            {
                let _ = write!(out, " {name} {value}");
            }
        }
        if let Some(name) = self
            .workspace
            .as_deref()
            .filter(|name| crate::valid_name(name))
        {
            let _ = write!(out, " --workspace {name}");
        }
        out
    }
}

/// Answer an agent, or start the program for `lyot wrap`. This comes before anything else looks at
/// the command line, because an error there would end with 2, and that blocks a tool call in Codex,
/// Gemini CLI and Goose. Nothing if this is another command.
pub fn intercept(argv: &[OsString]) -> Option<ExitCode> {
    let line = Line::read(argv)?;
    let word = |at: usize| line.words.get(at).map(String::as_str);
    match (word(0), word(1)) {
        (Some("wrap"), _) => {
            let program = argv.get(line.program?..).filter(|argv| !argv.is_empty())?;
            Some(runner::wrap(program, &line.guard()))
        }
        (Some("hook"), Some("claude")) => Some(respond(line, "claude".into(), Some(Phase::Post))),
        (Some("hook"), Some("run")) => {
            let phase = match word(3) {
                Some("pre") => Some(Phase::Pre),
                Some("post") => Some(Phase::Post),
                _ => None,
            };
            let id = word(2).unwrap_or_default().to_owned();
            Some(respond(line, id, phase))
        }
        _ => None,
    }
}

/// How long Lyot takes at most, which is always less than the agent waits.
const fn patience(id: &str, phase: Option<Phase>) -> Duration {
    Duration::from_millis(match (id.as_bytes(), phase) {
        (_, Some(Phase::Pre)) => 1300,
        (b"cline", _) => 1800,
        (b"opencode" | b"amp", _) => 5500,
        _ => 8000,
    })
}

/// Answer one event on stdin. An answer that is late, or no answer at all, leaves the call as it is.
fn respond(line: Line, id: String, phase: Option<Phase>) -> ExitCode {
    let debug = env::var_os("LYOT_HOOK_DEBUG").is_some_and(|v| v == "1");
    if !debug {
        // The agent could show a panic to somebody who can do nothing about it.
        std::panic::set_hook(Box::new(|_| {}));
    }
    let limit = patience(&id, phase);
    let (send, answer) = channel();
    let work = std::thread::Builder::new()
        // Deeply nested data is somebody else's choice.
        .stack_size(32 * 1024 * 1024)
        .spawn(move || send.send(answered(&line, &id, phase)));
    let answer = match work {
        Ok(_) => answer
            .recv_timeout(limit)
            .unwrap_or(Err("Lyot failed or took too long.")),
        Err(_) => Err("Unable to start."),
    };
    match answer {
        Ok(text) => {
            let mut out = io::stdout().lock();
            let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
        }
        Err(why) if debug => {
            let _ = writeln!(io::stderr(), "Lyot left this call as it is. {why}");
        }
        Err(_) => (),
    }
    ExitCode::SUCCESS
}

fn answered(line: &Line, id: &str, phase: Option<Phase>) -> Result<String, Pass> {
    if env::var_os("LYOT_DISABLED").is_some_and(|v| v == "1") {
        return Err("LYOT_DISABLED is set.");
    }
    let harness = harnesses::by_id(id).ok_or("Lyot does not know this agent.")?;
    let phase = phase.ok_or("The command needs pre or post.")?;
    let stdin = io::stdin();
    if stdin.is_terminal() {
        return Err("The event comes on stdin.");
    }
    let mut data = Vec::new();
    // An event holds the result once more as a JSON string, which can be longer.
    let most = 2 * INPUT_LIMIT as u64;
    stdin
        .lock()
        .take(most + 1)
        .read_to_end(&mut data)
        .map_err(|_| "Unable to read the event.")?;
    let event: Value = serde_json::from_slice(&data).map_err(|_| "The event is no JSON.")?;
    let env = Env::real().map_err(|_| "There is no home folder.")?;
    let call = Call {
        harness,
        phase,
        event: &event,
        env: &env,
        guard: &line.guard(),
        wrapper: &line.wrapper(),
    };
    Ok((harness.answer)(&call)?.to_string())
}
