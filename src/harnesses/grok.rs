//! Grok Build in the terminal. It can do both, and it cuts long output before the hook after it.
use super::{
    Harness, Phase, Setup, Way,
    event::{Call, NOT_OURS},
    guard::{Pass, Seen, USUAL_CUT, source},
    hooks::{Layout, Slot, USUAL},
    policy,
};
use serde_json::{Value, json};

static HOOKS: Layout = Layout {
    slots: &[
        Slot {
            event: "PreToolUse",
            matcher: "Bash",
            phase: Phase::Pre,
            timeout: 5,
        },
        Slot {
            event: "PostToolUse",
            matcher: "Bash|.*__.*|use_tool",
            phase: Phase::Post,
            timeout: 10,
        },
    ],
    ..USUAL
};

pub static HARNESS: Harness = Harness {
    id: "grok",
    name: "Grok Build",
    shell: Way::RewriteBefore,
    mcp: Way::ReplaceAfter,
    setup: Setup::Hooks {
        user: &HOOKS,
        project: &HOOKS,
    },
    traces: |env| vec![env.folder_or("GROK_HOME", ".grok")],
    programs: &["grok"],
    file: |env, project| {
        if project {
            env.cwd.join(".grok")
        } else {
            env.folder_or("GROK_HOME", ".grok")
        }
        .join("hooks/lyot.json")
    },
    skill: |env, project| {
        if project {
            env.cwd.join(".grok")
        } else {
            env.folder_or("GROK_HOME", ".grok")
        }
        .join("skills/lyot/SKILL.md")
    },
    answer,
    rules: Some(policy::grok),
    evidence: "vendor docs, tested with sample events",
    limits: "commands that a rule names stay as they are. On macOS and Windows, Lyot cannot see rules that are only on Grok's command line",
    next: "Start a new Grok session. In a project, trust the folder with /hooks-trust first.",
};

fn answer(call: &Call<'_>) -> Result<Value, Pass> {
    let shell = matches!(call.tool(), "run_terminal_command" | "Bash");
    if call.phase == Phase::Pre {
        if !call.is(&["PreToolUse", "pre_tool_use"]) || !shell {
            return Err(NOT_OURS);
        }
        // Grok takes this input in place of the old one, so every other field goes along.
        let mut input = call.input().ok_or("It has no command.")?.clone();
        input["command"] = call.rewritten()?.into();
        return Ok(
            json!({"hookSpecificOutput": {"hookEventName": "PreToolUse", "updatedInput": input}}),
        );
    }
    if !call.is(&["PostToolUse", "post_tool_use"]) {
        return Err(NOT_OURS);
    }
    if call.get(&["toolResultTruncated", "tool_result_truncated"]) == Some(&Value::Bool(true)) {
        return Err("Grok already cut this result.");
    }
    let command = call.command().filter(|_| shell);
    call.foreign(command)?;
    let response = call
        .get(&["tool_response", "toolResult", "tool_result"])
        .ok_or("It has no result.")?;
    if response
        .get("exit_code")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
    {
        return Err("The command failed.");
    }
    let result = response.get("output_for_prompt").unwrap_or(response);
    let changed = call.guard.blocks(
        &source(call.tool(), command),
        result,
        &Seen::AtMost(USUAL_CUT),
    )?;
    // Grok shows a text here and ignores anything else.
    let text = super::codex::plain(&changed).ok_or("It holds more than text.")?;
    Ok(json!({"hookSpecificOutput": {"hookEventName": "PostToolUse", "updatedToolOutput": text}}))
}
