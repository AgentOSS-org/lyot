//! Every coding agent that Lyot knows, in one table: where it keeps its settings, what its hooks can
//! do, and how to read and answer them. Status, setup, the self-test and the docs all read this.
pub mod card;
pub mod edit;
pub mod env;
pub mod event;
pub mod file;
pub mod guard;
pub mod hooks;
pub mod plugin;
pub mod policy;
pub mod sample;
pub mod shell;
pub mod spare;

mod antigravity;
mod claude;
mod codex;
mod copilot;
mod cursor;
mod devin;
mod gemini;
mod grok;
mod guidance;
mod opencode;

pub mod doctor;
pub mod init;

use crate::engine;
use env::Env;
use event::Call;
use file::Config;
use guard::{CACHE_HOURS, MIN_TOKENS, Pass};
use hooks::{Layout, Own, Slot};
use serde::Serialize;
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Before the tool runs.
    Pre,
    /// After it ran.
    Post,
}

impl Phase {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Pre => "pre",
            Self::Post => "post",
        }
    }
}

/// What Lyot does about the results of one kind of tool.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Way {
    /// The agent lets a hook replace the result.
    ReplaceAfter,
    /// The agent only lets a hook change the command, so `lyot wrap` goes in front of it.
    RewriteBefore,
    /// No hook can help. The agent only learns about Lyot from its skill or rules.
    Guidance,
}

#[derive(Debug)]
pub enum Setup {
    /// Entries in a JSON file that other hooks share.
    Hooks {
        user: &'static Layout,
        project: &'static Layout,
    },
    /// A file that is all Lyot's.
    Plugin {
        version: &'static str,
        code: &'static str,
    },
    /// Nothing but the skill or a rules file.
    Guidance,
}

#[derive(Debug)]
pub struct Harness {
    pub id: &'static str,
    pub name: &'static str,
    pub shell: Way,
    pub mcp: Way,
    pub setup: Setup,
    /// Any of these shows that somebody uses it.
    pub traces: fn(&Env) -> Vec<PathBuf>,
    pub programs: &'static [&'static str],
    /// The settings for this person, or for the current project.
    pub file: fn(&Env, bool) -> PathBuf,
    /// Where it looks for the skill, or for rules.
    pub skill: fn(&Env, bool) -> PathBuf,
    pub answer: fn(&Call<'_>) -> Result<Value, Pass>,
    /// Which commands its own rules are about. Only for one whose commands Lyot changes.
    pub rules: Option<fn(&Env, &[PathBuf]) -> policy::Rules>,
    /// What this table is based on.
    pub evidence: &'static str,
    /// What is not covered.
    pub limits: &'static str,
    /// What somebody has to do after the setup.
    pub next: &'static str,
}

pub static ALL: [&Harness; 15] = [
    &claude::HARNESS,
    &opencode::HARNESS,
    &copilot::HARNESS,
    &codex::HARNESS,
    &cursor::HARNESS,
    &antigravity::HARNESS,
    &grok::HARNESS,
    &gemini::HARNESS,
    &devin::HARNESS,
    &plugin::AMP,
    &plugin::CLINE,
    &guidance::GOOSE,
    &guidance::AIDER,
    &guidance::CLINE_IDE,
    &guidance::WINDSURF,
];

pub fn by_id(id: &str) -> Option<&'static Harness> {
    ALL.into_iter().find(|h| h.id == id)
}

/// One line of the table, as `lyot hook coverage --json` prints it.
#[derive(Debug, Serialize)]
pub struct Coverage {
    pub agent: &'static str,
    pub name: &'static str,
    pub automatic: bool,
    pub mode: String,
    pub shell: Way,
    pub mcp: Way,
    pub user_file: String,
    pub project_file: String,
    pub evidence: &'static str,
    pub limits: &'static str,
}

pub fn coverage(env: &Env) -> Vec<Coverage> {
    let line = |h: &&'static Harness| Coverage {
        agent: h.id,
        name: h.name,
        automatic: h.automatic(),
        mode: h.mode(),
        shell: h.shell,
        mcp: h.mcp,
        user_file: env.short(&h.place(env, false)),
        project_file: {
            let path = h.place(env, true);
            path.strip_prefix(&env.cwd)
                .unwrap_or(&path)
                .display()
                .to_string()
        },
        evidence: h.evidence,
        limits: h.limits,
    };
    ALL.iter().map(line).collect()
}

/// What to put in a file.
#[derive(Clone, Debug)]
pub struct Options {
    pub min_tokens: u32,
    pub cache_hours: u32,
    pub bin: PathBuf,
}

impl Options {
    /// The usual options with this very program.
    pub fn usual() -> Self {
        Self {
            min_tokens: MIN_TOKENS,
            cache_hours: CACHE_HOURS,
            bin: std::env::current_exe().unwrap_or_else(|_| "lyot".into()),
        }
    }

    /// The options that differ from the usual ones.
    pub fn flags(&self) -> Vec<String> {
        let mut flags = Vec::new();
        for (name, value, usual) in [
            ("--min-tokens", self.min_tokens, MIN_TOKENS),
            ("--cache-hours", self.cache_hours, CACHE_HOURS),
        ] {
            if value != usual {
                flags.extend([name.to_owned(), value.to_string()]);
            }
        }
        flags
    }
}

/// The folder for skills that most agents share.
fn shared_skill(env: &Env, project: bool) -> PathBuf {
    if project { &env.cwd } else { &env.home }.join(".agents/skills/lyot/SKILL.md")
}

/// A program as a shell has to read it.
pub fn quoted(bin: &Path) -> String {
    quoted_text(&bin.to_string_lossy())
}

fn quoted_text(raw: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b"/\\.-_:".contains(&b);
    if !raw.is_empty() && raw.bytes().all(plain) {
        raw.to_owned()
    } else if cfg!(windows) {
        format!("\"{}\"", raw.replace('"', "\\\""))
    } else {
        engine::shell(raw)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Installed,
    /// Something of Lyot's is there, but not all of it, or not as it should be.
    Incomplete,
    /// A file of Lyot's that somebody edited.
    Edited,
    Absent,
}

impl State {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Incomplete => "incomplete",
            Self::Edited => "edited",
            Self::Absent => "absent",
        }
    }
}

/// What is in a file now.
#[derive(Debug)]
pub struct Look {
    pub state: State,
    /// Lyot's commands in there.
    pub commands: Vec<String>,
    /// How many hooks belong to others. They all stay.
    pub others: usize,
    /// Why it would not work, although it is there.
    pub problems: Vec<String>,
}

/// What a change did, or would do.
#[derive(Debug)]
pub struct Change {
    pub before: Look,
    /// As in `installed` or `would_install`.
    pub action: &'static str,
    /// The commands that Lyot puts in.
    pub commands: Vec<String>,
}

/// Name the file in a message of the editor.
fn about(path: &Path, message: &str) -> String {
    if let Some(rest) = message.strip_prefix("as ") {
        format!("Cannot parse {} as {rest}", path.display())
    } else {
        format!("Cannot change {} {message}", path.display())
    }
}

fn would(action: &'static str, dry: bool) -> &'static str {
    match action {
        _ if !dry => action,
        "installed" => "would_install",
        "updated" => "would_update",
        "kept" => "would_keep",
        "removed" => "would_remove",
        "absent" => "would_skip",
        other => other,
    }
}

impl Harness {
    pub fn automatic(&self) -> bool {
        !matches!(self.setup, Setup::Guidance)
    }

    /// What `lyot init` calls the way that this one works.
    pub fn mode(&self) -> String {
        match (self.shell, self.mcp) {
            (Way::Guidance, Way::Guidance) => "guidance only (non-automatic)".into(),
            (Way::ReplaceAfter, Way::ReplaceAfter) => "Replace-After".into(),
            (Way::RewriteBefore, Way::ReplaceAfter) => "Rewrite-Before + Replace-After".into(),
            (Way::RewriteBefore, _) => "Rewrite-Before".into(),
            (_, _) => "Replace-After".into(),
        }
    }

    /// The file that the setup is about.
    pub fn place(&self, env: &Env, project: bool) -> PathBuf {
        if self.automatic() {
            (self.file)(env, project)
        } else {
            (self.skill)(env, project)
        }
    }

    /// What shows that this agent is here, or nothing.
    pub fn detected(&self, env: &Env) -> Option<String> {
        if let Some(path) = (self.traces)(env).into_iter().find(|p| p.exists()) {
            return Some(env.short(&path));
        }
        let program = self.programs.iter().find(|p| env.has_program(p))?;
        Some(format!("{program} on PATH"))
    }

    fn layout(&self, project: bool) -> Option<&'static Layout> {
        match &self.setup {
            Setup::Hooks { user, project: own } => Some(if project { own } else { user }),
            Setup::Plugin { .. } | Setup::Guidance => None,
        }
    }

    pub fn command(&self, slot: Phase, options: &Options) -> String {
        let mut command = quoted(&options.bin);
        command.push_str(" hook ");
        // The first release wrote this, and people have it in scripts.
        if self.id == "claude" {
            command.push_str("claude");
        } else {
            command.push_str(&format!("run {} {}", self.id, slot.name()));
        }
        for flag in options.flags() {
            command.push(' ');
            command.push_str(&flag);
        }
        command
    }

    /// The commands for each hook of this agent.
    pub fn commands(&self, project: bool, options: &Options) -> Vec<String> {
        let slots: &[Slot] = match (&self.setup, self.layout(project)) {
            (_, Some(layout)) => layout.slots,
            _ => &[],
        };
        slots
            .iter()
            .map(|slot| self.command(slot.phase, options))
            .collect()
    }

    pub fn look(&self, env: &Env, path: &Path, project: bool) -> Result<Look, String> {
        let config = Config::read(path, project.then_some(env.cwd.as_path()))?;
        self.look_at(env, &config, project)
    }

    fn look_at(&self, env: &Env, config: &Config, project: bool) -> Result<Look, String> {
        let text = config.text.as_deref().unwrap_or_default();
        let absent = Look {
            state: State::Absent,
            commands: Vec::new(),
            others: 0,
            problems: Vec::new(),
        };
        match &self.setup {
            Setup::Guidance => Ok(absent),
            Setup::Plugin { version, .. } => {
                Ok(match (config.text.is_some(), plugin::read(self.id, text)) {
                    (false, _) => absent,
                    (true, Some(found)) => {
                        let state = match (found.edited, found.version == *version) {
                            (true, _) => State::Edited,
                            (false, true) => State::Installed,
                            (false, false) => State::Incomplete,
                        };
                        let problems = missing(env, &found.command).into_iter().collect();
                        Look {
                            state,
                            commands: vec![found.command],
                            others: 0,
                            problems,
                        }
                    }
                    (true, None) => Look {
                        others: 1,
                        ..absent
                    },
                })
            }
            Setup::Hooks { .. } => {
                let Some(layout) = self.layout(project) else {
                    return Ok(absent);
                };
                let (found, others) = layout.find(text).map_err(|e| about(&config.path, &e))?;
                let missing_slots = layout.missing(&found);
                let mut problems: Vec<String> = Vec::new();
                for own in &found {
                    problems.extend(missing(env, &own.command).filter(|p| !problems.contains(p)));
                }
                if !found.is_empty() {
                    problems.extend(missing_slots.iter().map(|slot| {
                        format!(
                            "No hook of Lyot's runs on {} for {}.",
                            slot.event, slot.matcher
                        )
                    }));
                    problems.extend(switched_off(text));
                }
                Ok(Look {
                    state: match (found.is_empty(), missing_slots.is_empty()) {
                        (true, _) => State::Absent,
                        (false, true) => State::Installed,
                        (false, false) => State::Incomplete,
                    },
                    commands: commands_of(&found),
                    others,
                    problems,
                })
            }
        }
    }

    /// Set this agent up in one file. A dry run goes through all of it except the writing.
    pub fn install(
        &self,
        env: &Env,
        path: &Path,
        project: bool,
        options: &Options,
        dry: bool,
    ) -> Result<Change, String> {
        let config = Config::read(path, project.then_some(env.cwd.as_path()))?;
        let before = self.look_at(env, &config, project)?;
        let old = config.text.as_deref();
        let commands = self.commands(project, options);
        let new = match &self.setup {
            Setup::Guidance => {
                return Err("This agent has no hooks. Lyot can only give it guidance.".into());
            }
            Setup::Plugin { version, code } => {
                if before.state == State::Edited || before.others > 0 {
                    return Err(format!(
                        "{} was edited or is not Lyot's. Nothing changed. Move it aside first.",
                        path.display()
                    ));
                }
                plugin::write(self.id, version, code, options)
            }
            Setup::Hooks { .. } => {
                let layout = self.layout(project).ok_or("This agent has no hooks.")?;
                layout
                    .install(old.unwrap_or_default(), &commands)
                    .map_err(|e| about(path, &e))?
            }
        };
        let action = if old == Some(new.as_str()) {
            "kept"
        } else if before.state == State::Absent {
            "installed"
        } else {
            "updated"
        };
        if !dry && action != "kept" {
            // The copy is of the file before Lyot was ever in it.
            if self.layout(project).is_some() && before.commands.is_empty() {
                config.keep()?;
            }
            config.write(Some(&new))?;
        }
        let commands = if commands.is_empty() {
            vec![self.command(Phase::Post, options)]
        } else {
            commands
        };
        Ok(Change {
            before,
            action: would(action, dry),
            commands,
        })
    }

    /// Take Lyot out of one file.
    pub fn uninstall(
        &self,
        env: &Env,
        path: &Path,
        project: bool,
        dry: bool,
    ) -> Result<Change, String> {
        let config = Config::read(path, project.then_some(env.cwd.as_path()))?;
        let before = self.look_at(env, &config, project)?;
        let done = |before: Look, action| {
            Ok(Change {
                before,
                action: would(action, dry),
                commands: Vec::new(),
            })
        };
        let Some(old) = config
            .text
            .as_deref()
            .filter(|_| before.state != State::Absent)
        else {
            return done(before, "absent");
        };
        let Some(layout) = self.layout(project) else {
            if before.state == State::Edited {
                return Err(format!(
                    "{} was edited. Nothing changed. Remove it by hand if you want it gone.",
                    path.display()
                ));
            }
            if !dry {
                config.write(None)?;
            }
            return done(before, "removed");
        };
        let new = layout.uninstall(old).map_err(|e| about(path, &e))?;
        let original = config.original();
        if !dry {
            // If nobody but Lyot touched the file since, it gets the very bytes back that it had.
            let same = original.as_ref().filter(|text| {
                let (found, _) = layout.find(old).unwrap_or_default();
                let none = layout.find(text).is_ok_and(|(own, _)| own.is_empty());
                let commands: Vec<String> = layout
                    .slots
                    .iter()
                    .filter_map(|slot| found.iter().find(|own| own.event == slot.event))
                    .map(|own| own.command.clone())
                    .collect();
                none && commands.len() == layout.slots.len()
                    && layout
                        .install(text, &commands)
                        .is_ok_and(|again| again == old)
            });
            match same {
                Some(text) => config.write(Some(text))?,
                None if original.is_none() && layout.bare(&new) => config.write(None)?,
                None => config.write(Some(&new))?,
            }
            if same.is_some() || original.as_deref() == Some(new.as_str()) {
                config.forget();
            }
        }
        done(before, "removed")
    }
}

fn commands_of(found: &[Own]) -> Vec<String> {
    found.iter().map(|own| own.command.clone()).collect()
}

/// What is wrong with the program of a command, if anything is.
fn missing(env: &Env, command: &str) -> Option<String> {
    let words = hooks::own(command)?;
    let program = words.first()?;
    let path = Path::new(program);
    let there = if path.is_absolute() {
        path.is_file()
    } else {
        env.has_program(shell::base(program))
    };
    (!there).then(|| format!("{program} does not exist, so the hook does nothing."))
}

/// Whether the agent runs no hooks at all.
fn switched_off(text: &str) -> Option<String> {
    let root = edit::parse(text).ok()?.plain();
    (root.get("disableAllHooks") == Some(&Value::Bool(true)))
        .then(|| "disableAllHooks is on in this file, so no hook runs.".into())
}

/// Every settings file of this agent: the one it uses now, and those of other profiles.
pub fn profiles(harness: &Harness, env: &Env) -> Vec<PathBuf> {
    if harness.id == "claude" {
        claude::profiles(env)
    } else {
        Vec::new()
    }
}
