//! Cursor takes a new command before a shell call, and a new result after an MCP call.
use super::{
    Harness, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    guard::{Pass, Seen, USUAL_CUT, source},
    hooks::{Layout, Slot, USUAL},
    policy,
};
use serde_json::{Value, json};

static HOOKS: Layout = Layout {
    version: true,
    flat: true,
    slots: &[
        Slot {
            event: "preToolUse",
            matcher: "Shell",
            phase: Phase::Pre,
            timeout: 5,
        },
        Slot {
            event: "postToolUse",
            matcher: "MCP:.*",
            phase: Phase::Post,
            timeout: 10,
        },
    ],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "cursor",
    name: "Cursor",
    shell: Way::RewriteBefore,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    traces: |env| vec![env.home.join(".cursor")],
    programs: &["cursor", "cursor-agent"],
    file: |env, project| if project { &env.cwd } else { &env.home }.join(".cursor/hooks.json"),
    skill: super::shared_skill,
    answer,
    rules: Some(policy::cursor),
    evidence: "vendor docs, tested with sample events",
    limits: "commands that a rule names stay as they are, and Read is not covered. Cursor's docs do not say whether a rewritten command still asks for approval, so Lyot only rewrites commands that read",
    next: "Restart Cursor.",
};

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase == Phase::Pre {
        if !call.is(&["preToolUse"]) || call.tool() != "Shell" {
            return Err(NOT_OURS);
        }
        let mut input = call.input().ok_or("It has no command.")?.clone();
        input["command"] = call.rewritten()?.into();
        return Ok(json!({"permission": "allow", "updated_input": input}));
    }
    if !call.is(&["postToolUse"]) || call.tool() == "Shell" {
        return Err(NOT_OURS);
    }
    // The result is JSON in a string. What is in there differs from server to server.
    let raw = call.text(&["tool_output"]).ok_or("It has no result.")?;
    let source = source(call.tool(), None);
    let seen = Seen::AtMost(USUAL_CUT);
    let changed = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(all)) if all.contains_key("content") => {
            call.guard.blocks(&source, &Value::Object(all), &seen)?
        }
        Ok(list @ Value::Array(_)) if list[0].get("type").is_some_and(|t| t == "text") => {
            json!({"content": call.guard.blocks(&source, &list, &seen)?})
        }
        Ok(Value::String(text)) => content(&call.guard.framed(&source, &text, seen)?),
        _ => content(&call.guard.framed(&source, raw, seen)?),
    };
    Ok(json!({"updated_mcp_tool_output": changed}))
}

fn content(text: &str) -> Value {
    json!({"content": [{"type": "text", "text": text}]})
}
