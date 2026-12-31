//! Review Lyot's own defaults first. Changing another program always takes a separate opt-in.
mod wizard;
use crate::{
    GUIDE,
    args::Cli,
    harnesses::{self, Harness, env::Env, file::Config, guard, hooks, init},
    skill_install, terminal, valid_name,
};
use lyot::{compat, store::Store};
use serde::{Deserialize, Serialize};
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
};

#[derive(Debug, clap::Args, Default)]
pub struct Options {
    /// Apply defaults and explicit choices without waiting for input.
    #[arg(long)]
    non_interactive: bool,
    /// Intercept results of at least this many tokens (100 to 1000000).
    #[arg(long)]
    min_tokens: Option<u32>,
    /// Connect only these agents. Separate names with commas.
    #[arg(long, value_parser=init::names(), value_delimiter=',', value_name="NAME")]
    agent: Vec<String>,
    #[arg(long, hide = true)]
    installed_version: Option<String>,
    #[arg(long, hide = true)]
    path_hint: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    pub min_tokens: u32,
    pub cache_hours: u32,
    workspace: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            min_tokens: guard::MIN_TOKENS,
            cache_hours: guard::CACHE_HOURS,
            workspace: "default".into(),
        }
    }
}

impl Settings {
    fn validate(&self) -> Result<(), String> {
        if !(100..=1_000_000).contains(&self.min_tokens) {
            return Err("Choose --min-tokens from 100 to 1000000.".into());
        }
        if self.cache_hours > 720 {
            return Err("Choose --cache-hours from 0 to 720.".into());
        }
        if !valid_name(&self.workspace) {
            return Err("Use --workspace with 1–96 letters, digits, dots, underscores or hyphens. Start with a letter or digit.".into());
        }
        Ok(())
    }

    fn apply_env(&self) -> Result<Self, String> {
        let mut effective = self.clone();
        for (key, slot, lo, hi) in [
            (
                "LYOT_HOOK_MIN_TOKENS",
                &mut effective.min_tokens,
                100,
                1_000_000,
            ),
            ("LYOT_CACHE_HOURS", &mut effective.cache_hours, 0, 720),
        ] {
            if let Some(raw) = env::var_os(key) {
                *slot = raw
                    .to_string_lossy()
                    .trim()
                    .parse()
                    .ok()
                    .filter(|n| (lo..=hi).contains(n))
                    .ok_or_else(|| {
                        format!("Set {key} to a number from {lo} to {hi}, or unset it.")
                    })?;
            }
        }
        if compat::local("WORKSPACE").is_some() {
            effective.workspace = compat::workspace(None)?;
            if !valid_name(&effective.workspace) {
                return Err("Fix LYOT_WORKSPACE or unset it before setup.".into());
            }
        }
        Ok(effective)
    }

    fn from_hooks(rows: &[init::Row]) -> Self {
        let mut settings = Self::default();
        let value = |key| {
            rows.iter()
                .flat_map(|row| &row.commands)
                .find_map(|command| hooks::option(command, key))
        };
        if let Some(n) = value("--min-tokens").and_then(|s| s.parse().ok()) {
            settings.min_tokens = n;
        }
        if let Some(n) = value("--cache-hours").and_then(|s| s.parse().ok()) {
            settings.cache_hours = n;
        }
        settings
    }
}

fn file() -> Result<Config, String> {
    let root = env::var_os("XDG_CONFIG_HOME")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or(harnesses::env::home()?.join(".config"));
    if !root.is_absolute() {
        return Err("Set XDG_CONFIG_HOME to an absolute folder.".into());
    }
    Config::read(&root.join("lyot/config.toml"), None)
}

fn parse(config: &Config) -> Result<Option<Settings>, String> {
    let Some(text) = config.text.as_deref() else {
        return Ok(None);
    };
    let parsed: Settings = toml::from_str(text).map_err(|_| {
        format!(
            "Check {}. Its settings could not be read and were left alone.",
            config.path.display()
        )
    })?;
    Ok(Some(parsed))
}

/// Hook command flags still win over setup defaults. A damaged file cannot break an agent.
pub fn defaults() -> Settings {
    file()
        .and_then(|c| parse(&c))
        .ok()
        .flatten()
        .filter(|s| s.validate().is_ok())
        .unwrap_or_default()
}

pub fn workspace(explicit: Option<String>) -> Result<String, String> {
    if explicit.is_some() || compat::local("WORKSPACE").is_some() {
        return compat::workspace(explicit);
    }
    // Stateless commands can also run without a home directory.
    if harnesses::env::home().is_err() {
        return Ok("default".into());
    }
    Ok(parse(&file()?)?.unwrap_or_default().workspace)
}

fn interactive() -> bool {
    io::stdin().is_terminal()
        && terminal::attached()
        && (terminal::styled()
            || (cfg!(windows)
                && env::var_os("TERM").is_none()
                && env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())))
        && env::var_os("CI").is_none_or(|v| v.is_empty())
}

pub fn first_run() -> bool {
    interactive() && file().is_ok_and(|c| c.text.is_none())
}

#[derive(Debug, PartialEq, Eq)]
enum Link {
    Off,
    Selected,
    Connected,
    Failed(String),
}

struct Client {
    agent: &'static Harness,
    link: Link,
}

impl Client {
    fn name(&self) -> &'static str {
        match self.agent.id {
            "copilot" => "Copilot",
            "cline" => "Cline",
            _ => self.agent.name,
        }
    }

    fn connect(&mut self, env: &Env) {
        // Re-probe just before committing. Never silently replace a custom hook or plugin.
        let before = init::row(self.agent, env, &self.agent.place(env, false), false);
        self.link = if before.state == "installed" && before.problems.is_empty() {
            Link::Connected
        } else if before.state != "absent" {
            Link::Failed("Check existing settings".into())
        } else {
            let row = init::connect(self.agent, env, &harnesses::Options::usual());
            if row.error.is_some() || row.state != "installed" || !row.problems.is_empty() {
                Link::Failed("Check settings and permissions".into())
            } else {
                Link::Connected
            }
        };
    }
}

struct Plan {
    env: Env,
    config: Config,
    saved: Option<Settings>,
    initial: Settings,
    settings: Settings,
    clients: Vec<Client>,
    manual: Vec<&'static str>,
    custom: bool,
    // Read-only until the person presses Continue.
    runs: Result<Option<usize>, String>,
    applied: bool,
}

impl Plan {
    fn probe(options: &Options, cli: &Cli) -> Result<Self, String> {
        let env = Env::real()?;
        let (rows, config) = std::thread::scope(|scope| {
            let list = scope.spawn(|| {
                harnesses::ALL.map(|agent| init::row(agent, &env, &agent.place(&env, false), false))
            });
            let config = file();
            (
                list.join().map_err(|_| "Could not check installed agents."),
                config,
            )
        });
        let (rows, config) = (rows?, config?);
        let saved = parse(&config)?;
        let initial = saved.clone().unwrap_or_else(|| Settings::from_hooks(&rows));
        let mut settings = initial.clone();
        if let Some(n) = options.min_tokens {
            settings.min_tokens = n;
        }
        if let Some(n) = cli.cache_hours {
            settings.cache_hours = n;
        }
        if let Some(name) = &cli.workspace {
            settings.workspace.clone_from(name);
        }
        let custom = rows.iter().flat_map(|row| &row.commands).any(|cmd| {
            ["--min-tokens", "--cache-hours", "--workspace"]
                .iter()
                .any(|flag| hooks::option(cmd, flag).is_some())
        });
        let mut clients = Vec::new();
        let mut manual = Vec::new();
        for (agent, row) in harnesses::ALL.into_iter().zip(rows) {
            let named = options.agent.iter().any(|s| s == agent.id);
            if !named && row.detected.is_none() && (!agent.automatic() || row.state == "absent") {
                continue;
            }
            if !agent.automatic() {
                if named {
                    return Err(format!(
                        "This agent uses a skill only. Run lyot init --agent {}.",
                        agent.id
                    ));
                }
                manual.push(match agent.id {
                    "cline-ide" => "Cline IDE",
                    "windsurf" => "Windsurf",
                    _ => agent.name,
                });
                continue;
            }
            let link = if row.state == "installed" && row.problems.is_empty() {
                Link::Connected
            } else if named || options.agent.iter().any(|id| id == "all") {
                Link::Selected
            } else {
                Link::Off
            };
            clients.push(Client { agent, link });
        }
        let mut plan = Self {
            env,
            config,
            saved,
            initial,
            settings,
            clients,
            manual,
            custom,
            runs: Ok(None),
            applied: false,
        };
        plan.refresh();
        Ok(plan)
    }

    fn refresh(&mut self) {
        self.runs = self
            .settings
            .validate()
            .and_then(|()| self.settings.apply_env())
            .and_then(|s| Store::workspace_runs(&s.workspace));
    }

    fn apply(
        &mut self,
        mut step: impl FnMut(&Self, usize) -> Result<(), String>,
    ) -> Result<(), String> {
        step(self, 0)?;
        self.settings.validate()?;
        let effective = self.settings.apply_env()?;
        step(self, 1)?;
        let db = Store::open(&effective.workspace)?;
        self.runs = Ok(Some(db.stats()?.runs));
        step(self, 2)?;
        if self.saved.as_ref() != Some(&self.settings) {
            let text =
                toml::to_string(&self.settings).map_err(|_| "Cannot encode setup settings.")?;
            self.config.write_private(&text)?;
            self.config.text = Some(text);
            self.saved = Some(self.settings.clone());
        }
        self.applied = true;
        step(self, 3)
    }

    fn connected(&self) -> Vec<&'static str> {
        self.clients
            .iter()
            .filter(|c| c.link == Link::Connected)
            .map(Client::name)
            .collect()
    }

    fn connect(&mut self) -> Option<usize> {
        let mut failed = None;
        for (i, client) in self.clients.iter_mut().enumerate() {
            if client.link == Link::Selected {
                client.connect(&self.env);
                if matches!(client.link, Link::Failed(_)) {
                    failed.get_or_insert(i);
                }
            }
        }
        failed
    }

    fn plain(&mut self, options: &Options, json: bool) -> Result<String, String> {
        if options.non_interactive {
            self.runs.as_ref().map_err(Clone::clone)?;
            self.apply(|_, _| Ok(()))?;
            if let Some(i) = self.connect() {
                return Err(format!(
                    "Could not connect {}. By hand: lyot init --agent {}",
                    self.clients[i].name(),
                    self.clients[i].agent.id
                ));
            }
        }
        if json {
            let detected: Vec<_> = self
                .clients
                .iter()
                .map(Client::name)
                .chain(self.manual.iter().copied())
                .collect();
            let claude = self
                .clients
                .iter()
                .any(|c| c.agent.id == "claude" && c.link == Link::Connected);
            let modes = skill_install::summary(GUIDE)
                .map(|s| s.as_str())
                .unwrap_or("blocked");
            return Ok(serde_json::json!({
                "configured":self.saved.is_some(), "applied":self.applied, "settings":self.settings,
                "effective":self.settings.apply_env().ok(), "workspace_runs":self.runs.as_ref().ok().copied().flatten(),
                "problem":self.runs.as_ref().err(), "detected_agents":detected, "connected":self.connected(),
                "skill_only":self.manual, "hook_configured":claude, "claude_hook":if claude {"installed"} else {"absent"},
                "agent_skills":modes
            }).to_string());
        }
        if self.applied {
            return Ok(self.summary(options).join("\n"));
        }
        let state = if self.saved.is_some() {
            "Settings saved"
        } else {
            "Not set up yet"
        };
        let s = &self.settings;
        let problem = self
            .runs
            .as_ref()
            .err()
            .map(|s| format!("\n{s}"))
            .unwrap_or_default();
        Ok(format!(
            "Lyot · {state}\nWorkspace {} · minimum {} tokens · cache {} hours{problem}\nRun lyot setup in a terminal or lyot setup --non-interactive to apply.",
            s.workspace.replace(char::is_control, ""),
            s.min_tokens,
            s.cache_hours
        ))
    }
}

pub fn run(options: &Options, cli: &Cli) -> Result<String, String> {
    if options.non_interactive || cli.json || !interactive() {
        return Plan::probe(options, cli)?.plain(options, cli.json);
    }
    wizard::run(options, cli).map_err(|e| e.to_string())
}
