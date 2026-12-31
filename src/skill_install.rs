//! `lyot skill install`, `uninstall` and `status`. Copies the built-in guide to the folders where
//! agents look for skills. Nothing is downloaded.
use crate::harnesses::{
    self, Harness,
    env::{Env, home},
};
use clap::{Args, Subcommand, ValueEnum};
use lyot::engine;
use rand::{RngCore, rngs::OsRng};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

/// Digests of every guide Lyot has published, so an old copy can be told from an edited one.
/// Add the new digest when the guide changes. Never remove one.
const PUBLISHED: &[&str] = &[
    "f683686e998e813ce519272eeca3ace17f21073f6f9f5eb1625ae58448340c55", // 0.1.0
    "dd96c932b7eff5856b9d9977044191ce5e5258c90a2f23fc2717d5940f0dede4",
    "6669be711b1c6b1e2427902d27eadf8762f7078504c3d8d2acf0e0c380a590e8", // 0.1.1
    "c6f3eb5b97d247ef0d87b5e0887d62dd987fdedc953094c5abb66fa6de566c7d",
    "3c85cc9d94496ad7ca24e58cdba3140bb0265a989bf93b6dff12297768fd86a6",
    "3a20369f27f535916b08e4c6ccb7ae6974912a8b5de5734daa2a17af75e5b21c",
    "d68125b0ad3eaeb90375b5c26417f92a7b5eda947571264631809499f822d3e7", // 0.1.2 to 0.1.4
    "37f568a9563f65d3c981cba82ff507a3a0261593c2549802d2a74ae2945d49ac",
    "12429d282fd16ccc75136a877a9e03a91a7d9d5463b104d6506f0ac9b4faf99c", // 0.1.5
    "51c40e5a13e6e7ba4dab6fde92fa46483335e15811875218215e488906d57c89",
    "bce15dccd6c5ca49325ed55e4cbc2fcb70590b9201f6009351c3b51008f48e4a", // 0.1.6
    "2e336cac5fd9704f9832325cc0d5f0a3965a0b9776d67088bf9016e06c9f2a08", // 0.2.0-pre
    "ef6c7a0de71dfd1b2923aa0464d6d93408944c21518baeac61d8dcb2d89c3115", // 0.2.0
];
/// Far above any guide. A larger file is somebody's own.
const LIMIT: u64 = 1024 * 1024;

#[derive(Debug, Subcommand)]
pub enum Command {
    /// Put the skill where your agents look for it. Run it again after an update.
    #[command(
        after_help = "Without --agent it installs for Claude Code and for agents that read
~/.agents/skills, plus Antigravity if ~/.gemini exists. It uses the copy built
into lyot and never replaces a file you edited unless you add --force.
  lyot skill install --agent claude,codex
  lyot skill install --project    # this folder only, to commit for a team"
    )]
    Install(Change),
    /// Remove the skill. Other skills stay.
    Uninstall(Change),
    /// Show where the skill is installed and whether it is current.
    Status(Place),
}

#[derive(Debug, Args)]
pub struct Change {
    #[command(flatten)]
    place: Place,
    /// Show what would change without changing it.
    #[arg(long)]
    dry_run: bool,
    /// Also replace or remove a file that was edited.
    #[arg(long)]
    force: bool,
}

#[derive(Debug, Args)]
pub struct Place {
    /// Choose agents, separated by commas.
    #[arg(long, value_enum, value_delimiter = ',', value_name = "AGENT")]
    agent: Vec<Agent>,
    /// Use the current folder instead of your home folder.
    #[arg(long)]
    project: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
enum Agent {
    Claude,
    Codex,
    Opencode,
    Cursor,
    Gemini,
    Antigravity,
    All,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum State {
    Installed,
    Outdated,
    Customized,
    Absent,
    /// A link, or something else that is not a plain file in a plain folder.
    Blocked,
}

impl State {
    const fn name(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Outdated => "outdated",
            Self::Customized => "customized",
            Self::Absent => "absent",
            Self::Blocked => "blocked",
        }
    }
}

#[derive(Debug, Serialize)]
struct Target {
    #[serde(serialize_with = "readable")]
    path: PathBuf,
    /// Who reads this folder.
    agents: &'static str,
    state: State,
    /// What the command did, or would do in a dry run.
    #[serde(skip_serializing_if = "Option::is_none")]
    action: Option<&'static str>,
}

const CLAUDE: (&str, &str) = (".claude/skills", "Claude Code");
const AGENTS: (&str, &str) = (".agents/skills", "Codex, OpenCode, Cursor, Gemini CLI");
const SHARED: (&str, &str) = (
    ".agents/skills",
    "Codex, OpenCode, Cursor, Gemini CLI, Antigravity",
);
const ANTIGRAVITY: (&str, &str) = (".gemini/config/skills", "Antigravity");

/// Where a folder for skills begins. Claude Code can keep all of its own somewhere else.
fn root(base: &Path, folder: &'static str, project: bool) -> (PathBuf, &'static str) {
    match env::var_os("CLAUDE_CONFIG_DIR")
        .filter(|dir| !dir.is_empty() && !project && folder == CLAUDE.0)
    {
        Some(dir) => (base.join(dir), "skills"),
        None => (base.to_owned(), folder),
    }
}

/// The folders for the chosen agents, each one once.
fn folders(place: &Place, base: &Path) -> Vec<(&'static str, &'static str)> {
    let picked = |agent| place.agent.contains(&agent) || place.agent.contains(&Agent::All);
    let default = place.agent.is_empty();
    let shared = [Agent::Codex, Agent::Opencode, Agent::Cursor, Agent::Gemini]
        .into_iter()
        .any(picked);
    let mut found = Vec::new();
    if default || picked(Agent::Claude) {
        found.push(CLAUDE);
    }
    if place.project {
        if default || shared || picked(Agent::Antigravity) {
            found.push(SHARED);
        }
        return found;
    }
    if default || shared {
        found.push(AGENTS);
    }
    if picked(Agent::Antigravity) || (default && base.join(".gemini").is_dir()) {
        found.push(ANTIGRAVITY);
    }
    found
}

/// A path for people. A folder that came with a project can have a name that would change the
/// screen, or one that is not text.
fn shown(path: &Path) -> String {
    let mut text = String::new();
    for c in path.to_string_lossy().chars() {
        if engine::unsafe_char(c) {
            text.extend(c.escape_unicode());
        } else {
            text.push(c);
        }
    }
    text
}

/// JSON escapes what it has to itself. Only a name that is not text needs help.
fn readable<S: serde::Serializer>(path: &Path, to: S) -> Result<S::Ok, S::Error> {
    to.serialize_str(&path.to_string_lossy())
}

/// The guide with the line ends it has in the repository. A Windows checkout can change them.
fn plain(text: &str) -> String {
    text.replace("\r\n", "\n")
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn published(text: &str) -> bool {
    let digest = hex(&Sha256::digest(plain(text)));
    PUBLISHED.contains(&digest.as_str())
}

fn unreadable(path: &Path) -> String {
    format!(
        "Unable to read a skill folder. Nothing changed.\nCheck {}",
        shown(path)
    )
}

/// Look at one place without following a link in the skill's own folder. A project can come from
/// somebody else, so there every folder below it counts. At home a linked ~/.claude is your choice.
fn inspect(base: &Path, folder: &str, guide: &str, project: bool) -> Result<State, String> {
    let mut path = base.to_owned();
    let parts: Vec<_> = folder.split('/').chain(["lyot"]).collect();
    for (at, part) in parts.iter().enumerate() {
        path.push(part);
        let own = project || at + 1 == parts.len();
        let meta = if own {
            fs::symlink_metadata(&path)
        } else {
            fs::metadata(&path)
        };
        match meta {
            Ok(m) if m.is_dir() => {}
            Ok(_) => return Ok(State::Blocked),
            // A link that leads nowhere is still in the way.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Ok(if fs::symlink_metadata(&path).is_ok() {
                    State::Blocked
                } else {
                    State::Absent
                });
            }
            Err(_) => return Err(unreadable(&path)),
        }
    }
    path.push("SKILL.md");
    judge(&path, guide)
}

/// What the file itself is.
fn judge(path: &Path, guide: &str) -> Result<State, String> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => {}
        Ok(_) => return Ok(State::Blocked),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(State::Absent),
        Err(_) => return Err(unreadable(path)),
    }
    let mut data = Vec::new();
    fs::File::open(path)
        .and_then(|f| f.take(LIMIT).read_to_end(&mut data))
        .map_err(|_| unreadable(path))?;
    Ok(match std::str::from_utf8(&data) {
        Ok(text) if plain(text) == guide => State::Installed,
        Ok(text) if published(text) => State::Outdated,
        _ => State::Customized,
    })
}

/// The same for one file that `lyot init` chose. Below `project` no link counts, as above.
fn state_at(path: &Path, project: Option<&Path>) -> Result<State, String> {
    let mut own = path.parent().filter(|dir| dir.ends_with("lyot"));
    if let Some(base) = project {
        own = path.parent();
        while let Some(dir) = own.filter(|dir| *dir != base) {
            if fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir()) {
                return Ok(State::Blocked);
            }
            own = dir.parent();
        }
    } else if own.is_some_and(|dir| fs::symlink_metadata(dir).is_ok_and(|m| !m.is_dir())) {
        return Ok(State::Blocked);
    }
    judge(path, &plain(crate::GUIDE))
}

/// What is at this place now.
pub fn look(path: &Path, project: Option<&Path>) -> &'static str {
    state_at(path, project).map_or("blocked", State::name)
}

fn changed(path: &Path) -> String {
    format!(
        "Unable to change a skill file. Check that you can write to {}",
        shown(path)
    )
}

/// Put the guide there, unless somebody edited it.
pub fn put(path: &Path, project: Option<&Path>, dry: bool) -> Result<&'static str, String> {
    let action = match state_at(path, project)? {
        State::Installed => return Ok(if dry { "would_keep" } else { "kept" }),
        State::Customized => return Ok("customized"),
        State::Blocked => return Err(blocked(path)),
        State::Absent if dry => "would_install",
        State::Absent => "installed",
        State::Outdated if dry => "would_update",
        State::Outdated => "updated",
    };
    if !dry {
        write(path, &plain(crate::GUIDE)).map_err(|_| changed(path))?;
    }
    Ok(action)
}

/// Take the guide away, unless somebody edited it.
pub fn take(path: &Path, project: Option<&Path>, dry: bool) -> Result<&'static str, String> {
    match state_at(path, project)? {
        State::Absent => Ok(if dry { "would_skip" } else { "absent" }),
        State::Customized => Ok("customized"),
        State::Blocked => Err(blocked(path)),
        State::Installed | State::Outdated if dry => Ok("would_remove"),
        State::Installed | State::Outdated => {
            fs::remove_file(path).map_err(|_| changed(path))?;
            if let Some(dir) = path.parent().filter(|dir| dir.ends_with("lyot")) {
                let _ = fs::remove_dir(dir);
            }
            Ok("removed")
        }
    }
}

fn blocked(path: &Path) -> String {
    format!(
        "{} is a link or not a plain file. Move it away first.",
        shown(path)
    )
}

/// Write beside the old file, then swap. A reader sees the old guide or the new one, never half.
fn write(path: &Path, guide: &str) -> io::Result<()> {
    let dir = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(dir)?;
    let mut random = [0; 8];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| io::ErrorKind::Other)?;
    let temporary = dir.join(format!(".SKILL.md.{:016x}", u64::from_ne_bytes(random)));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&temporary)?;
    let done = file
        .write_all(guide.as_bytes())
        .and_then(|()| file.sync_all());
    drop(file);
    let done = done.and_then(|()| fs::rename(&temporary, path));
    if done.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    done
}

fn remove(path: &Path) -> io::Result<()> {
    fs::remove_file(path)?;
    // Only when empty. Anything else in there is not ours.
    if let Some(dir) = path.parent() {
        let _ = fs::remove_dir(dir);
    }
    Ok(())
}

/// The first line names no path, because the exit code depends on its words.
fn refuse(first: &str, targets: &[Target], state: State, hint: &str) -> Result<(), String> {
    let paths: Vec<_> = targets
        .iter()
        .filter(|t| t.state == state)
        .map(|t| format!("  {}", shown(&t.path)))
        .collect();
    if paths.is_empty() {
        return Ok(());
    }
    Err(format!("{first}\n{}\n{hint}", paths.join("\n")))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summary {
    Installed,
    Outdated,
    Customized,
    Absent,
    Blocked,
}

impl Summary {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Installed => "installed",
            Self::Outdated => "outdated",
            Self::Customized => "customized",
            Self::Absent => "absent",
            Self::Blocked => "blocked",
        }
    }
}

/// Inspect user-level skill folders without writing anything.
pub fn summary(guide: &str) -> Result<Summary, String> {
    let guide = plain(guide);
    let base = home()?;
    let place = Place {
        agent: Vec::new(),
        project: false,
    };
    let mut states = Vec::new();
    for (folder, _) in folders(&place, &base) {
        let (base, folder) = root(&base, folder, false);
        states.push(inspect(&base, folder, &guide, false)?);
    }
    if states.contains(&State::Blocked) {
        Ok(Summary::Blocked)
    } else if states.contains(&State::Customized) {
        Ok(Summary::Customized)
    } else if !states.is_empty() && states.iter().all(|s| *s == State::Installed) {
        Ok(Summary::Installed)
    } else if states
        .iter()
        .any(|s| matches!(s, State::Installed | State::Outdated))
    {
        Ok(Summary::Outdated)
    } else {
        Ok(Summary::Absent)
    }
}

/// The agents whose folders are in this home. Changes nothing.
pub fn detected_agents() -> Vec<&'static str> {
    Env::real().map_or_else(
        |_| Vec::new(),
        |env| {
            let here = |h: &&Harness| (h.traces)(&env).iter().any(|path| path.exists());
            harnesses::ALL
                .into_iter()
                .filter(here)
                .map(|h| h.name)
                .collect()
        },
    )
}

/// Install or uninstall user-level agent skills safely (never overwrites user edits).
pub fn set_enabled(enable: bool, guide: &str) -> Result<Summary, String> {
    let change = Change {
        place: Place {
            agent: Vec::new(),
            project: false,
        },
        dry_run: false,
        force: false,
    };
    let cmd = if enable {
        Command::Install(change)
    } else {
        Command::Uninstall(change)
    };
    execute(&cmd, guide, true)?;
    summary(guide)
}

pub fn execute(command: &Command, guide: &str, machine: bool) -> Result<String, String> {
    let guide = plain(guide);
    let (name, place, change) = match command {
        Command::Install(c) => ("install", &c.place, Some(c)),
        Command::Uninstall(c) => ("uninstall", &c.place, Some(c)),
        Command::Status(place) => ("status", place, None),
    };
    let base = if place.project {
        env::current_dir().map_err(|_| "Unable to open the current folder.")?
    } else {
        home()?
    };
    let mut targets = Vec::new();
    for (folder, agents) in folders(place, &base) {
        let (base, folder) = root(&base, folder, place.project);
        let mut path = base.clone();
        path.extend(folder.split('/').chain(["lyot", "SKILL.md"]));
        targets.push(Target {
            path,
            agents,
            state: inspect(&base, folder, &guide, place.project)?,
            action: None,
        });
    }
    let mut dry = false;
    if let Some(change) = change {
        dry = change.dry_run;
        // Check every place first, so a refusal leaves all of them as they were.
        refuse(
            "A skill path is a link or not a plain file. Nothing changed.",
            &targets,
            State::Blocked,
            "Move it away, or choose other agents with --agent.",
        )?;
        if !change.force {
            refuse(
                "This skill was edited or comes from another version. Nothing changed.",
                &targets,
                State::Customized,
                if name == "install" {
                    "Add --force to replace it with the built-in skill. The edits are lost."
                } else {
                    "Add --force to remove it anyway. The edits are lost."
                },
            )?;
        }
        for target in &mut targets {
            apply(target, name == "install", &guide, dry)?;
        }
    }
    if machine {
        let mut out = serde_json::json!({"command":name,"project":place.project,"targets":targets});
        if change.is_some() {
            out["dry_run"] = dry.into();
        }
        return Ok(out.to_string());
    }
    Ok(describe(&targets, name, dry))
}

fn apply(target: &mut Target, install: bool, guide: &str, dry: bool) -> Result<(), String> {
    let action = match (install, target.state) {
        (true, State::Absent) => "installed",
        (true, State::Installed) => "unchanged",
        (true, State::Outdated) => "updated",
        (true, _) => "replaced",
        (false, State::Absent) => "absent",
        (false, _) => "removed",
    };
    // Nothing happens in a dry run, so never say that it did.
    target.action = Some(match action {
        _ if !dry => action,
        "installed" => "would_install",
        "updated" => "would_update",
        "replaced" => "would_replace",
        "unchanged" => "would_keep",
        "removed" => "would_remove",
        _ => action,
    });
    if dry || matches!(action, "unchanged" | "absent") {
        return Ok(());
    }
    let done = if install {
        write(&target.path, guide)
    } else {
        match remove(&target.path) {
            // Two of the folders can be one, through a link in the home folder.
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            done => done,
        }
    };
    done.map_err(|_| {
        format!(
            "Unable to change a skill file. Places before it are done.\nCheck that you can write to {}",
            shown(&target.path)
        )
    })?;
    target.state = if install {
        State::Installed
    } else {
        State::Absent
    };
    Ok(())
}

fn describe(targets: &[Target], name: &str, dry: bool) -> String {
    let mut lines = Vec::new();
    for t in targets {
        let word = t.action.unwrap_or(t.state.name());
        let word = word.replace('_', " ");
        let width = if dry { 13 } else { 10 };
        lines.push(format!(
            "{word:<width$}  {}  ({})",
            shown(&t.path),
            t.agents
        ));
    }
    if dry {
        lines.push("Dry run. Nothing changed.".into());
    } else if targets
        .iter()
        .any(|t| matches!(t.action, Some("installed" | "updated" | "replaced")))
    {
        lines.push("Start a new agent session to use it.".into());
    } else if name == "status" {
        if targets.iter().any(|t| t.state == State::Outdated) {
            lines.push("Bring it up to date with lyot skill install.".into());
        } else if targets.iter().all(|t| t.state == State::Absent) {
            lines.push("Add it with lyot skill install.".into());
        }
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_guide_is_in_the_published_list() {
        let digest = hex(&Sha256::digest(plain(crate::GUIDE)));
        assert!(
            published(crate::GUIDE),
            "SKILL.md changed. Add its digest to PUBLISHED, or the next version takes this one for an edited file: {digest}"
        );
    }

    /// Agents pay for every word of it each time they load it.
    #[test]
    fn the_guide_stays_short() {
        let count = engine::tokens(crate::GUIDE, "o200k_base").unwrap();
        assert!(count <= 430, "{count} tokens");
    }

    #[test]
    fn published_guides_are_known_with_either_line_end() {
        assert!(published(&plain(crate::GUIDE).replace('\n', "\r\n")));
        assert!(!published(&format!("{}\nMy own note.\n", crate::GUIDE)));
    }
}
