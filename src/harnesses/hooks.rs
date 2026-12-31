//! Lyot's entries in the hook settings of an agent. Those files hold other people's hooks too, often
//! in the same group, so every change here adds or takes out one entry and proves that the rest
//! stayed as it was.
use super::{
    Phase,
    edit::{self, Json, Node},
    shell,
};
use serde_json::Value;

/// One hook that Lyot wants in a file.
#[derive(Debug)]
pub struct Slot {
    pub event: &'static str,
    pub matcher: &'static str,
    pub phase: Phase,
    /// How long the agent waits, in the unit it uses.
    pub timeout: u64,
}

/// How an agent writes its hooks down.
#[derive(Debug)]
pub struct Layout {
    /// The keys that lead to the object with the events.
    pub inside: &'static [&'static str],
    /// The file begins with `"version": 1`.
    pub version: bool,
    /// Each hook stands on its own. In other files a group with a matcher holds a list of them.
    pub flat: bool,
    /// The file has matchers. Without them a hook gets every tool.
    pub matched: bool,
    /// The name of the time limit.
    pub timeout: &'static str,
    /// The hook has a name, which the agent shows.
    pub name: bool,
    pub slots: &'static [Slot],
}

/// What usual settings look like.
pub const USUAL: Layout = Layout {
    inside: &["hooks"],
    version: false,
    flat: false,
    matched: true,
    timeout: "timeout",
    name: false,
    slots: &[],
};

/// One of Lyot's hooks in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Own {
    pub event: String,
    pub command: String,
    pub matcher: Option<String>,
    /// Which entry of the event it is in, and which hook of that entry.
    entry: usize,
    hook: usize,
    /// Nobody else's hook is in the same entry.
    alone: bool,
}

/// What a command of Lyot's asks for, or nothing if the command is not exactly one of Lyot's.
/// A command that only mentions Lyot belongs to whoever wrote it.
pub fn own(command: &str) -> Option<Vec<String>> {
    let words = shell::words(command)?;
    let program = shell::base(words.first()?);
    let named = program.eq_ignore_ascii_case("lyot") || program.eq_ignore_ascii_case("lyot.exe");
    let current = || {
        let exe = std::env::current_exe().ok()?;
        Some(exe.as_os_str() == words[0].as_str())
    };
    if !named && current() != Some(true) {
        return None;
    }
    let mut rest = match words.get(1..)? {
        [hook, claude, rest @ ..] if hook == "hook" && claude == "claude" => rest,
        [hook, run, _, phase, rest @ ..]
            if hook == "hook" && run == "run" && matches!(phase.as_str(), "pre" | "post") =>
        {
            rest
        }
        _ => return None,
    };
    while let [option, after @ ..] = rest {
        let known = |name: &str| ["--min-tokens", "--cache-hours", "--workspace"].contains(&name);
        rest = match option.split_once('=') {
            Some((name, _)) if known(name) => after,
            None if known(option) => after.get(1..)?,
            _ => return None,
        };
    }
    Some(words)
}

/// The value of an option in a command of Lyot's.
pub fn option(command: &str, name: &str) -> Option<String> {
    let words = own(command)?;
    words.iter().enumerate().find_map(|(at, word)| {
        if word == name {
            return words.get(at + 1).cloned();
        }
        word.strip_prefix(name)?
            .strip_prefix('=')
            .map(str::to_owned)
    })
}

fn command(hook: &Node) -> Option<&str> {
    let kind = hook.get("type").and_then(Node::text);
    hook.get("command")
        .and_then(Node::text)
        .filter(|_| kind.is_none_or(|kind| kind == "command"))
}

impl Layout {
    fn read(text: &str) -> Result<Node, String> {
        let root = edit::parse(text).map_err(|at| {
            let (line, column) = edit::place(text, at);
            format!("as JSON (line {line}, column {column}). Fix it before modifying hooks.")
        })?;
        if root.is_object() {
            Ok(root)
        } else {
            Err("as settings, which begin with {. Fix it before modifying hooks.".into())
        }
    }

    /// All of Lyot's hooks, and how many hooks of others there are.
    pub fn find(&self, text: &str) -> Result<(Vec<Own>, usize), String> {
        if text.trim().is_empty() {
            return Ok((Vec::new(), 0));
        }
        Ok(self.find_in(&Self::read(text)?))
    }

    fn find_in(&self, root: &Node) -> (Vec<Own>, usize) {
        let mut found = Vec::new();
        let mut others = if self.inside == ["lyot"] {
            // Everybody has a key of their own there.
            let theirs = root.members().iter().filter(|m| m.key != "lyot");
            theirs
                .flat_map(|m| m.value.members())
                .flat_map(|event| event.value.items())
                .map(|entry| entry.get("hooks").map_or(1, |hooks| hooks.items().len()))
                .sum()
        } else {
            0
        };
        for event in root.at(self.inside).map_or(&[][..], Node::members) {
            for (at, entry) in event.value.items().iter().enumerate() {
                let hooks = if self.flat {
                    std::slice::from_ref(entry)
                } else {
                    entry.get("hooks").map_or(&[][..], Node::items)
                };
                for (hook, node) in hooks.iter().enumerate() {
                    let Some(command) = command(node).filter(|c| own(c).is_some()) else {
                        others += 1;
                        continue;
                    };
                    found.push(Own {
                        event: event.key.clone(),
                        command: command.to_owned(),
                        matcher: entry.get("matcher").and_then(Node::text).map(str::to_owned),
                        entry: at,
                        hook,
                        alone: hooks.len() == 1,
                    });
                }
            }
        }
        (found, others)
    }

    /// Whether this hook runs for everything that a slot is about.
    fn covers(&self, own: &Own, slot: &Slot) -> bool {
        if own.event != slot.event {
            return false;
        }
        let phase = own_phase(&own.command);
        if phase != Some(slot.phase) {
            return false;
        }
        let Some(matcher) = own.matcher.as_deref().filter(|_| self.matched) else {
            return true;
        };
        let has = |part: &str| matcher.split('|').any(|m| m == part);
        matches!(matcher, "" | "*" | ".*")
            || matcher == slot.matcher
            || slot.matcher.split('|').all(has)
    }

    /// The slots that nothing in the file covers.
    pub fn missing(&self, found: &[Own]) -> Vec<&'static Slot> {
        self.slots
            .iter()
            .filter(|slot| !found.iter().any(|own| self.covers(own, slot)))
            .collect()
    }

    fn entry(&self, slot: &Slot, command: &str) -> Json {
        let mut hook = Vec::new();
        if self.flat {
            hook.push(("command", Json::text(command)));
            if self.matched {
                hook.push(("matcher", Json::text(slot.matcher)));
            } else {
                hook.insert(0, ("type", Json::text("command")));
            }
        } else {
            hook.push(("type", Json::text("command")));
            if self.name {
                hook.push(("name", Json::text("lyot")));
            }
            hook.push(("command", Json::text(command)));
        }
        hook.push((self.timeout, Json::Number(slot.timeout)));
        let hook = Json::Object(hook);
        if self.flat {
            return hook;
        }
        Json::Object(vec![
            ("matcher", Json::text(slot.matcher)),
            ("hooks", Json::List(vec![hook])),
        ])
    }

    /// Put these commands in, one for each slot. A hook that is there already stays where it is,
    /// because some agents remember their trust in a hook by its place.
    pub fn install(&self, text: &str, commands: &[String]) -> Result<String, String> {
        let before = if text.trim().is_empty() { "{}\n" } else { text };
        let mut now = before.to_owned();
        let root = Self::read(&now)?;
        if self.version && root.get("version").is_none() {
            now = edit::append(&now, &root, Some("version"), &Json::Number(1));
        }
        for (slot, command) in self.slots.iter().zip(commands) {
            let root = Self::read(&now)?;
            let (found, _) = self.find_in(&root);
            match found.iter().find(|own| self.covers(own, slot)) {
                Some(own) if own.command == *command => (),
                Some(own) => now = self.update(&now, &root, own, command),
                None => now = self.append(&now, &root, slot, command)?,
            }
        }
        // One hook for each slot is enough, and one that covers none does nothing useful.
        loop {
            let root = Self::read(&now)?;
            let (found, _) = self.find_in(&root);
            let used: Vec<&Own> = self
                .slots
                .iter()
                .filter_map(|slot| found.iter().find(|own| self.covers(own, slot)))
                .collect();
            let Some(extra) = found.iter().rev().find(|own| !used.contains(own)) else {
                break;
            };
            now = self.take(&now, &root, extra);
        }
        self.prove(before, &now)?;
        Ok(now)
    }

    /// Take all of Lyot's hooks out.
    pub fn uninstall(&self, text: &str) -> Result<String, String> {
        let mut now = text.to_owned();
        while !now.trim().is_empty() {
            let root = Self::read(&now)?;
            let (found, _) = self.find_in(&root);
            let Some(last) = found.last() else {
                break;
            };
            now = self.take(&now, &root, last);
        }
        self.prove(text, &now)?;
        Ok(now)
    }

    /// Whether nothing is left that anybody but Lyot would have written.
    pub fn bare(&self, text: &str) -> bool {
        Self::read(text).is_ok_and(|root| {
            root.members().iter().all(|m| {
                self.version && m.key == "version"
                    || m.key == "hooks" && m.value.members().is_empty() && m.value.is_object()
            }) && !text.contains("//")
                && !text.contains("/*")
        })
    }

    fn update(&self, text: &str, root: &Node, own: &Own, command: &str) -> String {
        let hook = root
            .at(self.inside)
            .and_then(|all| all.get(&own.event))
            .and_then(|list| list.items().get(own.entry))
            .and_then(|entry| {
                if self.flat {
                    Some(entry)
                } else {
                    entry.get("hooks")?.items().get(own.hook)
                }
            });
        match hook.and_then(|hook| hook.get("command")) {
            Some(node) => edit::replace(text, node, &Json::text(command)),
            None => text.to_owned(),
        }
    }

    fn append(
        &self,
        text: &str,
        root: &Node,
        slot: &Slot,
        command: &str,
    ) -> Result<String, String> {
        let entry = self.entry(slot, command);
        let path: Vec<&'static str> = self.inside.iter().copied().chain([slot.event]).collect();
        let mut node = root;
        for (depth, key) in path.iter().enumerate() {
            if !node.is_object() {
                return Err(format!(
                    "because {:?} is no object there. Fix it before modifying hooks.",
                    path[..depth].join(".")
                ));
            }
            let Some(next) = node.get(key) else {
                let list = Json::List(vec![entry]);
                let value = path[depth + 1..]
                    .iter()
                    .rev()
                    .fold(list, |inner, key| Json::Object(vec![(*key, inner)]));
                return Ok(edit::append(text, node, Some(key), &value));
            };
            node = next;
        }
        if !node.is_array() {
            return Err(format!(
                "because {:?} is no list there. Fix it before modifying hooks.",
                path.join(".")
            ));
        }
        Ok(edit::append(text, node, None, &entry))
    }

    /// Take one hook out, and what held nothing else.
    fn take(&self, text: &str, root: &Node, own: &Own) -> String {
        let taken = || {
            let mut path = vec![root];
            for key in self.inside {
                path.push(path.last()?.get(key)?);
            }
            let events = *path.last()?;
            let event = events.get(&own.event)?;
            if !own.alone {
                let hooks = event.items().get(own.entry)?.get("hooks")?;
                return Some(edit::remove(text, hooks, own.hook));
            }
            if event.items().len() > 1 {
                return Some(edit::remove(text, event, own.entry));
            }
            // The event had only this. Go up as long as nothing else is there.
            let mut key = own.event.as_str();
            while let Some(holder) = path.pop() {
                let at = holder.members().iter().rposition(|m| m.key == key)?;
                if holder.members().len() > 1 || path.is_empty() {
                    return Some(edit::remove(text, holder, at));
                }
                key = self.inside.get(path.len() - 1)?;
            }
            None
        };
        taken().unwrap_or_else(|| text.to_owned())
    }

    /// Everything that is not Lyot's has to say the same as before.
    fn prove(&self, before: &str, after: &str) -> Result<(), String> {
        let rest = |text: &str| -> Result<Value, String> {
            if text.trim().is_empty() {
                return Ok(Value::Object(serde_json::Map::new()));
            }
            Ok(self.without(&Self::read(text)?))
        };
        if rest(before)? == rest(after)? {
            Ok(())
        } else {
            Err(
                "without a risk to other settings in it, so nothing changed. Add the hook by hand."
                    .into(),
            )
        }
    }

    /// The settings without Lyot's hooks, and without lists and objects that this leaves empty.
    fn without(&self, root: &Node) -> Value {
        let mut value = root.plain();
        if self.version
            && let Some(all) = value.as_object_mut()
        {
            all.remove("version");
        }
        let ours = |hook: &Value| {
            let kind = hook.get("type").and_then(Value::as_str);
            let command = hook.get("command").and_then(Value::as_str);
            kind.is_none_or(|kind| kind == "command") && command.is_some_and(|c| own(c).is_some())
        };
        let events = self
            .inside
            .iter()
            .try_fold(&mut value, |v, key| v.get_mut(*key));
        for list in events
            .and_then(Value::as_object_mut)
            .into_iter()
            .flat_map(|all| all.values_mut())
        {
            let Some(list) = list.as_array_mut() else {
                continue;
            };
            list.retain_mut(|entry| {
                if self.flat {
                    return !ours(entry);
                }
                match entry.get_mut("hooks").and_then(Value::as_array_mut) {
                    Some(hooks) => {
                        hooks.retain(|hook| !ours(hook));
                        !hooks.is_empty()
                    }
                    None => true,
                }
            });
        }
        for depth in (0..=self.inside.len()).rev() {
            let holder = self.inside[..depth]
                .iter()
                .try_fold(&mut value, |v, key| v.get_mut(*key));
            if let Some(all) = holder.and_then(Value::as_object_mut) {
                let within = |key: &str| depth == self.inside.len() || self.inside[depth] == key;
                all.retain(|key, v| {
                    let empty = v.as_array().is_some_and(Vec::is_empty)
                        || v.as_object().is_some_and(serde_json::Map::is_empty);
                    !(empty && within(key))
                });
            }
        }
        value
    }
}

fn own_phase(command: &str) -> Option<Phase> {
    let words = own(command)?;
    match (words.get(2)?.as_str(), words.get(4).map(String::as_str)) {
        ("claude", _) | (_, Some("post")) => Some(Phase::Post),
        (_, Some("pre")) => Some(Phase::Pre),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
