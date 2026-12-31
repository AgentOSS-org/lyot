//! OpenCode 1.x and 2.x, with one plugin for both.
use super::{
    Harness, Phase, Setup, Way,
    env::Env,
    event::Call,
    guard::{Pass, Response, Seen, source},
    policy,
};
use crate::engine;
use serde_json::{Value, json};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub static HARNESS: Harness = Harness {
    id: "opencode",
    name: "OpenCode",
    shell: Way::RewriteBefore,
    mcp: Way::ReplaceAfter,
    setup: Setup::Plugin {
        version: "1",
        code: concat!(
            include_str!("../../assets/plugins/ask.js"),
            include_str!("../../assets/plugins/opencode.js")
        ),
    },
    traces: |env| vec![folder(env), env.home.join(".opencode")],
    programs: &["opencode"],
    file: |env, project| {
        if project {
            env.cwd.join(".opencode")
        } else {
            folder(env)
        }
        .join("plugins/lyot.js")
    },
    skill: super::shared_skill,
    answer,
    rules: Some(policy::opencode),
    evidence: "vendor source of 1.18 and 2.6, tested with sample events and a stub host",
    limits: "commands that a rule names stay as they are until they are done, and 1.x needs 1.18.29 or newer",
    next: "Restart OpenCode.",
};

fn folder(env: &Env) -> PathBuf {
    env.config().join("opencode")
}

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    let shell = matches!(call.tool(), "bash" | "shell");
    if call.phase == Phase::Pre {
        return Ok(json!({"command": call.rewritten()?}));
    }
    let command = call.command().filter(|_| shell);
    call.foreign(command)?;
    let source = source(call.tool(), command);
    let text = call.text(&["text"]).ok_or("It has no text.")?;
    if call.get(&["truncated"]) != Some(&Value::Bool(true)) {
        return Ok(json!({"text": call.guard.framed(&source, text, Seen::All)?}));
    }
    // OpenCode cut the text and has all of it in a file, in a folder that it uses for nothing else.
    let path = Path::new(
        call.text(&["path"])
            .ok_or("OpenCode already cut this result.")?,
    );
    let known = path.is_absolute()
        && path
            .parent()
            .is_some_and(|dir| dir.ends_with("tool-output"));
    let plain = fs::symlink_metadata(path)
        .is_ok_and(|m| m.is_file() && m.len() <= engine::INPUT_LIMIT as u64);
    if !known || !plain {
        return Err("The file with the result is not where it should be.");
    }
    let all = fs::read_to_string(path).map_err(|_| "Unable to read the file with the result.")?;
    let response = Response {
        source: &source,
        text: &all,
        seen: Seen::Preview(text.to_owned()),
        file: Some(path),
    };
    Ok(json!({"text": call.guard.card(&response)?}))
}
