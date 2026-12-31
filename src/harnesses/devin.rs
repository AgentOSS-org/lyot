//! Devin in the terminal and Devin Local. A hook can change a command, but no result.
use super::{
    Harness, Phase, Setup, Way,
    env::Env,
    event::{Call, NOT_OURS},
    guard::Pass,
    hooks::{Layout, Slot, USUAL},
    policy,
};
use serde_json::{Value, json};
use std::path::PathBuf;

const SLOTS: &[Slot] = &[Slot {
    event: "PreToolUse",
    matcher: "^exec$",
    phase: Phase::Pre,
    timeout: 5,
}];

static USER: Layout = Layout {
    slots: SLOTS,
    ..USUAL
};
/// In a project the whole file is the object with the events.
static PROJECT: Layout = Layout {
    inside: &[],
    slots: SLOTS,
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "devin",
    name: "Devin",
    shell: Way::RewriteBefore,
    mcp: Way::Guidance,
    setup: Setup::Hooks {
        user: &USER,
        project: &PROJECT,
    },
    traces: |env| vec![folder(env)],
    programs: &["devin"],
    file: |env, project| {
        if project {
            env.cwd.join(".devin/hooks.v1.json")
        } else {
            folder(env).join("config.json")
        }
    },
    skill: super::shared_skill,
    answer,
    rules: Some(policy::devin),
    evidence: "vendor docs, tested with sample events",
    limits: "commands that a rule names stay as they are, and no hook can shorten the result of an MCP tool",
    next: "Start a new Devin session.",
};

pub fn folder(env: &Env) -> PathBuf {
    if cfg!(windows) {
        env.folder_or("APPDATA", "AppData/Roaming").join("devin")
    } else {
        env.config().join("devin")
    }
}

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase != Phase::Pre || !call.is(&["PreToolUse"]) || call.tool() != "exec" {
        return Err(NOT_OURS);
    }
    let command = call.rewritten()?;
    Ok(
        json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "updatedInput": {"command": command}}}),
    )
}
