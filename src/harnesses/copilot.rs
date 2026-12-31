//! GitHub Copilot, in the terminal and in VS Code. A failing hook before a tool call would deny the
//! call, so Lyot only ever installs the one after it.
use super::{
    Harness, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    guard::{Pass, Seen, USUAL_CUT, source},
    hooks::{Layout, Slot, USUAL},
};
use serde_json::{Value, json};
use std::borrow::Cow;

static HOOKS: Layout = Layout {
    version: true,
    flat: true,
    matched: false,
    timeout: "timeoutSec",
    slots: &[Slot {
        event: "postToolUse",
        matcher: "",
        phase: Phase::Post,
        timeout: 10,
    }],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "copilot",
    name: "GitHub Copilot",
    shell: Way::ReplaceAfter,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    traces: |env| vec![env.folder_or("COPILOT_HOME", ".copilot")],
    programs: &["copilot"],
    file: |env, project| {
        if project {
            env.cwd.join(".github")
        } else {
            env.folder_or("COPILOT_HOME", ".copilot")
        }
        .join("hooks/lyot.json")
    },
    skill: super::shared_skill,
    answer,
    rules: None,
    evidence: "vendor docs, tested with sample events",
    limits: "the older local agent of VS Code has other hooks and is not covered",
    next: "Start a new Copilot session.",
};

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase != Phase::Post || !call.is(&["postToolUse"]) {
        return Err(NOT_OURS);
    }
    let result = call
        .get(&["toolResult", "tool_result"])
        .ok_or("It has no result.")?;
    let get = |names: [&str; 2]| {
        names
            .iter()
            .find_map(|n| result.get(*n))
            .and_then(Value::as_str)
    };
    if get(["resultType", "result_type"]).is_some_and(|kind| kind != "success") {
        return Err("The tool failed.");
    }
    let text = get(["textResultForLlm", "text_result_for_llm"]).ok_or("It has no text.")?;
    // The input can be JSON in a string.
    let input = match call.input() {
        Some(Value::String(text)) => Cow::Owned(serde_json::from_str(text).unwrap_or_default()),
        Some(other) => Cow::Borrowed(other),
        None => Cow::Owned(Value::Null),
    };
    let command = input.get("command").and_then(Value::as_str);
    call.foreign(command)?;
    let card = call
        .guard
        .framed(&source(call.tool(), command), text, Seen::AtMost(USUAL_CUT))?;
    Ok(json!({"modifiedResult": {"resultType": "success", "textResultForLlm": card}}))
}
