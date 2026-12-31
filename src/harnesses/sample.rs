//! One event for each agent, as its docs describe it. The self-test and the tests send these.
use super::Phase;
use serde_json::{Value, json};

/// The shell command in every event.
pub const COMMAND: &str = "gh api repos/OWNER/REPO/actions/runs";

/// Enough records for a card with the usual options, but less than any agent cuts.
pub fn runs() -> String {
    let runs: Vec<Value> = (0..60)
        .map(|n| {
            json!({
                "id": 1000 + n,
                "name": format!("build {n}"),
                "status": if n % 7 == 0 { "failure" } else { "success" },
                "url": format!("https://api.example.com/repos/OWNER/REPO/actions/runs/{n}"),
                "head_commit": {"message": format!("Change number {n} to the thing that needs the most words in this sample"), "author": "someone"},
            })
        })
        .collect();
    json!({"total_count": runs.len(), "workflow_runs": runs}).to_string()
}

/// The event for the first kind of tool that this agent has a hook for in this phase, with `text` as
/// the result.
pub fn event(id: &str, phase: Phase, text: &str) -> Value {
    let command = json!({"command": COMMAND});
    let blocks = json!([{"type": "text", "text": text}]);
    match (id, phase) {
        ("claude", _) => {
            json!({"hook_event_name": "PostToolUse", "session_id": "sample", "tool_name": "Bash", "tool_input": command,
            "tool_response": {"stdout": text, "stderr": "", "interrupted": false, "isImage": false}})
        }
        ("codex", Phase::Pre) => {
            json!({"hook_event_name": "PreToolUse", "turn_id": "1", "tool_name": "Bash", "tool_input": command})
        }
        ("codex", Phase::Post) => {
            json!({"hook_event_name": "PostToolUse", "turn_id": "1", "tool_name": "mcp__github__runs",
            "tool_input": {}, "tool_response": {"content": blocks, "isError": false}})
        }
        ("cursor", Phase::Pre) => json!({"hook_event_name": "preToolUse", "tool_name": "Shell",
            "tool_input": {"command": COMMAND, "working_directory": "/tmp"}}),
        ("cursor", Phase::Post) => {
            json!({"hook_event_name": "postToolUse", "tool_name": "MCP:runs", "tool_input": {},
            "tool_output": json!({"content": blocks}).to_string()})
        }
        ("copilot", _) => {
            json!({"timestamp": 1, "toolName": "bash", "toolArgs": command.to_string(),
            "toolResult": {"resultType": "success", "textResultForLlm": text}})
        }
        ("gemini", Phase::Pre) => {
            json!({"hook_event_name": "BeforeTool", "tool_name": "run_shell_command", "tool_input": command})
        }
        ("gemini", Phase::Post) => {
            json!({"hook_event_name": "AfterTool", "tool_name": "mcp_github_runs", "tool_input": {},
            "tool_response": {"llmContent": [{"text": text}], "returnDisplay": ""}})
        }
        ("antigravity", _) => {
            json!({"hookEventName": "PostToolUse", "toolCall": {"id": "1", "name": "run_command", "args": {"CommandLine": COMMAND}},
            "result": format!("Command exited with code 0.\n\nCommand output:\n{text}"), "error": ""})
        }
        ("grok", Phase::Pre) => {
            json!({"hookEventName": "pre_tool_use", "toolName": "run_terminal_command",
            "toolInput": {"command": COMMAND, "description": "List runs"}})
        }
        ("grok", Phase::Post) => {
            json!({"hookEventName": "post_tool_use", "toolName": "run_terminal_command", "toolInput": command,
            "toolResult": {"type": "Bash", "exit_code": 0, "output_for_prompt": text}, "toolResultTruncated": false})
        }
        ("devin", _) => {
            json!({"hook_event_name": "PreToolUse", "tool_name": "exec", "tool_input": {"command": COMMAND, "shell_id": "1"}})
        }
        ("opencode", Phase::Pre) => json!({"tool": "bash", "input": command}),
        ("opencode", Phase::Post) => {
            json!({"tool": "github_runs", "input": {}, "text": text, "truncated": false})
        }
        _ => json!({"tool": "Bash", "input": command, "output": text}),
    }
}
