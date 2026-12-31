//! Which shell commands an agent has its own rules for.
//!
//! `lyot wrap -- gh api x` begins with another word than `gh api x`, so a rule about `gh` would no
//! longer find it. Lyot therefore leaves every program alone that a rule names, whether the rule
//! allows, asks or denies. If a file with rules cannot be read for sure, it leaves all of them.
use super::{edit, env::Env, file, shell};
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Far above any file with rules.
const LARGEST: u64 = 8 * 1024 * 1024;

/// What the rules of one agent say about the shell, or `None` for rules that nobody here can read.
pub type Rules = Option<Vec<String>>;

/// Whether no rule has a say about this program.
pub fn free(rules: Rules, program: &str) -> bool {
    rules.is_some_and(|rules| !rules.iter().any(|rule| names(rule, program)))
}

/// Whether a rule could be about this program, or about Lyot. A pattern in the first word could
/// mean anything, so it counts. `*` alone treats every command the same, wrapped or not.
fn names(rule: &str, program: &str) -> bool {
    let rule = rule.trim().trim_matches(['"', '\'']);
    if matches!(rule, "" | "*" | "**" | ":*" | "*:*") {
        return false;
    }
    let Some(first) = rule
        .split(|c: char| c.is_whitespace() || c == ':')
        .find(|word| !word.is_empty() && !(word.contains('=') && !word.contains(['*', '('])))
    else {
        return true;
    };
    let name = shell::base(first);
    first.contains(['*', '?', '[', ']', '(', ')', '^', '$', '|', '+', '{', '\\'])
        || [program, "lyot", "lyot.exe"]
            .iter()
            .any(|p| name.eq_ignore_ascii_case(p))
}

/// The command in `Bash(gh api:*)`. Nothing for a rule about another tool, or about the whole shell.
/// An error for one that never ends.
fn inside(rule: &str, tools: &[&str]) -> Result<Option<String>, ()> {
    let rule = rule.trim();
    let Some((tool, rest)) = rule.split_once('(') else {
        return Ok(None);
    };
    if !tools.iter().any(|t| t.eq_ignore_ascii_case(tool.trim())) {
        // A pattern such as *(rm) could mean the shell.
        return if tool.contains(['*', '?']) {
            Err(())
        } else {
            Ok(None)
        };
    }
    rest.strip_suffix(')').map(|r| Some(r.to_owned())).ok_or(())
}

/// Every folder from these up to the root. Agents look for project settings in all of them.
pub fn above(places: &[PathBuf]) -> Vec<PathBuf> {
    let mut all: Vec<PathBuf> = Vec::new();
    for dir in places.iter().flat_map(|p| p.ancestors()) {
        if !all.iter().any(|known| known == dir) {
            all.push(dir.to_owned());
        }
    }
    all
}

/// Collects rules, and forgets all of them at the first thing it cannot read.
struct Finder {
    rules: Rules,
}

impl Finder {
    fn new() -> Self {
        Self {
            rules: Some(Vec::new()),
        }
    }

    fn add(&mut self, rule: impl Into<String>) {
        if let Some(rules) = &mut self.rules {
            rules.push(rule.into());
        }
    }

    fn give_up(&mut self) {
        self.rules = None;
    }

    /// The text of a file, or nothing if there is no such file.
    fn read(&mut self, path: &Path) -> Option<String> {
        if std::fs::symlink_metadata(path).is_err() {
            return None;
        }
        let text = file::read_some(path, LARGEST);
        if text.is_none() {
            self.give_up();
        }
        text
    }

    fn json(&mut self, path: &Path) -> Option<Value> {
        let text = self.read(path)?;
        self.json_text(&text)
    }

    fn json_text(&mut self, text: &str) -> Option<Value> {
        if text.trim().is_empty() {
            return None;
        }
        match edit::parse(text) {
            Ok(node) => Some(node.plain()),
            Err(_) => {
                self.give_up();
                None
            }
        }
    }

    fn toml(&mut self, path: &Path) -> Option<toml::Table> {
        let text = self.read(path)?;
        match text.parse() {
            Ok(table) => Some(table),
            Err(_) => {
                self.give_up();
                None
            }
        }
    }

    /// The files with this ending in a folder.
    fn files(&mut self, dir: &Path, ending: &str) -> Vec<PathBuf> {
        if std::fs::symlink_metadata(dir).is_err() {
            return Vec::new();
        }
        let Ok(list) = std::fs::read_dir(dir) else {
            self.give_up();
            return Vec::new();
        };
        let paths = list.flatten().map(|entry| entry.path());
        paths
            .filter(|p| p.extension().is_some_and(|e| e == ending))
            .collect()
    }

    /// `Bash(...)` rules in a list. Anything else in its place is not understood.
    fn list(&mut self, list: Option<&Value>, tools: &[&str]) {
        let Some(list) = list.filter(|v| !v.is_null()) else {
            return;
        };
        let Some(list) = list.as_array() else {
            return self.give_up();
        };
        for rule in list {
            match rule.as_str().map(|rule| inside(rule, tools)) {
                Some(Ok(Some(rule))) => self.add(rule),
                Some(Ok(None)) => (),
                Some(Err(())) | None => return self.give_up(),
            }
        }
    }

    /// Rules that hold a command and nothing around it.
    fn commands(&mut self, list: Option<&Value>) {
        let Some(list) = list.filter(|v| !v.is_null()) else {
            return;
        };
        let Some(list) = list.as_array() else {
            return self.give_up();
        };
        for rule in list {
            match rule.as_str() {
                Some(rule) => self.add(rule),
                None => return self.give_up(),
            }
        }
    }

    /// `{"permissions":{"allow":[],"ask":[],"deny":[]}}`, as in Claude Code and those like it.
    fn permissions(&mut self, settings: &Value, tools: &[&str]) {
        let Some(all) = settings.get("permissions") else {
            return;
        };
        for kind in ["allow", "ask", "deny"] {
            self.list(all.get(kind), tools);
        }
    }

    fn claude(&mut self, env: &Env, places: &[PathBuf], tools: &[&str]) {
        let mut files = vec![
            env.folder_or("CLAUDE_CONFIG_DIR", ".claude")
                .join("settings.json"),
        ];
        for dir in above(places) {
            files.push(dir.join(".claude/settings.json"));
            files.push(dir.join(".claude/settings.local.json"));
        }
        for path in files {
            if let Some(settings) = self.json(&path) {
                self.permissions(&settings, tools);
            }
        }
    }

    /// Options such as `--deny` that somebody started the agent with are in no file. Linux shows
    /// them. Elsewhere Lyot does not see them.
    fn started_with(&mut self, options: &[&str]) {
        #[cfg(target_os = "linux")]
        {
            let mut process = std::process::id().to_string();
            for _ in 0..8 {
                let Ok(status) = std::fs::read_to_string(format!("/proc/{process}/status")) else {
                    return;
                };
                let parent = status.lines().find_map(|line| line.strip_prefix("PPid:"));
                process = parent.unwrap_or("0").trim().to_owned();
                if process == "0" || process == "1" {
                    return;
                }
                let line = std::fs::read(format!("/proc/{process}/cmdline")).unwrap_or_default();
                let line = String::from_utf8_lossy(&line);
                let given = |arg: &str| {
                    options.iter().any(|option| {
                        arg.strip_prefix(option)
                            .is_some_and(|r| r.is_empty() || r.starts_with('='))
                    })
                };
                if line.split('\0').skip(1).any(given) {
                    return self.give_up();
                }
            }
        }
        #[cfg(not(target_os = "linux"))]
        let _ = options;
    }
}

/// `prefix_rule(pattern=["gh", ["pr", "issue"]], decision="prompt")` in a file of Codex.
fn prefix_rules(text: &str) -> Rules {
    let mut found = Vec::new();
    let text: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(|line| [line, "\n"])
        .collect();
    for call in text.split("prefix_rule").skip(1) {
        let call = call.trim_start().strip_prefix('(')?;
        let (_, pattern) = call.split_once("pattern")?;
        let pattern = pattern.trim_start().strip_prefix('=')?.trim_start();
        let first = pattern.strip_prefix('[')?.trim_start();
        // One name, or a list of them.
        let names = match first.strip_prefix('[') {
            Some(list) => list.split_once(']')?.0,
            None => &first[..closing_quote(first)?],
        };
        let mut rest = names.trim_start();
        while !rest.is_empty() {
            let end = closing_quote(rest)?;
            let name = &rest[1..end - 1];
            if name.is_empty() || name.contains('\\') {
                return None;
            }
            found.push(name.to_owned());
            rest = rest[end..].trim_start_matches(|c: char| c == ',' || c.is_whitespace());
        }
    }
    Some(found)
}

/// Where the text in quotes ends that begins here.
fn closing_quote(text: &str) -> Option<usize> {
    let quote = text.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    text[1..].find(quote).map(|at| at + 2)
}

pub fn codex(env: &Env, places: &[PathBuf]) -> Rules {
    let mut found = Finder::new();
    let home = env.folder_or("CODEX_HOME", ".codex");
    let mut dirs = vec![home, PathBuf::from("/etc/codex")];
    dirs.extend(above(places).iter().map(|dir| dir.join(".codex")));
    for dir in dirs {
        for path in found.files(&dir.join("rules"), "rules") {
            match found.read(&path).as_deref().map(prefix_rules) {
                Some(Some(rules)) => rules.into_iter().for_each(|rule| found.add(rule)),
                Some(None) => found.give_up(),
                None => (),
            }
        }
        // There Codex asks about everything except programs that it knows. Lyot is none of them.
        let asks = |t: &toml::Table| {
            t.get("approval_policy").and_then(|v| v.as_str()) == Some("untrusted")
        };
        if let Some(config) = found.toml(&dir.join("config.toml")) {
            let profiles = config.get("profiles").and_then(|v| v.as_table());
            if asks(&config)
                || profiles.is_some_and(|all| all.values().filter_map(|v| v.as_table()).any(asks))
            {
                found.give_up();
            }
        }
    }
    found.started_with(&["untrusted", "--ask-for-approval=untrusted"]);
    found.rules
}

pub fn cursor(env: &Env, places: &[PathBuf]) -> Rules {
    let mut found = Finder::new();
    let mut dirs = vec![env.home.join(".cursor")];
    dirs.extend(above(places).iter().map(|dir| dir.join(".cursor")));
    for dir in dirs {
        for name in ["permissions.json", "cli-config.json", "cli.json"] {
            let Some(settings) = found.json(&dir.join(name)) else {
                continue;
            };
            found.commands(settings.get("terminalAllowlist"));
            found.commands(settings.get("terminalDenylist"));
            found.permissions(&settings, &["Shell", "Bash"]);
        }
    }
    let app = if cfg!(target_os = "macos") {
        env.home.join("Library/Application Support")
    } else if cfg!(windows) {
        env.folder_or("APPDATA", "AppData/Roaming")
    } else {
        env.config()
    };
    in_app(
        &mut found,
        &app.join("Cursor/User/globalStorage/state.vscdb"),
    );
    found.rules
}

/// The lists that somebody made in the settings of the Cursor app. They are in a database.
fn in_app(found: &mut Finder, path: &Path) {
    const KEY: &str = "src.vs.platform.reactivestorage.browser.reactiveStorageServiceImpl.persistentStorage.applicationUser";
    if std::fs::symlink_metadata(path).is_err() {
        return;
    }
    let read = || -> rusqlite::Result<Option<String>> {
        let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_millis(300))?;
        db.query_row(
            "SELECT CAST(value AS TEXT) FROM ItemTable WHERE key=?1",
            [KEY],
            |r| r.get(0),
        )
        .optional()
    };
    let state = match read() {
        Ok(None) => return,
        Ok(Some(text)) => serde_json::from_str::<Value>(&text).ok(),
        Err(_) => None,
    };
    let Some(state) = state else {
        return found.give_up();
    };
    let composer = state.get("composerState");
    for list in ["yoloCommandAllowlist", "yoloCommandDenylist"] {
        found.commands(composer.and_then(|c| c.get(list)));
    }
}

pub fn gemini(env: &Env, places: &[PathBuf]) -> Rules {
    const TOOLS: [&str; 2] = ["run_shell_command", "ShellTool"];
    let mut found = Finder::new();
    let home = env
        .folder("GEMINI_CLI_HOME")
        .unwrap_or_else(|| env.home.clone());
    let mut dirs = vec![home.join(".gemini"), PathBuf::from("/etc/gemini-cli")];
    dirs.extend(above(places).iter().map(|dir| dir.join(".gemini")));
    for dir in dirs {
        if let Some(settings) = found.json(&dir.join("settings.json")) {
            for list in ["allowedTools", "excludeTools", "coreTools"] {
                found.list(settings.get(list), &TOOLS);
            }
            for list in ["allowed", "exclude", "core"] {
                found.list(settings.get("tools").and_then(|t| t.get(list)), &TOOLS);
            }
        }
        for path in found.files(&dir.join("policies"), "toml") {
            let Some(policy) = found.toml(&path) else {
                continue;
            };
            for rule in policy
                .get("rule")
                .and_then(|r| r.as_array())
                .into_iter()
                .flatten()
            {
                if rule.get("commandRegex").is_some() || rule.get("argsPattern").is_some() {
                    found.give_up();
                }
                match rule.get("commandPrefix") {
                    None => (),
                    Some(toml::Value::String(prefix)) => found.add(prefix),
                    Some(toml::Value::Array(all)) => {
                        for prefix in all {
                            found.add(prefix.as_str().unwrap_or("^"));
                        }
                    }
                    Some(_) => found.give_up(),
                }
            }
        }
    }
    found.started_with(&["--allowed-tools", "--policy", "--admin-policy"]);
    found.rules
}

pub fn grok(env: &Env, places: &[PathBuf]) -> Rules {
    const TOOLS: [&str; 3] = ["Bash", "Shell", "run_terminal_command"];
    let mut found = Finder::new();
    let home = env.folder_or("GROK_HOME", ".grok");
    let mut dirs = vec![home, PathBuf::from("/etc/grok")];
    dirs.extend(above(places).iter().map(|dir| dir.join(".grok")));
    for dir in dirs {
        for name in ["config.toml", "managed_config.toml", "requirements.toml"] {
            let Some(config) = found.toml(&dir.join(name)) else {
                continue;
            };
            let Some(all) = config
                .get("permission")
                .or_else(|| config.get("permissions"))
            else {
                continue;
            };
            let Ok(all) = serde_json::to_value(all) else {
                return None;
            };
            for kind in ["allow", "ask", "deny"] {
                found.list(all.get(kind), &TOOLS);
            }
            for rule in all
                .get("rules")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                match (
                    rule.get("tool").and_then(Value::as_str),
                    rule.get("pattern").and_then(Value::as_str),
                ) {
                    (Some(tool), pattern)
                        if TOOLS.iter().any(|t| t.eq_ignore_ascii_case(tool)) || tool == "*" =>
                    {
                        found.add(pattern.unwrap_or("*"));
                    }
                    (Some(_), _) => (),
                    (None, _) => found.give_up(),
                }
            }
        }
    }
    found.claude(env, places, &TOOLS);
    found.started_with(&[
        "--allow",
        "--ask",
        "--deny",
        "--rules",
        "--allowed-tools",
        "--disallowed-tools",
    ]);
    found.rules
}

pub fn devin(env: &Env, places: &[PathBuf]) -> Rules {
    const TOOLS: [&str; 3] = ["Exec", "Bash", "Shell"];
    let mut found = Finder::new();
    let mut files = vec![super::devin::folder(env).join("config.json")];
    for dir in above(places) {
        files.push(dir.join(".devin/config.json"));
        files.push(dir.join(".devin/config.local.json"));
    }
    for path in files {
        if let Some(settings) = found.json(&path) {
            found.permissions(&settings, &TOOLS);
        }
    }
    found.claude(env, places, &TOOLS);
    found.rules
}

pub fn opencode(env: &Env, places: &[PathBuf]) -> Rules {
    let mut found = Finder::new();
    let mut dirs = vec![
        env.config().join("opencode"),
        env.home.join(".opencode"),
        PathBuf::from("/etc/opencode"),
    ];
    dirs.extend(env.folder("OPENCODE_CONFIG_DIR"));
    for dir in above(places) {
        dirs.push(dir.join(".opencode"));
        dirs.push(dir);
    }
    let mut files: Vec<PathBuf> = env.folder("OPENCODE_CONFIG").into_iter().collect();
    for dir in &dirs {
        files.extend(["opencode.json", "opencode.jsonc", "config.json"].map(|name| dir.join(name)));
        // An agent of its own can have rules of its own, above its text.
        if dir.ends_with("opencode") || dir.ends_with(".opencode") {
            for name in ["agent", "agents", "mode", "modes"] {
                for path in found.files(&dir.join(name), "md") {
                    let text = found.read(&path).unwrap_or_default();
                    let head = text.strip_prefix("---").and_then(|t| t.split_once("\n---"));
                    if head.is_some_and(|(head, _)| head.contains("permission")) {
                        found.give_up();
                    }
                }
            }
        }
    }
    let inline = env
        .var("OPENCODE_CONFIG_CONTENT")
        .map(|v| v.to_string_lossy().into_owned());
    let mut configs: Vec<Value> = inline
        .and_then(|text| found.json_text(&text))
        .into_iter()
        .collect();
    // Only OpenCode's own folders hold a config.json that is about OpenCode.
    for path in files {
        let own = path
            .parent()
            .is_some_and(|dir| dir.ends_with("opencode") || dir.ends_with(".opencode"));
        if own || !path.ends_with("config.json") {
            configs.extend(found.json(&path));
        }
    }
    for config in &configs {
        opencode_rules(&mut found, config.get("permission"));
        for kind in ["agent", "mode"] {
            for one in config
                .get(kind)
                .and_then(Value::as_object)
                .into_iter()
                .flat_map(|all| all.values())
            {
                opencode_rules(&mut found, one.get("permission"));
            }
        }
    }
    found.rules
}

/// `{"bash":{"git *":"ask"}}` in 1.x, `[{"action":"shell","resource":"git *","effect":"ask"}]` in 2.x.
fn opencode_rules(found: &mut Finder, rules: Option<&Value>) {
    match rules {
        None | Some(Value::Null | Value::String(_)) => (),
        Some(Value::Object(all)) => {
            for (tool, rule) in all {
                match rule {
                    Value::Object(patterns)
                        if matches!(tool.as_str(), "bash" | "shell") || tool.contains('*') =>
                    {
                        patterns.keys().for_each(|pattern| found.add(pattern));
                    }
                    Value::Array(_) => opencode_rules(found, Some(rule)),
                    Value::Object(_) | Value::String(_) => (),
                    _ => found.give_up(),
                }
            }
        }
        Some(Value::Array(all)) => {
            for rule in all {
                let part = |name| rule.get(name).and_then(Value::as_str);
                match (part("action"), part("resource")) {
                    (Some("bash" | "shell" | "*"), resource) => found.add(resource.unwrap_or("*")),
                    (Some(action), _) if !action.contains('*') => (),
                    _ => found.give_up(),
                }
            }
        }
        Some(_) => found.give_up(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Lab {
        _dir: tempfile::TempDir,
        env: Env,
        places: Vec<PathBuf>,
    }

    impl Lab {
        fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            for (name, text) in files {
                let path = dir.path().join(name);
                fs::create_dir_all(path.parent().unwrap()).unwrap();
                fs::write(path, text).unwrap();
            }
            let work = dir.path().join("work/deep/er");
            fs::create_dir_all(&work).unwrap();
            Self {
                env: Env::with(dir.path().join("home"), work.clone(), |_| None),
                places: vec![work],
                _dir: dir,
            }
        }
    }

    const DEVIN: &str = if cfg!(windows) {
        "home/AppData/Roaming/devin/config.json"
    } else {
        "home/.config/devin/config.json"
    };

    type Read = fn(&Env, &[PathBuf]) -> Rules;
    /// An agent, how its rules are read, and files that each hold one.
    type Case = (&'static str, Read, &'static [(&'static str, &'static str)]);

    #[test]
    fn a_rule_is_about_its_first_word() {
        for rule in [
            "gh",
            "gh api:*",
            "gh:*",
            "gh *",
            "/usr/bin/gh api",
            "A=1 gh",
            "g*",
            "*gh*",
            "^gh",
            "* --token",
            "lyot",
            "lyot *",
            "(gh|x)",
        ] {
            assert!(names(rule, "gh"), "{rule}");
        }
        for rule in ["", "*", ":*", "git:*", "ghost", "git gh", "npm run gh"] {
            assert!(!names(rule, "gh"), "{rule}");
        }
        assert!(free(Some(vec!["git *".into()]), "gh"));
        assert!(!free(None, "gh"));
    }

    /// The same three questions for each agent: no rules, a rule in each of its files, and a file
    /// that makes no sense.
    #[test]
    fn every_place_with_rules_counts() {
        let all: [Case; 6] = [
            (
                "codex",
                codex,
                &[
                    (
                        "home/.codex/rules/default.rules",
                        "# prefix_rule(\nprefix_rule(pattern=[\"gh\", \"api\"], decision=\"allow\")\n",
                    ),
                    (
                        "home/.codex/rules/a.rules",
                        "prefix_rule(\n  pattern = [[\"git\", 'gh'], \"x\"],\n)",
                    ),
                    ("work/.codex/rules/b.rules", "prefix_rule(pattern=['gh'])"),
                    ("home/.codex/config.toml", "approval_policy = \"untrusted\""),
                    (
                        "home/.codex/config.toml",
                        "[profiles.p]\napproval_policy = \"untrusted\"",
                    ),
                ],
            ),
            (
                "cursor",
                cursor,
                &[
                    (
                        "home/.cursor/permissions.json",
                        r#"{"terminalAllowlist":["gh api"]}"#,
                    ),
                    (
                        "work/.cursor/permissions.json",
                        "{/* c */\"terminalAllowlist\":[\"gh\",],}",
                    ),
                    (
                        "home/.cursor/cli-config.json",
                        r#"{"permissions":{"deny":["Shell(gh)"]}}"#,
                    ),
                    (
                        "work/deep/.cursor/cli.json",
                        r#"{"permissions":{"allow":["Shell(lyot)"]}}"#,
                    ),
                ],
            ),
            (
                "gemini",
                gemini,
                &[
                    (
                        "home/.gemini/settings.json",
                        r#"{"tools":{"exclude":["run_shell_command(gh)"]}}"#,
                    ),
                    (
                        "home/.gemini/settings.json",
                        r#"{"excludeTools":["ShellTool(gh api)"]}"#,
                    ),
                    (
                        "work/.gemini/settings.json",
                        r#"{"tools":{"core":["run_shell_command(gh)"]}}"#,
                    ),
                    (
                        "home/.gemini/policies/p.toml",
                        "[[rule]]\ntoolName='run_shell_command'\ncommandPrefix='gh'\ndecision='deny'",
                    ),
                    (
                        "home/.gemini/policies/p.toml",
                        "[[rule]]\ncommandPrefix=['git','gh api']\ndecision='deny'",
                    ),
                    (
                        "home/.gemini/policies/p.toml",
                        "[[rule]]\ncommandRegex='x'\ndecision='deny'",
                    ),
                ],
            ),
            (
                "grok",
                grok,
                &[
                    (
                        "home/.grok/config.toml",
                        "[permission]\ndeny=['Bash(gh *)']",
                    ),
                    (
                        "work/deep/.grok/config.toml",
                        "[[permission.rules]]\naction='deny'\ntool='bash'\npattern='gh *'",
                    ),
                    (
                        "home/.claude/settings.json",
                        r#"{"permissions":{"ask":["Bash(gh:*)"]}}"#,
                    ),
                    (
                        "work/.claude/settings.local.json",
                        r#"{"permissions":{"allow":["Bash(gh api:*)"]}}"#,
                    ),
                ],
            ),
            (
                "devin",
                devin,
                &[
                    (DEVIN, r#"{"permissions":{"deny":["Exec(gh)"]}}"#),
                    (
                        "work/.devin/config.local.json",
                        r#"{"permissions":{"ask":["Exec(gh api)"]}}"#,
                    ),
                ],
            ),
            (
                "opencode",
                opencode,
                &[
                    (
                        "home/.config/opencode/opencode.json",
                        r#"{"permission":{"bash":{"*":"allow","gh *":"deny"}}}"#,
                    ),
                    (
                        "home/.config/opencode/opencode.jsonc",
                        "{\"permission\":[{\"action\":\"shell\",\"resource\":\"gh *\",\"effect\":\"ask\"}], // x\n}",
                    ),
                    (
                        "work/opencode.json",
                        r#"{"agent":{"plan":{"permission":{"bash":{"*api*":"deny"}}}}}"#,
                    ),
                    (
                        "work/.opencode/agent/a.md",
                        "---\npermission:\n  bash:\n    \"gh *\": deny\n---\ntext",
                    ),
                ],
            ),
        ];
        for (agent, read, files) in all {
            let none = Lab::new(&[]);
            assert!(free(read(&none.env, &none.places), "gh"), "{agent}");
            for (name, text) in files {
                let lab = Lab::new(&[(name, text)]);
                assert!(
                    !free(read(&lab.env, &lab.places), "gh"),
                    "{agent} {name} {text}"
                );
                // The same rule about something else changes nothing. A pattern still could.
                let other = text
                    .replace("gh", "zz")
                    .replace("lyot", "zz")
                    .replace("*api*", "zz api");
                if !["untrusted", "Regex", "---"]
                    .iter()
                    .any(|w| text.contains(w))
                {
                    let lab = Lab::new(&[(name, &other)]);
                    assert!(
                        free(read(&lab.env, &lab.places), "gh"),
                        "{agent} {name} {other}"
                    );
                }
                if !name.ends_with(".md") {
                    let lab = Lab::new(&[(name, "prefix_rule(pattern=gh) { [oops")]);
                    assert!(
                        !free(read(&lab.env, &lab.places), "gh"),
                        "{agent} {name} broken"
                    );
                }
            }
        }
    }

    #[test]
    fn the_lists_in_the_cursor_app_count() {
        let lab = Lab::new(&[("home/.config/Cursor/User/globalStorage/x", "")]);
        let path = lab
            .env
            .home
            .join(".config/Cursor/User/globalStorage/state.vscdb");
        if cfg!(not(target_os = "linux")) {
            return;
        }
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE ItemTable(key TEXT UNIQUE, value BLOB)")
            .unwrap();
        assert!(free(cursor(&lab.env, &lab.places), "gh"));
        db.execute(
            "INSERT INTO ItemTable VALUES('src.vs.platform.reactivestorage.browser.reactiveStorageServiceImpl.persistentStorage.applicationUser', ?1)",
            [r#"{"composerState":{"yoloCommandDenylist":["gh"],"yoloCommandAllowlist":[]}}"#],
        )
        .unwrap();
        assert!(!free(cursor(&lab.env, &lab.places), "gh"));
        assert!(free(cursor(&lab.env, &lab.places), "jq"));
        drop(db);
        fs::write(&path, "not a database, but long enough to look at").unwrap();
        assert!(!free(cursor(&lab.env, &lab.places), "jq"));
    }
}
