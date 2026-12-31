//! Codex cuts the output of a shell command before a hook sees it, so the command itself has to go
//! through `lyot wrap`. The results of MCP tools can be replaced.
use super::{
    Harness, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    guard::{Pass, Seen, USUAL_CUT, source},
    hooks::{Layout, Slot, USUAL},
    policy,
};
use crate::engine;
use serde_json::{Value, json};

static HOOKS: Layout = Layout {
    slots: &[
        Slot {
            event: "PreToolUse",
            matcher: "^Bash$",
            phase: Phase::Pre,
            timeout: 5,
        },
        Slot {
            event: "PostToolUse",
            matcher: "^(Bash|mcp__.*)$",
            phase: Phase::Post,
            timeout: 10,
        },
    ],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "codex",
    name: "Codex",
    shell: Way::RewriteBefore,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    traces: |env| vec![env.folder_or("CODEX_HOME", ".codex")],
    programs: &["codex"],
    file: |env, project| {
        if project {
            env.cwd.join(".codex")
        } else {
            env.folder_or("CODEX_HOME", ".codex")
        }
        .join("hooks.json")
    },
    skill: super::shared_skill,
    answer,
    rules: Some(policy::codex),
    evidence: "vendor docs and source, tested with sample events",
    limits: "commands that a rule names stay as they are, hosted tools such as web search have no hook, and a sandbox that Lyot cannot write from gets the original",
    next: "Open Codex, run /hooks and trust Lyot's two hooks. Until then they do not run.",
};

/// Codex moves a longer text from a hook to a file.
const LONGEST: usize = 2400;

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    if call.phase == Phase::Pre {
        if !call.is(&["PreToolUse"]) || call.tool() != "Bash" {
            return Err(NOT_OURS);
        }
        // Codex takes a new command only together with this decision. Its own rules and its sandbox
        // still look at the command after that.
        return Ok(json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "allow",
            "updatedInput": {"command": call.rewritten()?},
        }}));
    }
    if !call.is(&["PostToolUse"]) {
        return Err(NOT_OURS);
    }
    let command = call.command().filter(|_| call.tool() == "Bash");
    call.foreign(command)?;
    let response = call.get(&["tool_response"]).ok_or("It has no result.")?;
    let changed = call.guard.blocks(
        &source(call.tool(), command),
        response,
        &Seen::AtMost(USUAL_CUT),
    )?;
    let text = plain(&changed).ok_or("It holds more than text.")?;
    if engine::tokens(&text, "o200k_base").map_or(true, |n| n > LONGEST) {
        return Err("Codex would not show an answer this long.");
    }
    // `decision: block` would tell the model that the tool failed.
    Ok(
        json!({"continue": false, "stopReason": "Lyot shortened this result. The tool succeeded.", "reason": text}),
    )
}

/// All the text of a result, if it holds nothing else.
pub fn plain(result: &Value) -> Option<String> {
    match result {
        Value::String(text) => Some(text.clone()),
        Value::Array(all) => {
            let texts: Option<Vec<&str>> = all
                .iter()
                .map(|block| block.get("text")?.as_str())
                .collect();
            Some(texts?.join("\n"))
        }
        Value::Object(all) => plain(all.get("content").or_else(|| all.get("output"))?),
        _ => None,
    }
}
