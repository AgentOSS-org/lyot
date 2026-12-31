//! End-to-end tests for zero-config `lyot hook` (Claude Code PostToolUse), native JSONL,
//! direct file arguments, and focused `--help`.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

struct Lab {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        Self { _dir: dir, root }
    }

    fn run(&self, args: &[&str], stdin: &str) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lyot"))
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("LYOT_HOME", self.root.join("state"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("LYOT_ROUTES")
            .env_remove("LYOT_HOOK_MIN_TOKENS")
            .env_remove("LYOT_CACHE_HOURS")
            .env_remove("LYOT_WORKSPACE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(stdin.as_bytes())
            .unwrap();
        child.wait_with_output().unwrap()
    }

    fn ok(&self, args: &[&str], stdin: &str) -> String {
        let out = self.run(args, stdin);
        assert!(
            out.status.success(),
            "{args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

fn large_runs_json() -> String {
    let filler = "repository metadata payload repeated across workflow runs ".repeat(25);
    let rows: Vec<Value> = (1..=15)
        .map(|i| {
            json!({
                "id": 1000 + i,
                "name": format!("ci-job-{i}"),
                "status": if i == 7 { "failure" } else { "success" },
                "conclusion": if i == 7 { "failure" } else { "success" },
                "blob": filler,
                "extra_blob": filler,
            })
        })
        .collect();
    serde_json::to_string(&json!({"total_count": 15, "workflow_runs": rows})).unwrap()
}

fn bash_event(command: &str, stdout: &str) -> String {
    serde_json::to_string(&json!({
        "hook_event_name": "PostToolUse",
        "session_id": "sess-1",
        "tool_name": "Bash",
        "tool_input": {"command": command},
        "tool_response": {
            "stdout": stdout,
            "stderr": "",
            "interrupted": false,
            "isImage": false
        }
    }))
    .unwrap()
}

#[test]
fn hook_install_status_and_uninstall_preserve_existing_settings() {
    let lab = Lab::new();
    let claude_dir = lab.root.join(".claude");
    fs::create_dir_all(&claude_dir).unwrap();
    let settings_file = claude_dir.join("settings.json");
    fs::write(
        &settings_file,
        serde_json::to_string_pretty(&json!({
            "theme": "dark",
            "hooks": {
                "PostToolUse": [
                    {
                        "matcher": "Edit",
                        "hooks": [{"type": "command", "command": "echo keep-me"}]
                    }
                ]
            }
        }))
        .unwrap(),
    )
    .unwrap();

    // Status starts absent.
    let st: Value = serde_json::from_str(&lab.ok(&["--json", "hook", "status"], "")).unwrap();
    assert_eq!(st["state"], "absent");

    // Dry run does not touch settings.json.
    let dry: Value = serde_json::from_str(&lab.ok(
        &[
            "--json",
            "hook",
            "install",
            "--dry-run",
            "--bin",
            "/opt/bin/lyot",
        ],
        "",
    ))
    .unwrap();
    assert_eq!(dry["action"], "would_install");
    let st2: Value = serde_json::from_str(&lab.ok(&["--json", "hook", "status"], "")).unwrap();
    assert_eq!(st2["state"], "absent");

    // Install adds Lyot's hook without disturbing existing settings or hooks.
    let inst: Value = serde_json::from_str(&lab.ok(
        &[
            "--json",
            "hook",
            "install",
            "--min-tokens",
            "3000",
            "--cache-hours",
            "2",
            "--bin",
            "/opt/bin/lyot",
        ],
        "",
    ))
    .unwrap();
    assert_eq!(inst["action"], "installed");
    assert_eq!(inst["min_tokens"], 3000);
    assert_eq!(inst["cache_hours"], 2);
    assert_eq!(
        inst["command"],
        "/opt/bin/lyot hook claude --min-tokens 3000 --cache-hours 2"
    );

    let saved: Value = serde_json::from_str(&fs::read_to_string(&settings_file).unwrap()).unwrap();
    assert_eq!(saved["theme"], "dark");
    assert_eq!(saved["hooks"]["PostToolUse"].as_array().unwrap().len(), 2);
    assert_eq!(saved["hooks"]["PostToolUse"][0]["matcher"], "Edit");

    // Idempotent second install reports "kept" and does not duplicate.
    let again: Value = serde_json::from_str(&lab.ok(
        &[
            "--json",
            "hook",
            "install",
            "--min-tokens",
            "3000",
            "--cache-hours",
            "2",
            "--bin",
            "/opt/bin/lyot",
        ],
        "",
    ))
    .unwrap();
    assert_eq!(again["action"], "kept");
    let saved2: Value = serde_json::from_str(&fs::read_to_string(&settings_file).unwrap()).unwrap();
    assert_eq!(saved2["hooks"]["PostToolUse"].as_array().unwrap().len(), 2);

    // Status reflects installed settings.
    let st3: Value = serde_json::from_str(&lab.ok(&["--json", "hook", "status"], "")).unwrap();
    assert_eq!(st3["state"], "installed");
    assert_eq!(st3["min_tokens"], 3000);
    assert_eq!(st3["cache_hours"], 2);

    // Uninstall removes only Lyot's entry and leaves Edit hook + theme intact.
    let rm: Value = serde_json::from_str(&lab.ok(&["--json", "hook", "uninstall"], "")).unwrap();
    assert_eq!(rm["action"], "removed");
    let after: Value = serde_json::from_str(&fs::read_to_string(&settings_file).unwrap()).unwrap();
    assert_eq!(after["theme"], "dark");
    assert_eq!(after["hooks"]["PostToolUse"].as_array().unwrap().len(), 1);
    assert_eq!(after["hooks"]["PostToolUse"][0]["matcher"], "Edit");
}

#[test]
fn hook_claude_intercepts_large_json_and_supports_replay_show_raw_and_stats() {
    let lab = Lab::new();
    let payload = large_runs_json();
    let event = bash_event("gh api repos/AgentOSS-org/lyot/actions/runs", &payload);

    let reply_str = lab.ok(&["hook", "claude", "--min-tokens", "500"], &event);
    let reply: Value = serde_json::from_str(&reply_str).unwrap();
    let hook_out = &reply["hookSpecificOutput"];
    assert_eq!(hook_out["hookEventName"], "PostToolUse");
    let shown = hook_out["updatedToolOutput"]["stdout"].as_str().unwrap();

    assert!(shown.contains("Lyot intercepted"), "{shown}");
    assert!(shown.contains("15 records at /workflow_runs"), "{shown}");
    assert!(shown.contains("lyot replay "), "{shown}");
    assert!(shown.contains("lyot show "), "{shown}");
    assert!(shown.contains("lyot raw "), "{shown}");
    assert!(!shown.contains("repository metadata payload"), "{shown}");

    // Extract the run ID from `lyot raw <id>` and verify replay, show, and raw all work locally.
    let run_id = shown
        .lines()
        .find_map(|l| l.trim().strip_prefix("Full JSON:").map(str::trim))
        .and_then(|s| s.strip_prefix("lyot raw "))
        .unwrap();
    assert_eq!(run_id.len(), 16, "{run_id}");

    let replayed = lab.ok(
        &[
            "replay",
            run_id,
            "--rows",
            "/workflow_runs",
            "--keep",
            "id,name,status",
            "--where",
            "status=failure",
        ],
        "",
    );
    assert!(
        replayed.contains("1007") && replayed.contains("ci-job-7"),
        "{replayed}"
    );
    assert!(!replayed.contains("ci-job-1"), "{replayed}");

    let one = lab.ok(&["show", run_id, "/workflow_runs/6/name"], "");
    assert_eq!(one.trim(), "\"ci-job-7\"");

    let raw = lab.ok(&["raw", run_id], "");
    assert_eq!(raw, payload);

    // Usage stats counted the intercepted savings.
    let stats: Value = serde_json::from_str(&lab.ok(&["--json", "stats"], "")).unwrap();
    assert_eq!(stats["runs"], 1);
    assert!(
        stats["input_tokens"].as_u64().unwrap() > stats["output_tokens"].as_u64().unwrap() * 10
    );
}

#[test]
fn hook_claude_skips_small_non_json_non_posttool_and_lyot_commands() {
    let lab = Lab::new();
    let payload = large_runs_json();

    // 1. Small JSON below threshold -> empty stdout (0 bytes).
    let small = bash_event("gh api repos/o/r", r#"{"id":1,"name":"tiny"}"#);
    assert_eq!(lab.ok(&["hook", "claude"], &small), "");

    // 2. Non-JSON text -> empty stdout.
    let text = bash_event("git diff", &"diff --git a/x b/x\n+line\n".repeat(400));
    assert_eq!(
        lab.ok(&["hook", "claude", "--min-tokens", "100"], &text),
        ""
    );

    // 3. Lyot commands themselves are never intercepted (no infinite loop on lyot raw / replay).
    let raw_call = bash_event("lyot raw 0123456789abcdef", &payload);
    assert_eq!(
        lab.ok(&["hook", "claude", "--min-tokens", "100"], &raw_call),
        ""
    );
    let piped_call = bash_event("gh api foo | lyot --format json --keep id,blob", &payload);
    assert_eq!(
        lab.ok(&["hook", "claude", "--min-tokens", "100"], &piped_call),
        ""
    );

    // 4. Non-PostToolUse event -> empty stdout.
    let wrong_event = serde_json::to_string(&json!({
        "hook_event_name": "PostToolUseFailure",
        "session_id": "s",
        "tool_name": "Bash",
        "tool_input": {"command": "gh api foo"},
        "tool_response": {"stdout": payload, "stderr": "", "interrupted": false, "isImage": false}
    }))
    .unwrap();
    assert_eq!(
        lab.ok(&["hook", "claude", "--min-tokens", "100"], &wrong_event),
        ""
    );

    // 5. Interrupted Bash response -> empty stdout.
    let interrupted = serde_json::to_string(&json!({
        "hook_event_name": "PostToolUse",
        "session_id": "s",
        "tool_name": "Bash",
        "tool_input": {"command": "gh api foo"},
        "tool_response": {"stdout": payload, "stderr": "", "interrupted": true, "isImage": false}
    }))
    .unwrap();
    assert_eq!(
        lab.ok(&["hook", "claude", "--min-tokens", "100"], &interrupted),
        ""
    );
}

#[test]
fn hook_claude_handles_persisted_output_file_and_mcp_responses() {
    let lab = Lab::new();
    let payload = large_runs_json();
    let saved_file = lab.root.join("persisted-stdout.txt");
    fs::write(&saved_file, &payload).unwrap();

    // Bash with persistedOutputPath (Claude Code >30KB truncation file).
    let event = serde_json::to_string(&json!({
        "hook_event_name": "PostToolUse",
        "session_id": "s",
        "tool_name": "Bash",
        "tool_input": {"command": "kubectl get pods -o json"},
        "tool_response": {
            "stdout": &payload[..120],
            "stderr": "",
            "interrupted": false,
            "isImage": false,
            "persistedOutputPath": saved_file,
            "persistedOutputSize": payload.len()
        }
    }))
    .unwrap();
    let reply: Value =
        serde_json::from_str(&lab.ok(&["hook", "claude", "--min-tokens", "500"], &event)).unwrap();
    let updated = &reply["hookSpecificOutput"]["updatedToolOutput"];
    assert!(updated.get("persistedOutputPath").is_none());
    assert!(
        updated["stdout"]
            .as_str()
            .unwrap()
            .contains("15 records at /workflow_runs")
    );

    // MCP tool returning a single text content block.
    let mcp = serde_json::to_string(&json!({
        "hook_event_name": "PostToolUse",
        "session_id": "s",
        "tool_name": "mcp__github__list_workflow_runs",
        "tool_input": {"repo": "lyot"},
        "tool_response": [{"type": "text", "text": payload}]
    }))
    .unwrap();
    let mcp_reply: Value =
        serde_json::from_str(&lab.ok(&["hook", "claude", "--min-tokens", "500"], &mcp)).unwrap();
    let block = &mcp_reply["hookSpecificOutput"]["updatedToolOutput"][0];
    assert_eq!(block["type"], "text");
    assert!(
        block["text"]
            .as_str()
            .unwrap()
            .contains("15 records at /workflow_runs")
    );
}

#[test]
fn native_jsonl_works_in_try_filter_file_and_hook() {
    let lab = Lab::new();
    let filler = "long log message repeated across container lines ".repeat(20);
    let jsonl = (1..=12)
        .map(|i| {
            serde_json::to_string(&json!({
                "id": i,
                "service": format!("svc-{i}"),
                "status": if i == 4 { "error" } else { "ok" },
                "detail": filler
            }))
            .unwrap()
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";

    // `lyot try` handles JSONL directly.
    let tried = lab.ok(&["try"], &jsonl);
    assert!(tried.contains("12 records (JSONL)."), "{tried}");

    // Direct filtering on JSONL stdin and file.
    let filtered = lab.ok(
        &[
            "--stateless",
            "--keep",
            "id,service,status",
            "--where",
            "status=error",
        ],
        &jsonl,
    );
    assert!(
        filtered.contains("svc-4") && !filtered.contains("svc-1"),
        "{filtered}"
    );

    let file = lab.root.join("events.jsonl");
    fs::write(&file, &jsonl).unwrap();
    let from_file = lab.ok(
        &[
            "--stateless",
            "--keep",
            "id,service",
            "--where",
            "id=4",
            file.to_str().unwrap(),
        ],
        "",
    );
    assert!(
        from_file.contains("svc-4") && !from_file.contains("svc-5"),
        "{from_file}"
    );

    // Hook also intercepts oversized JSONL.
    let event = bash_event("docker ps --format json", &jsonl);
    let reply: Value =
        serde_json::from_str(&lab.ok(&["hook", "claude", "--min-tokens", "500"], &event)).unwrap();
    let shown = reply["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
        .as_str()
        .unwrap();
    assert!(shown.contains("12 records"), "{shown}");
}

#[test]
fn help_is_concise_and_free_of_inbox_ghosts() {
    let lab = Lab::new();
    let help = lab.ok(&["--help"], "");
    assert!(help.contains("hook"), "{help}");
    assert!(help.contains("try"), "{help}");
    assert!(!help.to_ascii_lowercase().contains("inbox"), "{help}");
    assert!(!help.to_ascii_lowercase().contains("mailbox"), "{help}");
    assert!(
        help.lines().count() < 60,
        "Help grew too long ({} lines):\n{help}",
        help.lines().count()
    );
}
