//! The events of every agent as its docs describe them, and the answers that it understands. These
//! do not use the samples of `lyot doctor --hook`, so a mistake there shows up here.
#![allow(clippy::unwrap_used)]
mod lab;
use lab::{Lab, answer, err, records, run_id, send};
use serde_json::{Value, json};
use std::fs;

const COMMAND: &str = "gh api repos/o/r/actions/runs";

/// A result after a tool ran: the agent, the event, and where the answer has the card.
fn after(data: &str) -> Vec<(&'static str, Value, &'static str)> {
    let blocks = json!([{"type": "text", "text": data}]);
    vec![
        (
            "claude",
            json!({"session_id": "s", "transcript_path": "/t", "cwd": "/w", "permission_mode": "default",
                "hook_event_name": "PostToolUse", "tool_name": "Bash", "tool_use_id": "toolu_1", "duration_ms": 12,
                "tool_input": {"command": COMMAND, "description": "List runs"},
                "tool_response": {"stdout": data, "stderr": "", "interrupted": false, "isImage": false, "noOutputExpected": false}}),
            "/hookSpecificOutput/updatedToolOutput/stdout",
        ),
        (
            "claude",
            json!({"hook_event_name": "PostToolUse", "tool_name": "mcp__github__list_runs", "tool_input": {},
                "tool_response": blocks}),
            "/hookSpecificOutput/updatedToolOutput/0/text",
        ),
        (
            "claude",
            json!({"hook_event_name": "PostToolUse", "tool_name": "mcp__github__list_runs", "tool_input": {},
                "tool_response": data}),
            "/hookSpecificOutput/updatedToolOutput",
        ),
        (
            "codex",
            json!({"session_id": "s", "turn_id": "t", "hook_event_name": "PostToolUse", "model": "m",
                "tool_name": "mcp__github__list_runs", "tool_use_id": "c", "tool_input": {},
                "tool_response": {"content": blocks, "isError": false, "structuredContent": {"a": 1}}}),
            "/reason",
        ),
        (
            "cursor",
            json!({"conversation_id": "c", "hook_event_name": "postToolUse", "cursor_version": "3", "workspace_roots": ["/w"],
                "tool_name": "MCP:list_runs", "tool_input": {}, "duration": 5,
                "tool_output": json!({"content": blocks}).to_string()}),
            "/updated_mcp_tool_output/content/0/text",
        ),
        (
            "copilot",
            json!({"sessionId": "s", "timestamp": 1_764_000_000_000_i64, "cwd": "/w", "toolName": "bash",
                "toolArgs": json!({"command": COMMAND}).to_string(),
                "toolResult": {"resultType": "success", "textResultForLlm": data}}),
            "/modifiedResult/textResultForLlm",
        ),
        (
            "copilot",
            json!({"hook_event_name": "PostToolUse", "session_id": "s", "tool_name": "github-list_runs", "tool_input": {},
                "tool_result": {"result_type": "success", "text_result_for_llm": data}}),
            "/modifiedResult/textResultForLlm",
        ),
        (
            "gemini",
            json!({"session_id": "s", "hook_event_name": "AfterTool", "tool_name": "mcp_github_list_runs", "tool_input": {},
                "mcp_context": {"server_name": "github"},
                "tool_response": {"llmContent": [{"text": data}], "returnDisplay": "...", "error": null}}),
            "/reason",
        ),
        (
            "antigravity",
            json!({"hookEventName": "PostToolUse", "stepIdx": 3, "workspacePaths": ["/w"],
                "toolCall": {"id": "1", "name": "run_command", "args": {"CommandLine": COMMAND, "Cwd": "/w"}},
                "result": data, "error": ""}),
            "/overwriteResult",
        ),
        (
            "grok",
            json!({"sessionId": "s", "hookEventName": "post_tool_use", "toolName": "github__list_runs", "toolInput": {},
                "toolResult": {"content": blocks}, "toolResultTruncated": false}),
            "/hookSpecificOutput/updatedToolOutput",
        ),
        (
            "opencode",
            json!({"tool": "github_list_runs", "input": {}, "text": data, "truncated": false, "project": "/w"}),
            "/text",
        ),
        (
            "amp",
            json!({"tool": "Bash", "input": {"cmd": COMMAND}, "output": {"output": data, "exitCode": 0}}),
            "/output/output",
        ),
        (
            "cline",
            json!({"tool": "github__list_runs", "input": {}, "output": blocks}),
            "/output/0/text",
        ),
    ]
}

#[cfg(unix)]
/// A shell command before it runs: the agent, the event, and where the answer has the new command.
fn before(command: &str) -> Vec<(&'static str, Value, &'static str)> {
    vec![
        (
            "codex",
            json!({"session_id": "s", "turn_id": "t", "cwd": "/w", "hook_event_name": "PreToolUse",
                "tool_name": "Bash", "tool_use_id": "c", "tool_input": {"command": command}}),
            "/hookSpecificOutput/updatedInput/command",
        ),
        (
            "cursor",
            json!({"conversation_id": "c", "hook_event_name": "preToolUse", "tool_name": "Shell", "cwd": "/w",
                "tool_input": {"command": command, "working_directory": "/w", "block_until_ms": 30000}}),
            "/updated_input/command",
        ),
        (
            "gemini",
            json!({"session_id": "s", "hook_event_name": "BeforeTool", "tool_name": "run_shell_command",
                "tool_input": {"command": command, "description": "List runs"}}),
            "/hookSpecificOutput/tool_input/command",
        ),
        (
            "grok",
            json!({"sessionId": "s", "hookEventName": "pre_tool_use", "toolName": "run_terminal_command",
                "toolInput": {"command": command, "timeout": 5000, "is_background": false}}),
            "/hookSpecificOutput/updatedInput/command",
        ),
        (
            "devin",
            json!({"hook_event_name": "PreToolUse", "tool_name": "exec", "tool_input": {"command": command, "shell_id": "main"}}),
            "/hookSpecificOutput/updatedInput/command",
        ),
        (
            "opencode",
            json!({"tool": "bash", "input": {"command": command}}),
            "/command",
        ),
    ]
}

fn args(agent: &'static str, phase: &'static str) -> Vec<&'static str> {
    if agent == "claude" {
        vec!["hook", "claude"]
    } else {
        vec!["hook", "run", agent, phase]
    }
}

#[test]
fn every_agent_gets_a_card_that_leads_back_to_the_original() {
    let data = records(60);
    let mut agents: Vec<&str> = Vec::new();
    for (agent, event, at) in after(&data) {
        let lab = Lab::new();
        let answer = lab
            .hook(&args(agent, "post"), &event)
            .unwrap_or_else(|| panic!("no answer for {event}"));
        let shown = answer
            .pointer(at)
            .and_then(Value::as_str)
            .unwrap_or_else(|| panic!("{agent}: nothing at {at} in {answer}"));
        assert!(shown.contains("60 records at /runs"), "{agent}: {shown}");
        assert!(!shown.contains("retry limit"), "{agent}: {shown}");
        let id = run_id(shown);
        assert_eq!(lab.ok(&["raw", &id]), data, "{agent}");
        assert_eq!(
            lab.ok(&["show", &id, "/runs/7/status"]).trim(),
            "\"failure\"",
            "{agent}"
        );
        agents.push(agent);
    }
    // Every agent with a hook after a tool is in the list above.
    let coverage = Lab::new().json(&["hook", "coverage"]);
    for one in coverage["harnesses"].as_array().unwrap() {
        if one["shell"] == "replace-after" || one["mcp"] == "replace-after" {
            let id = one["agent"].as_str().unwrap();
            assert!(agents.contains(&id), "{id} has no event in this test");
        }
    }
}

#[test]
fn answers_have_the_shape_that_each_agent_reads() {
    let data = records(60);
    let find = |agent: &str, nth: usize| {
        let (_, event, _) = after(&data)
            .into_iter()
            .filter(|(a, _, _)| *a == agent)
            .nth(nth)
            .unwrap();
        Lab::new()
            .hook(
                &args(Box::leak(agent.to_owned().into_boxed_str()), "post"),
                &event,
            )
            .unwrap()
    };
    // Claude Code takes the place of the whole result, so the other fields have to be there.
    let claude = find("claude", 0);
    assert_eq!(claude["hookSpecificOutput"]["hookEventName"], "PostToolUse");
    let output = &claude["hookSpecificOutput"]["updatedToolOutput"];
    assert_eq!(output["interrupted"], false);
    assert_eq!(output["isImage"], false);
    assert_eq!(output["stderr"], "");
    assert_eq!(output["noOutputExpected"], false);
    // For Codex, a decision to block would mean that the tool failed.
    let codex = find("codex", 0);
    assert_eq!(codex["continue"], false);
    assert!(codex.get("decision").is_none(), "{codex}");
    // Gemini CLI has no other way, so the text has to say that nothing went wrong.
    let gemini = find("gemini", 0);
    assert_eq!(gemini["decision"], "deny");
    let reason = gemini["reason"].as_str().unwrap();
    assert!(reason.starts_with("The call succeeded."), "{reason}");
    let copilot = find("copilot", 0);
    assert_eq!(copilot["modifiedResult"]["resultType"], "success");
    // Grok ignores anything but a text.
    assert!(find("grok", 0)["hookSpecificOutput"]["updatedToolOutput"].is_string());
    // Cursor wants an object, and the card in it as a block.
    let cursor = find("cursor", 0);
    assert_eq!(
        cursor["updated_mcp_tool_output"]["content"][0]["type"],
        "text"
    );
    // Amp gets back what it sent, with nothing else changed.
    assert_eq!(find("amp", 0)["output"]["exitCode"], 0);
}

#[test]
fn what_is_not_a_large_structured_success_stays_as_it_is() {
    let lab = Lab::new();
    let prose = "one more line of a log that nobody can query\n".repeat(900);
    let small = records(3);
    for data in [small.as_str(), prose.as_str(), ""] {
        for (agent, event, _) in after(data) {
            assert_eq!(
                lab.hook(&args(agent, "post"), &event),
                None,
                "{agent}: {event}"
            );
        }
    }
    let data = records(60);
    let change = |agent: &'static str, nth: usize, at: &str, value: Value| {
        let mut all = after(&data)
            .into_iter()
            .filter(|(a, _, _)| *a == agent)
            .skip(nth);
        let (_, mut event, _) = all.next().unwrap();
        let (holder, key) = at.rsplit_once('/').unwrap();
        event.pointer_mut(holder).unwrap()[key] = value;
        assert_eq!(
            lab.hook(&args(agent, "post"), &event),
            None,
            "{agent} {at}: {event}"
        );
    };
    // The tool failed, or its result is not all there.
    change("claude", 0, "/tool_response/interrupted", json!(true));
    change("claude", 0, "/tool_response/isImage", json!(true));
    change(
        "claude",
        0,
        "/tool_response/backgroundTaskId",
        json!("bg_1"),
    );
    change("claude", 0, "/hook_event_name", json!("PostToolUseFailure"));
    change("codex", 0, "/tool_response/isError", json!(true));
    change("copilot", 0, "/toolResult/resultType", json!("failure"));
    change("copilot", 1, "/tool_result/result_type", json!("denied"));
    change(
        "gemini",
        0,
        "/tool_response/error",
        json!({"message": "no"}),
    );
    change("antigravity", 0, "/error", json!("exit code 1"));
    change("grok", 0, "/toolResultTruncated", json!(true));
    change("amp", 0, "/output/exitCode", json!(1));
    // A tool whose result Lyot has no business with.
    change("claude", 0, "/tool_name", json!("Read"));
    change("cursor", 0, "/tool_name", json!("Shell"));
    change("gemini", 0, "/tool_name", json!("read_file"));
    // The output of Lyot itself is what somebody asked for.
    let own = json!("lyot raw 0123456789abcdef");
    change("claude", 0, "/tool_input/command", own.clone());
    change("antigravity", 0, "/toolCall/args/CommandLine", own.clone());
    change("amp", 0, "/input/cmd", own.clone());
    change(
        "copilot",
        0,
        "/toolArgs",
        json!(json!({"command": own}).to_string()),
    );
}

#[test]
fn images_and_the_order_of_blocks_survive() {
    let lab = Lab::new();
    let image = json!({"type": "image", "source": {"data": "AAAA"}});
    let event = json!({"hook_event_name": "PostToolUse", "tool_name": "mcp__a__b", "tool_input": {},
        "tool_response": [image, {"type": "text", "text": records(60)}, {"type": "text", "text": "done"}]});
    let answer = lab.hook(&["hook", "claude"], &event).unwrap();
    let blocks = &answer["hookSpecificOutput"]["updatedToolOutput"];
    assert_eq!(blocks[0], image);
    assert!(blocks[1]["text"].as_str().unwrap().contains("60 records"));
    assert_eq!(blocks[2], json!({"type": "text", "text": "done"}));
    // A text for Codex cannot hold an image, so there it stays.
    let event = json!({"hook_event_name": "PostToolUse", "tool_name": "mcp__a__b", "tool_input": {},
        "tool_response": {"content": [image, {"type": "text", "text": records(60)}]}});
    assert_eq!(lab.hook(&["hook", "run", "codex", "post"], &event), None);
}

/// Lyot 0.2 printed `lyot replay 0000000000000000` in what `--original` returned.
#[test]
fn a_kept_card_is_the_card_that_the_agent_saw() {
    let lab = Lab::new();
    let (_, event, at) = after(&records(60)).swap_remove(0);
    let answer = lab.hook(&["hook", "claude"], &event).unwrap();
    let live = answer.pointer(at).unwrap().as_str().unwrap();
    let id = run_id(live);
    let kept = lab.ok(&["replay", &id, "--original"]);
    assert_eq!(kept.trim_end_matches('\n'), live.trim_end_matches('\n'));
    // Every command on the card works as it stands there.
    let mut tried = 0;
    for line in live.lines() {
        let command = line.split_once(": ").map_or(line, |(_, rest)| rest);
        let Some(command) = command.trim().strip_prefix("lyot ") else {
            continue;
        };
        let command = command.replace("/FIELD", "/name");
        let words: Vec<&str> = command.split_whitespace().collect();
        let out = send(&mut lab.lyot(&words), "");
        assert!(out.status.success(), "lyot {command}: {}", err(&out));
        tried += 1;
    }
    assert_eq!(tried, 3, "{live}");
}

/// A hook can have options that the commands on its card do not have.
#[test]
fn a_card_names_a_workspace_that_is_not_the_usual_one() {
    let lab = Lab::new();
    let (_, event, at) = after(&records(60)).swap_remove(0);
    let answer = lab
        .hook(&["hook", "claude", "--workspace", "side"], &event)
        .unwrap();
    let card = answer.pointer(at).unwrap().as_str().unwrap();
    assert!(card.contains("--workspace side"), "{card}");
    let id = card
        .split_whitespace()
        .find(|w| w.len() == 16 && w.bytes().all(|b| b.is_ascii_hexdigit()))
        .unwrap();
    assert_eq!(
        lab.ok(&["--workspace", "side", "raw", id]),
        records(60),
        "{card}"
    );
}

/// Lyot 0.2 claimed 13,470 tokens for a result of which Claude Code would have shown 2,561 bytes.
#[test]
fn savings_count_from_what_the_agent_would_have_read() {
    let lab = Lab::new();
    let data = records(600);
    let file = lab.write(".claude/projects/p/s/tool-results/toolu_1.txt", &data);
    let (_, mut event, at) = after(&data[..30_000]).swap_remove(0);
    event["tool_response"]["persistedOutputPath"] = json!(file);
    event["tool_response"]["persistedOutputSize"] = json!(data.len());
    let answer = lab.hook(&["hook", "claude"], &event).unwrap();
    let card = answer.pointer(at).unwrap().as_str().unwrap();
    // It is about all of it, and the pointer to the file is gone.
    assert!(card.contains("600 records at /runs"), "{card}");
    let output = &answer["hookSpecificOutput"]["updatedToolOutput"];
    assert!(output.get("persistedOutputPath").is_none());
    assert!(output.get("persistedOutputSize").is_none());
    assert_eq!(lab.ok(&["raw", &run_id(card)]), data);

    let stats = lab.json(&["stats"]);
    let read = stats["input_tokens"].as_u64().unwrap();
    let card = stats["output_tokens"].as_u64().unwrap();
    // 2,561 bytes of JSON are about 900 tokens. All of it would be more than 40,000.
    assert!((400..1300).contains(&read), "{stats}");
    assert!(card < read, "{stats}");
}

#[test]
fn a_persisted_result_that_does_not_fit_is_left_alone() {
    let lab = Lab::new();
    let data = records(600);
    let file = lab.write("tool-results/a.txt", &data);
    let (_, mut event, _) = after(&data[..30_000]).swap_remove(0);
    let mut none = |path: Value, size: usize| {
        event["tool_response"]["persistedOutputPath"] = path;
        event["tool_response"]["persistedOutputSize"] = json!(size);
        assert_eq!(lab.hook(&["hook", "claude"], &event), None);
    };
    none(json!(lab.home.join("nowhere")), data.len());
    none(json!(file), data.len() + 1);
    none(json!(lab.home), 0);
    // It holds something else than the result began with.
    let other = lab.write("tool-results/b.txt", &records(601)[1..]);
    none(json!(other), records(601).len() - 1);
    #[cfg(unix)]
    {
        let link = lab.home.join("tool-results/link.txt");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        none(json!(link), data.len());
    }
}

#[test]
fn an_mcp_result_that_claude_code_moved_to_a_file_gets_a_card() {
    let lab = Lab::new();
    let data = records(900);
    let blocks = json!([{"type": "text", "text": data}]).to_string();
    let notice = |path: &std::path::Path| {
        let text = format!(
            "Error: result (212,345 characters across 1 lines) exceeds maximum allowed tokens. Output has been saved to {}.\nFormat: JSON\nUse offset and limit parameters to read specific portions of the file.",
            path.display()
        );
        json!({"hook_event_name": "PostToolUse", "tool_name": "mcp__github__list_runs", "tool_input": {}, "tool_response": text})
    };
    for (name, saved) in [("plain.txt", &data), ("blocks.json", &blocks)] {
        let file = lab.write(&format!(".claude/projects/p/s/tool-results/{name}"), saved);
        let answer = lab
            .hook(&["hook", "claude"], &notice(&file))
            .unwrap_or_else(|| panic!("no card for {name}"));
        let card = answer["hookSpecificOutput"]["updatedToolOutput"]
            .as_str()
            .unwrap();
        assert!(card.contains("900 records at /runs"), "{card}");
        assert_eq!(lab.ok(&["raw", &run_id(card)]), data);
    }
    // The text of a tool names the file, so it could name any file.
    let secret = lab.write("secret.json", &data);
    assert_eq!(lab.hook(&["hook", "claude"], &notice(&secret)), None);
    let up = lab
        .home
        .join(".claude/projects/p/s/tool-results/../../../../../secret.json");
    assert_eq!(lab.hook(&["hook", "claude"], &notice(&up)), None);
}

#[cfg(unix)]
#[test]
fn every_rewritten_command_runs_and_shows_a_card() {
    let data = records(60);
    let mut agents: Vec<&str> = Vec::new();
    for (agent, event, at) in before(COMMAND) {
        let lab = Lab::new();
        let saved = lab.write("runs.json", &data);
        lab.program(
            "gh",
            &format!("echo \"asked for $*\" >&2; cat '{}'", saved.display()),
        );
        let answer = lab
            .hook(&args(agent, "pre"), &event)
            .unwrap_or_else(|| panic!("no answer for {event}"));
        let command = answer.pointer(at).unwrap().as_str().unwrap();
        assert!(
            command.contains(" wrap ") && command.ends_with(&format!("-- {COMMAND}")),
            "{agent}: {command}"
        );
        let out = send(lab.command("/bin/sh").args(["-c", command]), "");
        assert!(out.status.success());
        assert_eq!(err(&out), "asked for api repos/o/r/actions/runs\n");
        let shown = lab::text(&out);
        assert!(shown.contains("60 records at /runs"), "{agent}: {shown}");
        assert_eq!(lab.ok(&["raw", &run_id(&shown)]), data, "{agent}");
        agents.push(agent);
    }
    let coverage = Lab::new().json(&["hook", "coverage"]);
    for one in coverage["harnesses"].as_array().unwrap() {
        if one["shell"] == "rewrite-before" {
            let id = one["agent"].as_str().unwrap();
            assert!(agents.contains(&id), "{id} has no event in this test");
        }
    }
}

#[cfg(unix)]
#[test]
fn the_other_fields_of_a_command_go_along() {
    let answers: Vec<(&str, Value)> = before(COMMAND)
        .into_iter()
        .map(|(agent, event, _)| (agent, Lab::new().hook(&args(agent, "pre"), &event).unwrap()))
        .collect();
    let of = |agent: &str| &answers.iter().find(|(a, _)| *a == agent).unwrap().1;
    // Codex ignores a new command without this. Its rules still apply after it.
    assert_eq!(
        of("codex")["hookSpecificOutput"]["permissionDecision"],
        "allow"
    );
    assert_eq!(of("cursor")["permission"], "allow");
    assert_eq!(of("cursor")["updated_input"]["working_directory"], "/w");
    assert_eq!(of("cursor")["updated_input"]["block_until_ms"], 30000);
    let grok = &of("grok")["hookSpecificOutput"]["updatedInput"];
    assert_eq!(grok["timeout"], 5000);
    assert_eq!(grok["is_background"], false);
    // No other agent hears a word about permissions.
    for agent in ["gemini", "grok", "devin", "opencode"] {
        let text = of(agent).to_string();
        assert!(
            !text.contains("allow") && !text.contains("ermission"),
            "{agent}: {text}"
        );
    }
}

#[cfg(unix)]
#[test]
fn a_command_that_does_more_than_read_stays_as_it_is() {
    let lab = Lab::new();
    for command in [
        "ls -la",
        "gh pr create --title x",
        "gh api -X DELETE repos/o/r",
        "gh api repos/o/r | tee log",
        "gh api repos/o/r > out.json",
        "gh api $(cat path)",
        "kubectl delete pod x -o json",
        "curl -d a=b https://x",
        "sudo gh api repos/o/r",
        "lyot wrap -- gh api repos/o/r",
        "gh api repos/o/r && rm -rf x",
        "echo 'open",
        "",
    ] {
        for (agent, event, _) in before(command) {
            assert_eq!(
                lab.hook(&args(agent, "pre"), &event),
                None,
                "{agent}: {command}"
            );
        }
    }
}

/// A new command would no longer match the rule that somebody wrote for the old one.
#[cfg(unix)]
#[test]
fn a_command_with_a_rule_stays_as_it_is() {
    let rules = [
        (
            "codex",
            ".codex/rules/default.rules",
            "prefix_rule(pattern=[\"gh\", \"api\"], decision=\"forbidden\")\n",
        ),
        (
            "cursor",
            ".cursor/cli-config.json",
            r#"{"permissions":{"deny":["Shell(gh)"]}}"#,
        ),
        (
            "gemini",
            ".gemini/settings.json",
            r#"{"tools":{"exclude":["run_shell_command(gh)"]}}"#,
        ),
        (
            "grok",
            ".grok/config.toml",
            "[permission]\ndeny=['Bash(gh *)']\n",
        ),
        (
            "devin",
            ".config/devin/config.json",
            r#"{"permissions":{"ask":["Exec(gh)"]}}"#,
        ),
        (
            "opencode",
            ".config/opencode/opencode.json",
            r#"{"permission":{"bash":{"gh *":"deny"}}}"#,
        ),
    ];
    for (agent, event, _) in before(COMMAND) {
        let (_, file, rule) = rules.iter().find(|(a, _, _)| *a == agent).unwrap();
        let lab = Lab::new();
        assert!(
            lab.hook(&args(agent, "pre"), &event).is_some(),
            "{agent} without a rule"
        );
        lab.write(file, rule);
        assert_eq!(
            lab.hook(&args(agent, "pre"), &event),
            None,
            "{agent} with a rule"
        );
        // Rules that Lyot cannot read could say anything.
        lab.write(file, "{ [ nonsense prefix_rule(");
        assert_eq!(
            lab.hook(&args(agent, "pre"), &event),
            None,
            "{agent} with a broken file"
        );
    }
}

/// Exit code 2 blocks the tool call in Codex, Gemini CLI and Goose, so no mistake may end in one.
#[test]
fn nothing_that_goes_wrong_reaches_the_agent() {
    let data = records(60);
    let (_, event, _) = after(&data).swap_remove(0);
    let good = event.to_string();
    let deep = "[".repeat(200_000);
    let lone = good.replace("job-1", "\\ud800");
    // The command line makes no sense.
    let lines: [&[&str]; 13] = [
        &["hook", "run"],
        &["hook", "run", "claude"],
        &["hook", "run", "nobody", "post"],
        &["hook", "run", "claude", "during"],
        &["hook", "run", "claude", "pre"],
        &["hook", "run", "goose", "post"],
        &["hook", "run", "codex", "post", "extra", "words"],
        &["hook", "claude", "--workspace", "../../etc"],
        &["hook", "claude", "--workspace", ""],
        &["--workspace", "a b", "hook", "claude"],
        &["--nonsense", "hook", "run", "codex", "pre"],
        &["hook", "run", "--future=1", "gemini", "pre"],
        &["hook", "run", "codex", "pre", "--what", "--is=this"],
    ];
    std::thread::scope(|all| {
        for args in lines {
            let good = &good;
            all.spawn(move || {
                let out = send(&mut Lab::new().lyot(args), good);
                assert_eq!(answer(&out), None, "{args:?}");
            });
        }
        // The event makes no sense. Each agent gets each of these, in both phases.
        let coverage = Lab::new().json(&["hook", "coverage"]);
        for one in coverage["harnesses"].as_array().unwrap() {
            let agent = one["agent"].as_str().unwrap().to_owned();
            let (deep, lone) = (&deep, &lone);
            all.spawn(move || {
                let lab = Lab::new();
                for event in [
                    "", " ", "{", "{}", "[]", "null", "0", "\"text\"", "nope", "\0\0", deep, lone,
                    r#"{"hook_event_name":7,"tool_name":[],"tool_input":"x","tool_response":0}"#,
                    r#"{"tool_name":"Bash","tool_input":{"command":["gh"]},"tool_response":{"stdout":{}}}"#,
                    r#"{"toolCall":"x","toolResult":[],"result":{},"output":null,"text":1}"#,
                ] {
                    for phase in ["pre", "post"] {
                        let out = send(&mut lab.lyot(&["hook", "run", &agent, phase]), event);
                        let shown: String = event.chars().take(60).collect();
                        let given = answer(&out);
                        assert!(
                            given.is_none() || shown.len() == 60,
                            "{agent} {phase} {shown}: {given:?}"
                        );
                    }
                }
            });
        }
    });
}

#[test]
fn a_hook_with_options_that_make_no_sense_uses_the_usual_ones() {
    let (_, event, _) = after(&records(60)).swap_remove(0);
    for args in [
        &["hook", "claude", "--min-tokens", "many"][..],
        &["hook", "claude", "--min-tokens", "-5"],
        &["hook", "claude", "--cache-hours=99999"],
        &["hook", "claude", "--not-yet-known"],
        &["hook", "claude", "--workspace"],
        &["--json", "hook", "claude"],
    ] {
        assert!(Lab::new().hook(args, &event).is_some(), "{args:?}");
    }
}

#[test]
fn nothing_about_the_storage_reaches_the_agent() {
    let (_, event, _) = after(&records(60)).swap_remove(0);
    let event = event.to_string();
    let run = |lab: &Lab, set: &[(&str, &str)]| {
        let mut command = lab.lyot(&["hook", "claude"]);
        for (name, value) in set {
            command.env(name, value);
        }
        answer(&send(&mut command, &event))
    };
    let lab = Lab::new();
    // Without a place for the original there is no card.
    assert_eq!(run(&lab, &[("LYOT_WORKSPACE", "../../etc")]), None);
    assert_eq!(run(&lab, &[("LYOT_WORKSPACE", "a/b")]), None);
    assert_eq!(run(&lab, &[("LYOT_HOME", "not/absolute")]), None);
    assert_eq!(run(&lab, &[("LYOT_DISABLED", "1")]), None);
    let file = lab.write("file", "");
    assert_eq!(run(&lab, &[("LYOT_HOME", file.to_str().unwrap())]), None);
    let mut homeless = lab.lyot(&["hook", "claude"]);
    homeless.env_remove("HOME").env_remove("USERPROFILE");
    homeless.env_remove("LYOT_HOME");
    // Windows can find the folder without a variable.
    let _ = answer(&send(&mut homeless, &event));

    // A database that is broken. It is somebody's data all the same.
    for broken in [
        "not a database at all, but long enough to have been one ".repeat(40),
        "SQLite format 3\0".to_owned() + &"x".repeat(5000),
    ] {
        let lab = Lab::new();
        assert!(run(&lab, &[]).is_some());
        let file = lab.state.join("default.sqlite3");
        fs::write(&file, &broken).unwrap();
        for end in ["-wal", "-shm"] {
            let _ = fs::remove_file(lab.state.join(format!("default.sqlite3{end}")));
        }
        assert_eq!(run(&lab, &[]), None);
        assert_eq!(fs::read(&file).unwrap(), broken.as_bytes());
    }
    // One with a hole in it. Whatever Lyot can still do with it, the agent sees no error.
    let lab = Lab::new();
    let (_, large, _) = after(&records(2000)).swap_remove(0);
    let large = large.to_string();
    assert!(answer(&send(&mut lab.lyot(&["hook", "claude"]), &large)).is_some());
    // Any other command puts the log into the file.
    lab.ok(&["stats"]);
    let file = lab.state.join("default.sqlite3");
    let mut data = fs::read(&file).unwrap();
    assert!(data.len() > 200_000, "{}", data.len());
    for byte in &mut data[8192..100_000] {
        *byte = 0xff;
    }
    fs::write(&file, &data).unwrap();
    for _ in 0..3 {
        let _ = answer(&send(&mut lab.lyot(&["hook", "claude"]), &large));
    }
}
