//! `lyot init`: find the agents on this computer, say what Lyot can do for each, and set them up.
use super::{ALL, Harness, Options, State, env::Env, guard, profiles};
use crate::skill_install as skill;
use clap::{
    Args,
    builder::{PossibleValue, PossibleValuesParser},
};
use serde::Serialize;
use std::{
    fmt::Write as _,
    io::{self, BufRead, IsTerminal, Write as _},
    path::{Path, PathBuf},
};

/// Names of agents, with those that people type from habit.
pub fn names() -> PossibleValuesParser {
    let other = |id| -> &'static [&'static str] {
        match id {
            "claude" => &["claude-code"],
            "copilot" => &["github-copilot", "vscode"],
            "antigravity" => &["agy"],
            "gemini" => &["gemini-cli"],
            "cline-ide" => &["cline-vscode", "cline-jetbrains"],
            "windsurf" => &["cascade"],
            _ => &[],
        }
    };
    let known = ALL.map(|h| PossibleValue::new(h.id).aliases(other(h.id)));
    PossibleValuesParser::new(known.into_iter().chain([PossibleValue::new("all")]))
}

#[derive(Debug, Default, Args)]
pub struct Init {
    /// Set up your own settings, for every project. This is the default.
    #[arg(short, long)]
    pub global: bool,
    /// Set up the current project instead.
    #[arg(long, conflicts_with = "global")]
    pub project: bool,
    /// Choose agents, separated by commas, or all.
    #[arg(long, value_delimiter = ',', value_name = "NAME", value_parser = names())]
    pub agent: Vec<String>,
    /// Every agent that is on this computer, without a question. With --agent, only those.
    #[arg(long, visible_alias = "yes", short_alias = 'y')]
    pub all: bool,
    /// Show what is set up. Changes nothing.
    #[arg(long, conflicts_with_all = ["remove", "dry_run"])]
    pub status: bool,
    /// Take Lyot out again. Hooks of others stay.
    #[arg(long)]
    pub remove: bool,
    /// Show what would change without changing it.
    #[arg(long)]
    pub dry_run: bool,
    /// Also change other Claude Code profiles, such as ~/.claude-work.
    #[arg(long, conflicts_with = "project")]
    pub all_profiles: bool,
    /// Shorten structured results from this many tokens on (default: 2500).
    #[arg(long, value_parser = clap::value_parser!(u32).range(100..=1_000_000))]
    pub min_tokens: Option<u32>,
    /// The lyot program that the hooks start.
    #[arg(long, value_name = "PATH")]
    pub bin: Option<PathBuf>,
}

impl Init {
    /// Whether somebody typed only `lyot init`, which older versions read as a saved filter.
    pub fn bare(&self) -> bool {
        !(self.global
            || self.project
            || self.all
            || self.status
            || self.remove
            || self.dry_run
            || self.all_profiles
            || self.min_tokens.is_some()
            || self.bin.is_some())
            && self.agent.is_empty()
    }

    fn everyone(&self) -> bool {
        // With names, --yes only means not to ask. It must never reach the agents nobody named.
        (self.all && self.agent.is_empty()) || self.agent.iter().any(|a| a == "all")
    }
}

/// The program for the hooks. Its name has to be lyot, or a later command could not tell the hook
/// from those of others.
pub fn program(bin: Option<&Path>, project: bool) -> Result<PathBuf, String> {
    let bin = match bin {
        Some(bin) => bin.to_owned(),
        // A file in a project goes to other computers, where Lyot is somewhere else.
        None if project => return Ok("lyot".into()),
        None => return Ok(Options::usual().bin),
    };
    let current = std::env::current_exe().is_ok_and(|exe| exe == bin);
    if current
        || bin
            .file_stem()
            .is_some_and(|name| name.eq_ignore_ascii_case("lyot"))
    {
        Ok(bin)
    } else {
        Err(
            "Name a program called lyot with --bin. Otherwise Lyot could not find its hook again."
                .into(),
        )
    }
}

#[derive(Debug, Serialize)]
pub struct Planned {
    pub state: &'static str,
    pub commands: Vec<String>,
}

/// The skill, or the rules of an agent that has nothing else.
#[derive(Debug, Serialize)]
pub struct Skill {
    pub path: String,
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<&'static str>,
}

#[derive(Debug, Serialize)]
pub struct Row {
    pub agent: &'static str,
    pub name: &'static str,
    /// What shows that it is here.
    pub detected: Option<String>,
    pub automatic: bool,
    pub mode: String,
    pub path: String,
    /// What is there now. After a change, what is there after it.
    pub state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub action: Option<&'static str>,
    /// What a dry run would leave behind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub planned: Option<Planned>,
    pub commands: Vec<String>,
    pub preserved_hooks: usize,
    pub problems: Vec<String>,
    pub skill: Skill,
    pub limits: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Row {
    pub fn here(&self) -> bool {
        self.detected.is_some() || self.state != "absent"
    }
}

/// What is set up for one agent, in one place.
pub fn row(harness: &'static Harness, env: &Env, path: &Path, project: bool) -> Row {
    let skill_path = (harness.skill)(env, project);
    let look = skill::look(&skill_path, project.then_some(&env.cwd));
    let mut problems = Vec::new();
    let (state, commands, others) = if harness.automatic() {
        match harness.look(env, path, project) {
            Ok(look) => {
                problems = look.problems;
                (look.state.name(), look.commands, look.others)
            }
            Err(e) => {
                problems.push(e);
                ("blocked", Vec::new(), 0)
            }
        }
    } else {
        // The skill is all there is.
        (look, Vec::new(), 0)
    };
    Row {
        agent: harness.id,
        name: harness.name,
        detected: harness.detected(env),
        automatic: harness.automatic(),
        mode: harness.mode(),
        path: env.short(path),
        state,
        action: None,
        planned: None,
        commands,
        preserved_hooks: others,
        problems,
        skill: Skill {
            path: env.short(&skill_path),
            state: look,
            action: None,
        },
        limits: harness.limits,
        next: None,
        error: None,
    }
}

fn places(harness: &'static Harness, env: &Env, args: &Init) -> Vec<PathBuf> {
    let mut all = vec![harness.place(env, args.project)];
    if args.all_profiles && !args.project {
        all.extend(profiles(harness, env));
    }
    all
}

/// Whether an agent that stays reads the skill in this place too. For one without hooks nothing else
/// tells that somebody chose Lyot, so it is enough that it is here.
fn still_read(harness: &Harness, env: &Env, project: bool, leaving: &[&'static Harness]) -> bool {
    let path = (harness.skill)(env, project);
    ALL.iter().any(|other| {
        (other.skill)(env, project) == path
            && !leaving.iter().any(|l| l.id == other.id)
            && if other.automatic() {
                other
                    .look(env, &other.place(env, project), project)
                    .map_or(true, |look| look.state != State::Absent)
            } else {
                other.detected(env).is_some()
            }
    })
}

/// Same user-scoped registration as lyot init --agent ID, without prompts or stdout.
pub fn connect(harness: &'static Harness, env: &Env, options: &Options) -> Row {
    change(
        harness,
        env,
        &harness.place(env, false),
        &Init::default(),
        options,
        &[harness],
    )
}

fn change(
    harness: &'static Harness,
    env: &Env,
    path: &Path,
    args: &Init,
    options: &Options,
    chosen: &[&'static Harness],
) -> Row {
    let (project, dry) = (args.project, args.dry_run);
    let before = row(harness, env, path, project);
    let done = if !harness.automatic() {
        Ok(None)
    } else if args.remove {
        harness.uninstall(env, path, project, dry).map(Some)
    } else {
        harness.install(env, path, project, options, dry).map(Some)
    };
    let done = match done {
        Ok(done) => done,
        Err(e) => {
            return Row {
                error: Some(e),
                ..before
            };
        }
    };
    let skill_path = (harness.skill)(env, project);
    let base = project.then_some(env.cwd.as_path());
    let skill_action = if !args.remove {
        skill::put(&skill_path, base, dry)
    } else if still_read(harness, env, project, chosen) {
        Ok("kept")
    } else {
        skill::take(&skill_path, base, dry)
    };
    let mut after = if dry {
        before
    } else {
        row(harness, env, path, project)
    };
    match skill_action {
        Ok(action) => {
            after.skill.action = Some(action);
            if !harness.automatic() {
                after.action = Some(action);
            }
        }
        Err(e) => after.error = Some(e),
    }
    if let Some(done) = done {
        after.action = Some(done.action);
        if dry {
            let state = if args.remove {
                State::Absent
            } else {
                State::Installed
            };
            after.planned = Some(Planned {
                state: state.name(),
                commands: done.commands,
            });
        }
    }
    if !args.remove && !dry && !matches!(after.action, Some("kept")) {
        after.next = Some(harness.next);
    }
    after
}

/// The answer, and whether all of it went well.
pub fn execute(
    args: &Init,
    env: &Env,
    cache_hours: Option<u32>,
    machine: bool,
) -> Result<(String, bool), String> {
    let options = Options {
        min_tokens: args.min_tokens.unwrap_or(guard::MIN_TOKENS),
        cache_hours: cache_hours.unwrap_or(guard::CACHE_HOURS),
        bin: program(args.bin.as_deref(), args.project)?,
    };
    let named: Vec<&'static Harness> = ALL
        .into_iter()
        .filter(|h| args.agent.iter().any(|a| a == h.id))
        .collect();
    let everyone = args.everyone() || named.is_empty();
    let rows = || -> Vec<(&'static Harness, PathBuf, Row)> {
        let some = ALL
            .into_iter()
            .filter(|h| everyone || named.iter().any(|n| n.id == h.id));
        some.flat_map(|h| places(h, env, args).into_iter().map(move |path| (h, path)))
            .map(|(h, path)| {
                let row = row(h, env, &path, args.project);
                (h, path, row)
            })
            .collect()
    };
    let all = rows();
    if args.status {
        return report(
            "status",
            args,
            env,
            &all.into_iter().map(|(_, _, row)| row).collect::<Vec<_>>(),
            machine,
        );
    }
    let mut chosen: Vec<(&'static Harness, PathBuf)> = all
        .iter()
        .filter(|(_, _, row)| {
            let there = row.state != "absent" || row.skill.state != "absent";
            !everyone
                || if args.remove {
                    there
                } else {
                    row.detected.is_some()
                }
        })
        .map(|(h, path, _)| (*h, path.clone()))
        .collect();
    let decided = args.everyone() || !named.is_empty() || args.remove || args.dry_run;
    if !decided {
        let shown: Vec<Row> = all.into_iter().map(|(_, _, row)| row).collect();
        if machine || !io::stdin().is_terminal() || !io::stdout().is_terminal() {
            let (text, _) = report("status", args, env, &shown, machine)?;
            return Ok(if machine {
                (text, true)
            } else {
                (
                    format!(
                        "{text}\nNothing changed. Set them all up with lyot init --all, or choose with --agent."
                    ),
                    true,
                )
            });
        }
        let picked = ask(&shown, &chosen)?;
        if picked.is_empty() {
            return Ok(("Nothing changed.".into(), true));
        }
        chosen = picked;
    }
    let agents: Vec<&'static Harness> = chosen.iter().map(|(h, _)| *h).collect();
    let done: Vec<Row> = chosen
        .iter()
        .map(|(h, path)| change(h, env, path, args, &options, &agents))
        .collect();
    report(
        if args.remove { "remove" } else { "install" },
        args,
        env,
        &done,
        machine,
    )
}

/// Show what is here and ask what to set up.
fn ask(
    rows: &[Row],
    all: &[(&'static Harness, PathBuf)],
) -> Result<Vec<(&'static Harness, PathBuf)>, String> {
    if all.is_empty() {
        return Ok(Vec::new());
    }
    let here: Vec<&Row> = rows.iter().filter(|row| row.detected.is_some()).collect();
    let mut out = io::stdout().lock();
    let _ = writeln!(out, "Found on this computer\n\n{}", table(&here, true));
    let _ = write!(
        out,
        "\nEnter sets up all of them. Type numbers for some, as in 1,3, or q to leave: "
    );
    let _ = out.flush();
    let mut line = String::new();
    let read = io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|_| "Unable to read your answer.")?;
    let line = line.trim();
    // The end of the input is no answer.
    if read == 0 || line.eq_ignore_ascii_case("q") || line.eq_ignore_ascii_case("n") {
        return Ok(Vec::new());
    }
    if line.is_empty() || line.eq_ignore_ascii_case("y") || line.eq_ignore_ascii_case("all") {
        return Ok(all.to_vec());
    }
    line.split([',', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let at = word.parse::<usize>().ok().and_then(|n| n.checked_sub(1));
            at.and_then(|at| all.get(at).cloned())
                .ok_or_else(|| format!("Type numbers from 1 to {}. Nothing changed.", all.len()))
        })
        .collect()
}

fn table(rows: &[&Row], numbered: bool) -> String {
    let width = |get: fn(&Row) -> usize, least: usize| {
        rows.iter().map(|r| get(r)).max().unwrap_or(0).max(least)
    };
    let (names, modes) = (width(|r| r.name.len(), 5), width(|r| r.mode.len(), 4));
    let mut out = String::new();
    let lead = if numbered { "    " } else { "" };
    let _ = write!(
        out,
        "{lead}{:<names$}  {:<modes$}  {:<13}  {:<11}  FILE",
        "AGENT", "MODE", "STATE", "OTHER HOOKS"
    );
    for (n, row) in rows.iter().enumerate() {
        let number = if numbered {
            format!("{:>2}  ", n + 1)
        } else {
            String::new()
        };
        let state = row.action.unwrap_or(row.state).replace('_', " ");
        let state = if row.error.is_some() {
            "failed".into()
        } else {
            state
        };
        let others = match row.preserved_hooks {
            0 => "none".to_owned(),
            n => format!("{n} kept"),
        };
        let others = if row.automatic { others } else { "-".into() };
        let _ = write!(
            out,
            "\n{number}{:<names$}  {:<modes$}  {state:<13}  {others:<11}  {}",
            row.name, row.mode, row.path
        );
    }
    out
}

fn report(
    command: &str,
    args: &Init,
    env: &Env,
    rows: &[Row],
    machine: bool,
) -> Result<(String, bool), String> {
    let ok = rows.iter().all(|row| row.error.is_none());
    if machine {
        let scope = if args.project { "project" } else { "user" };
        let out = serde_json::json!({"command": command, "scope": scope, "dry_run": args.dry_run, "ok": ok, "agents": rows});
        return Ok((out.to_string(), ok));
    }
    let shown: Vec<&Row> = rows
        .iter()
        .filter(|row| command != "status" || !args.agent.is_empty() || row.here())
        .collect();
    if shown.is_empty() {
        let none = if args.remove {
            "Lyot is not set up for any agent here."
        } else {
            "No coding agent that Lyot knows is here. Name one with lyot init --agent NAME."
        };
        return Ok((none.into(), ok));
    }
    let mut out = table(&shown, false);
    out.push('\n');
    for row in &shown {
        for problem in &row.problems {
            let _ = write!(out, "\n{}: {problem}", row.name);
        }
        if let Some(error) = &row.error {
            let _ = write!(out, "\n{}: {error}", row.name);
        }
        if let Some(next) = row.next {
            let _ = write!(out, "\n{}: {next}", row.name);
        }
    }
    let skills: Vec<_> = shown
        .iter()
        .filter(|r| r.automatic && matches!(r.skill.action, Some("installed" | "updated")))
        .collect();
    if !skills.is_empty() {
        let mut paths: Vec<&str> = skills.iter().map(|r| r.skill.path.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        let _ = write!(
            out,
            "\nThe skill that explains Lyot is in {}.",
            paths.join(", ")
        );
    }
    if command == "status" {
        let away: Vec<&str> = rows.iter().filter(|r| !r.here()).map(|r| r.name).collect();
        if !away.is_empty() && args.agent.is_empty() {
            let _ = write!(out, "\nNot found here: {}.", away.join(", "));
        }
        let mut others: Vec<String> = Vec::new();
        if !args.project && !args.all_profiles {
            others.extend(
                ALL.iter()
                    .flat_map(|h| profiles(h, env))
                    .map(|p| env.short(&p)),
            );
        }
        if !others.is_empty() {
            let _ = write!(
                out,
                "\nOther Claude Code profiles, which only --all-profiles changes: {}.",
                others.join(", ")
            );
        }
    } else if args.dry_run {
        out.push_str("\nDry run. Nothing changed.");
    } else if command == "install" {
        out.push_str(
            "\nCheck the hooks with lyot doctor --hook. Take them out with lyot init --remove.",
        );
    }
    Ok((out.replace("\n\n\n", "\n\n").trim_end().to_owned(), ok))
}
