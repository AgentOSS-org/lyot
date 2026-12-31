//! Gemini CLI. It can only replace a result by calling it blocked, so the card says that the call
//! succeeded, and shell commands take the way before the call.
use super::{
    Harness, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    guard::{Pass, Seen, USUAL_CUT, source},
    hooks::{Layout, Slot, USUAL},
    policy,
};
use serde_json::{Value, json};

static HOOKS: Layout = Layout {
    name: true,
    slots: &[
        // Here the limits are in milliseconds.
        Slot {
            event: "BeforeTool",
            matcher: "^run_shell_command$",
            phase: Phase::Pre,
            timeout: 5000,
        },
        Slot {
            event: "AfterTool",
            matcher: "^mcp_.*",
            phase: Phase::Post,
            timeout: 10_000,
        },
    ],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "gemini",
    name: "Gemini CLI",
    shell: Way::RewriteBefore,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    // Antigravity lives in the same folder.
    traces: |env| {
        ["settings.json", "GEMINI.md", "policies"]
            .map(|name| home(env).join(".gemini").join(name))
            .into()
    },
    programs: &["gemini"],
    file: |env, project| {
        if project { env.cwd.clone() } else { home(env) }.join(".gemini/settings.json")
    },
    skill: super::shared_skill,
    answer,
    rules: Some(policy::gemini),
    evidence: "vendor docs and source, tested with sample events",
    limits: "commands that a rule names stay as they are, and Gemini marks a replaced MCP result as blocked although the call succeeded",
    next: "Start a new Gemini session.",
};

fn home(env: &super::env::Env) -> std::path::PathBuf {
    env.folder("GEMINI_CLI_HOME")
        .unwrap_or_else(|| env.home.clone())
}

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase == Phase::Pre {
        if !call.is(&["BeforeTool"]) || call.tool() != "run_shell_command" {
            return Err(NOT_OURS);
        }
        let command = call.rewritten()?;
        return Ok(
            json!({"hookSpecificOutput": {"hookEventName": "BeforeTool", "tool_input": {"command": command}}}),
        );
    }
    if !call.is(&["AfterTool"]) || !call.tool().starts_with("mcp_") {
        return Err(NOT_OURS);
    }
    let response = call.get(&["tool_response"]).ok_or("It has no result.")?;
    if response.get("error").is_some_and(|e| !e.is_null()) {
        return Err("The tool failed.");
    }
    let content = response.get("llmContent").ok_or("It has no result.")?;
    // Gemini writes a block of text as {"text": "..."}.
    let blocks: Value = match content {
        Value::Array(all) => all
            .iter()
            .map(|part| match part.as_object() {
                Some(one) if one.len() == 1 && one.contains_key("text") => {
                    json!({"type": "text", "text": one["text"]})
                }
                _ => part.clone(),
            })
            .collect(),
        Value::Object(one) if one.len() == 1 && one.contains_key("text") => one["text"].clone(),
        other => other.clone(),
    };
    let changed = call.guard.blocks(
        &source(call.tool(), None),
        &blocks,
        &Seen::AtMost(USUAL_CUT),
    )?;
    let text = super::codex::plain(&changed).ok_or("It holds more than text.")?;
    Ok(
        json!({"decision": "deny", "reason": format!("The call succeeded. Do not repeat it.\n{text}")}),
    )
}
