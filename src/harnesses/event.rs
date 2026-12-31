//! One event as an agent sends it. The names differ, the parts are the same.
use super::{
    Harness, Phase,
    env::Env,
    guard::{Guard, Pass},
    policy, shell,
};
use serde_json::Value;
use std::path::PathBuf;

#[derive(Debug)]
pub struct Call<'a> {
    pub harness: &'static Harness,
    pub phase: Phase,
    pub event: &'a Value,
    pub env: &'a Env,
    pub guard: &'a Guard,
    /// `lyot wrap` with its options, as a shell has to read it.
    pub wrapper: &'a str,
}

pub const NOT_OURS: Pass = "Lyot does not handle this event.";

impl<'a> Call<'a> {
    /// The first of these that the event has.
    pub fn get(&self, names: &[&str]) -> Option<&'a Value> {
        names.iter().find_map(|name| self.event.get(*name))
    }

    pub fn text(&self, names: &[&str]) -> Option<&'a str> {
        self.get(names)?.as_str()
    }

    /// Whether the event is of this kind. One without a name counts, because each command that Lyot
    /// installs is for one kind only.
    pub fn is(&self, names: &[&str]) -> bool {
        let name = self.text(&["hook_event_name", "hookEventName"]);
        name.is_none_or(|name| names.iter().any(|n| n.eq_ignore_ascii_case(name)))
    }

    pub fn tool(&self) -> &'a str {
        self.text(&["tool_name", "toolName", "tool"])
            .unwrap_or_default()
    }

    pub fn input(&self) -> Option<&'a Value> {
        self.get(&["tool_input", "toolInput", "toolArgs", "input"])
    }

    pub fn command(&self) -> Option<&'a str> {
        self.input()?.get("command")?.as_str()
    }

    /// The folders that this session works in.
    fn places(&self) -> Vec<PathBuf> {
        let roots = self
            .get(&["workspace_roots", "workspaceRoots"])
            .and_then(Value::as_array);
        let roots = roots.into_iter().flatten().filter_map(Value::as_str);
        let named =
            ["cwd", "project", "workspaceRoot", "workspace_root"].map(|name| self.text(&[name]));
        let mut all: Vec<PathBuf> = named
            .into_iter()
            .flatten()
            .chain(roots)
            .map(PathBuf::from)
            .collect();
        all.push(self.env.cwd.clone());
        all
    }

    /// The command with `lyot wrap` in it, if no rule of the agent has a say about it.
    pub fn rewritten(&self) -> Result<String, Pass> {
        if cfg!(windows) {
            return Err("Lyot cannot read commands for PowerShell yet.");
        }
        let command = self.command().ok_or("It has no command.")?;
        let (command, program) = shell::wrapped(command, self.wrapper)
            .ok_or("Lyot only wraps plain commands that read structured data.")?;
        let rules = self.harness.rules.ok_or(NOT_OURS)?;
        if policy::free(rules(self.env, &self.places()), &program) {
            Ok(command)
        } else {
            Err("The agent has a rule that could be about this program.")
        }
    }

    /// Refuse the results of Lyot itself. Somebody asked for those.
    pub fn foreign(&self, command: Option<&str>) -> Result<(), Pass> {
        if command.is_some_and(shell::runs_lyot) {
            Err("The command runs Lyot itself.")
        } else {
            Ok(())
        }
    }
}
