//! Antigravity. Hooks have names there, so Lyot's are all under one key of its own.
use super::{
    Harness, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    guard::{Pass, Seen, USUAL_CUT, source},
    hooks::{Layout, Slot, USUAL},
};
use serde_json::{Value, json};

static HOOKS: Layout = Layout {
    inside: &["lyot"],
    slots: &[Slot {
        event: "PostToolUse",
        matcher: "run_command|call_mcp_tool|mcp_.*",
        phase: Phase::Post,
        timeout: 10,
    }],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "antigravity",
    name: "Antigravity",
    shell: Way::ReplaceAfter,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    traces: |env| {
        [
            "antigravity",
            "antigravity-cli",
            "config/config.json",
            "config/mcp_config.json",
        ]
        .map(|name| env.home.join(".gemini").join(name))
        .into()
    },
    programs: &["agy", "antigravity"],
    file: |env, project| {
        if project {
            env.cwd.join(".agents")
        } else {
            env.home.join(".gemini/config")
        }
        .join("hooks.json")
    },
    skill: |env, project| {
        if project {
            env.cwd.join(".agents")
        } else {
            env.home.join(".gemini/config")
        }
        .join("skills/lyot/SKILL.md")
    },
    answer,
    rules: None,
    evidence: "vendor docs, tested with sample events",
    limits: "the editor may not run hooks on every system. The command line does",
    next: "Start a new Antigravity session.",
};

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase != Phase::Post || !call.is(&["PostToolUse"]) {
        return Err(NOT_OURS);
    }
    let failed = call
        .get(&["error"])
        .is_some_and(|e| !e.is_null() && e.as_str() != Some(""));
    if failed {
        return Err("The tool failed.");
    }
    let tool = call.get(&["toolCall"]).ok_or(NOT_OURS)?;
    let name = tool.get("name").and_then(Value::as_str).unwrap_or_default();
    let args = tool.get("args");
    let command = ["CommandLine", "command"]
        .iter()
        .find_map(|k| args?.get(*k)?.as_str());
    call.foreign(command)?;
    let text = call.text(&["result"]).ok_or("It has no text.")?;
    let card = call
        .guard
        .framed(&source(name, command), text, Seen::AtMost(USUAL_CUT))?;
    Ok(json!({"overwriteResult": card}))
}
