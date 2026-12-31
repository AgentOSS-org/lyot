//! Claude Code. A hook can replace the result of any tool after it ran, so nothing runs in another
//! way than before.
use super::{
    Harness, Phase, Setup, Way,
    env::Env,
    event::{Call, NOT_OURS},
    guard::{Pass, Response, Seen, source},
    hooks::{Layout, Slot, USUAL},
};
use crate::{engine, read_file, store::Store};
use serde_json::{Map, Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

static HOOKS: Layout = Layout {
    slots: &[Slot {
        event: "PostToolUse",
        matcher: "Bash|PowerShell|mcp__.*",
        phase: Phase::Post,
        timeout: 10,
    }],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "claude",
    name: "Claude Code",
    shell: Way::ReplaceAfter,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    traces: |env| vec![folder(env)],
    programs: &["claude"],
    file: |env, project| {
        if project {
            env.cwd.join(".claude/settings.local.json")
        } else {
            folder(env).join("settings.json")
        }
    },
    skill: |env, project| {
        if project {
            env.cwd.join(".claude")
        } else {
            folder(env)
        }
        .join("skills/lyot/SKILL.md")
    },
    answer,
    rules: None,
    evidence: "run in Claude Code 2.1 with a stub model",
    limits: "Read and WebFetch are not covered",
    next: "Start a new Claude Code session.",
};

fn folder(env: &Env) -> PathBuf {
    env.folder_or("CLAUDE_CONFIG_DIR", ".claude")
}

/// The settings of other profiles in the home folder, such as ~/.claude-work.
pub fn profiles(env: &Env) -> Vec<PathBuf> {
    let list = fs::read_dir(&env.home).into_iter().flatten().flatten();
    let named = list.filter(|entry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name == ".claude" || name.starts_with(".claude-")
    });
    let mut all: Vec<PathBuf> = named
        .map(|entry| entry.path())
        .filter(|dir| *dir != folder(env))
        .filter(|dir| dir.join("settings.json").is_file() || dir.join("projects").is_dir())
        .map(|dir| dir.join("settings.json"))
        .collect();
    all.sort();
    all
}

fn is_shell(tool: &str) -> bool {
    matches!(tool, "Bash" | "PowerShell")
}

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase != Phase::Post || call.text(&["hook_event_name"]) != Some("PostToolUse") {
        return Err(NOT_OURS);
    }
    let tool = call.tool();
    let response = call.get(&["tool_response"]).ok_or("It has no result.")?;
    let changed = if let Some(source) = route(call) {
        call.foreign(call.command().filter(|_| is_shell(tool)))?;
        routed(call, &source, response)?
    } else if is_shell(tool) {
        call.foreign(call.command())?;
        shell(call, response)?
    } else if tool.starts_with("mcp__") {
        match response
            .as_str()
            .and_then(|text| Some((text, moved(text)?)))
        {
            Some((text, path)) => oversized(call, text, &path)?,
            None => call
                .guard
                .blocks(&source(tool, None), response, &Seen::All)?,
        }
    } else {
        return Err(NOT_OURS);
    };
    Ok(
        json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "updatedToolOutput": changed}}),
    )
}

/// What a shell command printed. If Claude Code had to put it in a file, `text` is all of it.
#[derive(Debug)]
struct Printed {
    text: String,
    file: Option<PathBuf>,
    seen: Seen,
    /// The result without its output, and without the pointer to the file.
    rest: Map<String, Value>,
}

impl Printed {
    fn read(response: &Value) -> Result<Self, Pass> {
        let mut rest = response
            .as_object()
            .ok_or("It has an unknown shape.")?
            .clone();
        let stdout = rest
            .get("stdout")
            .and_then(Value::as_str)
            .ok_or("It has no output.")?
            .to_owned();
        let set = |name| rest.get(name).and_then(Value::as_bool) == Some(true);
        if set("interrupted")
            || set("isImage")
            || rest.get("backgroundTaskId").is_some_and(|v| !v.is_null())
        {
            return Err("It is no complete text.");
        }
        let path = rest.remove("persistedOutputPath");
        let size = rest.remove("persistedOutputSize").and_then(|v| v.as_u64());
        let Some(path) = path.as_ref().and_then(Value::as_str).map(PathBuf::from) else {
            return Ok(Self {
                text: stdout,
                file: None,
                seen: Seen::All,
                rest,
            });
        };
        let changed = "The file with the result is not what it should be.";
        let meta = fs::symlink_metadata(&path).map_err(|_| changed)?;
        if !meta.is_file()
            || meta.len() > engine::INPUT_LIMIT as u64
            || size.is_some_and(|size| size != meta.len())
        {
            return Err(changed);
        }
        let text = read_file(&path).map_err(|_| changed)?;
        if !text.starts_with(stdout.trim_end()) {
            return Err(changed);
        }
        let seen = Seen::Preview(pointer(&text, &path));
        Ok(Self {
            text,
            file: Some(path),
            seen,
            rest,
        })
    }

    fn with(self, stdout: String) -> Value {
        let mut all = self.rest;
        all.insert("stdout".into(), stdout.into());
        Value::Object(all)
    }
}

/// What Claude Code shows of a result that it put in a file: this, and nothing more. Savings can
/// only count from here.
fn pointer(text: &str, path: &Path) -> String {
    const SHOWN: usize = 2000;
    let size = text.len() as f64;
    let size = if size < 1024.0 * 1024.0 {
        format!("{:.1}KB", size / 1024.0)
    } else {
        format!("{:.1}MB", size / 1024.0 / 1024.0)
    };
    let preview: String = text.chars().take(SHOWN).collect();
    // It ends at a line if there is one in the second half.
    let end = preview
        .rfind('\n')
        .filter(|at| *at > SHOWN / 2)
        .unwrap_or(preview.len());
    format!(
        "<persisted-output>\nOutput too large ({size}). Full output saved to: {}\n\nPreview (first 2KB):\n{}\n...\n</persisted-output>",
        path.display(),
        &preview[..end]
    )
}

fn shell(call: &Call<'_>, response: &Value) -> Result<Value, Pass> {
    let printed = Printed::read(response)?;
    let card = call.guard.card(&Response {
        source: &source(call.tool(), call.command()),
        text: &printed.text,
        seen: printed.seen.clone(),
        file: printed.file.as_deref(),
        spare: None,
    })?;
    Ok(printed.with(card))
}

/// Where Claude Code put the result of an MCP tool that was too long to show.
fn moved(text: &str) -> Option<PathBuf> {
    let rest = text.strip_prefix("Error: result (")?;
    let (_, rest) = rest.split_once("exceeds maximum allowed tokens")?;
    let (_, rest) = rest.split_once("saved to ")?;
    let path = rest.lines().next()?.trim().trim_end_matches('.');
    Some(PathBuf::from(path))
}

/// Without a card the agent would read that file in pieces. The path comes from the text of a tool,
/// so it only counts inside the folder where Claude Code keeps such files.
fn oversized(call: &Call<'_>, notice: &str, path: &Path) -> Result<Value, Pass> {
    let elsewhere = "The file with the result is not where it should be.";
    let real = fs::canonicalize(path).map_err(|_| elsewhere)?;
    let inside = real
        .parent()
        .is_some_and(|dir| dir.ends_with("tool-results"));
    let plain = fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && m.len() <= engine::INPUT_LIMIT as u64);
    if !path.is_absolute() || !inside || !plain {
        return Err(elsewhere);
    }
    let saved = read_file(path).map_err(|_| elsewhere)?;
    let source = source(call.tool(), None);
    let seen = Seen::Notice(notice.to_owned());
    // Either the text itself, or the list of blocks that it came in.
    let blocks: Option<Vec<Value>> =
        serde_json::from_str(&saved)
            .ok()
            .filter(|all: &Vec<Value>| {
                let text = |b: &Value| {
                    b.get("type").and_then(Value::as_str) == Some("text")
                        && b.get("text").is_some_and(Value::is_string)
                };
                !all.is_empty() && all.iter().all(text)
            });
    match blocks.as_deref() {
        Some([block]) => {
            let text = block["text"].as_str().unwrap_or_default();
            let response = Response {
                source: &source,
                text,
                seen,
                file: None,
                spare: None,
            };
            call.guard.card(&response).map(Value::from)
        }
        Some(_) => Err("It is in several parts."),
        None => {
            let response = Response {
                source: &source,
                text: &saved,
                seen,
                file: Some(path),
                spare: None,
            };
            call.guard.card(&response).map(Value::from)
        }
    }
}

/// LYOT_ROUTES names a saved filter for a tool, or for one exact shell command.
fn route(call: &Call<'_>) -> Option<String> {
    let routes: Value = serde_json::from_str(&std::env::var("LYOT_ROUTES").ok()?).ok()?;
    let entry = routes.get(call.tool())?;
    if is_shell(call.tool()) {
        entry.get(call.command()?)?.as_str().map(str::to_owned)
    } else if call.tool().starts_with("mcp__") {
        entry.as_str().map(str::to_owned)
    } else {
        None
    }
}

/// Apply that filter in place of a card.
fn routed(call: &Call<'_>, source: &str, response: &Value) -> Result<Value, Pass> {
    let one = |text: &str| -> Result<String, Pass> {
        let closed = "The saved filter could not be used.";
        let db = Store::open_in_hook(&call.guard.workspace).map_err(|_| closed)?;
        let snapshot = db.snapshot(source).map_err(|_| closed)?;
        let stamp = snapshot.stamp();
        let profile = snapshot.profile.map(|n| n.profile).unwrap_or_default();
        let hours = std::env::var("LYOT_CACHE_HOURS")
            .ok()
            .and_then(|v| v.parse().ok())
            .filter(|h| *h <= 720);
        let shape = snapshot.guard.as_ref().map(|g| &g.shape);
        let (out, _) = engine::present(text, &profile, shape, false).map_err(|_| closed)?;
        let _ = db.record_checked(
            source,
            text,
            &out,
            &profile,
            Some(hours.unwrap_or(0)),
            stamp,
        );
        if out.text == text {
            Err("The saved filter changes nothing.")
        } else {
            Ok(out.text)
        }
    };
    if is_shell(call.tool()) {
        let printed = Printed::read(response)?;
        let text = one(&printed.text)?;
        return Ok(printed.with(text));
    }
    match response {
        Value::String(text) if moved(text).is_none() => one(text).map(Value::from),
        Value::Array(all) => match all.as_slice() {
            [block] if block.get("type").is_some_and(|t| t == "text") => {
                let mut block = block.clone();
                block["text"] = one(block["text"].as_str().unwrap_or_default())?.into();
                Ok(json!([block]))
            }
            _ => Err("It is in several parts."),
        },
        _ => Err("It has an unknown shape."),
    }
}
