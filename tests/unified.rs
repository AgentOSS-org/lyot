//! Where the parser, the hooks and the reports meet. Each of them has its own tests; these are for
//! what one of them does with the work of another.
#![allow(clippy::unwrap_used)]
mod lab;

use lab::{Lab, err, records, run_id, send, text};
use serde_json::{Value, json};
use std::{fs, path::Path};

fn bash(response: &Value) -> Value {
    json!({
        "hook_event_name": "PostToolUse", "tool_name": "Bash",
        "tool_input": {"command": "gh api repos/o/r/actions/runs"}, "tool_response": response,
    })
}

fn card(lab: &Lab, stdout: &str) -> Option<String> {
    let event = bash(&json!({"stdout": stdout, "stderr": "", "interrupted": false}));
    let answer = lab.hook(&["hook", "claude"], &event)?;
    let out = &answer["hookSpecificOutput"]["updatedToolOutput"]["stdout"];
    Some(out.as_str().unwrap().to_owned())
}

/// The files of a folder with what is in them.
fn files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut all: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let name = entry.file_name().into_string().unwrap();
            (name, fs::read(entry.path()).unwrap())
        })
        .collect();
    all.sort();
    all
}

#[test]
fn a_scan_works_right_after_a_hook_and_changes_nothing() {
    let lab = Lab::new();
    assert!(card(&lab, &records(60)).is_some());
    let log = lab.state.join("default.sqlite3-wal");
    assert!(fs::metadata(&log).unwrap().len() > 0, "no log is left");
    let before = files(&lab.state);
    let out = send(&mut lab.lyot(&["discover"]), "[]");
    assert!(out.status.success(), "{}", err(&out));
    assert!(text(&out).contains("local read-only scan"));
    assert_eq!(files(&lab.state), before);

    // A filter that is still only in the log counts too.
    let saved = send(
        &mut lab.lyot(&["profile", "update", "old", "--keep", "id"]),
        "",
    );
    assert!(saved.status.success(), "{}", err(&saved));
    let db = rusqlite::Connection::open(lab.state.join("default.sqlite3")).unwrap();
    db.execute_batch("PRAGMA foreign_keys=OFF; UPDATE revisions SET source='discover';")
        .unwrap();
    drop(db);
    assert!(card(&lab, &records(61)).is_some());
    let data = r#"[{"id":7,"note":"long"}]"#;
    let out = send(&mut lab.lyot(&["discover"]), data);
    assert_eq!(text(&out), "[{\"id\":7}]\n", "{}", err(&out));
    assert!(err(&out).contains("lyot profile apply discover"));
    // With an option it can only be the new command.
    let out = send(&mut lab.lyot(&["discover", "--all"]), data);
    assert!(text(&out).contains("local read-only scan"), "{}", err(&out));
}

#[test]
fn the_command_that_a_scan_suggests_works() {
    let lab = Lab::new();
    for agent in ["claude", "codex", "opencode", "cursor"] {
        let found = lab.json(&["discover", "--agent", agent]);
        let next = found["next"].as_str().unwrap();
        let mut args: Vec<&str> = next.split(' ').skip(1).collect();
        args.push("--dry-run");
        lab.ok(&args);
    }
}

#[test]
fn reading_all_of_a_spilled_result_costs_all_of_it() {
    let lab = Lab::new();
    let full = records(400);
    let file = lab.write("tool-results/run.json", &full);
    let event = bash(&json!({
        "stdout": &full[..2000], "stderr": "", "interrupted": false,
        "persistedOutputPath": file, "persistedOutputSize": full.len(),
    }));
    let answer = lab.hook(&["hook", "claude"], &event).unwrap();
    let shown = answer["hookSpecificOutput"]["updatedToolOutput"]["stdout"]
        .as_str()
        .unwrap()
        .to_owned();
    let all = i64::try_from(lyot::engine::tokens(&full, "o200k_base").unwrap()).unwrap();
    let before = lab.json(&["stats"]);
    let counted = before["input_tokens"].as_i64().unwrap();
    assert!(
        counted * 4 < all,
        "savings count from the preview: {before}"
    );

    assert_eq!(lab.ok(&["raw", &run_id(&shown)]), full);
    let after = lab.json(&["stats"]);
    assert_eq!(after["recovered_tokens"], all);
    assert_eq!(
        after["net_saved_tokens"].as_i64().unwrap(),
        before["net_saved_tokens"].as_i64().unwrap() - all
    );
}

#[test]
fn a_hook_run_remembers_its_parser() {
    let lab = Lab::new();
    // Read as one JSON document, the pointer would mean the inner record.
    let long = "word ".repeat(4000);
    let line = json!({"id": 1, "0": {"id": 2}, "note": long});
    let other = json!({"id": 3, "0": {"id": 4}, "note": "short"});
    let id = run_id(&card(&lab, &format!("{line}\n{other}\n")).unwrap());
    for args in [
        &["show", &id, "/1/id"][..],
        &["replay", &id, "--path", "/1/id"],
    ] {
        assert_eq!(lab.ok(args), "3\n");
    }
    let yaml = format!("- id: 1\n  note: \"{long}\"\n- id: 2\n  note: short\n");
    let id = run_id(&card(&lab, &yaml).unwrap());
    assert_eq!(lab.ok(&["replay", &id, "--path", "/1/id"]), "2\n");
    assert_eq!(
        lab.ok(&["replay", &id, "--keep", "id", "--limit", "1"]),
        "[{\"id\":1}]\n"
    );
}

#[test]
fn hooks_and_scans_leave_ordinary_output_alone() {
    let lab = Lab::new();
    let log: String = (0..900)
        .map(|n| {
            format!(
                "{}: step {n} of the build\n",
                ["INFO", "WARN", "ERROR"][n % 3]
            )
        })
        .collect();
    let du: String = (0..900)
        .map(|n| format!("{}\t./src/part{n}\n", n * 4))
        .collect();
    let stat: String = (0..900)
        .map(|n| format!("{n}\t{}\tsrc/file{n}.rs\n", n % 7))
        .collect();
    let mut blocks = Vec::new();
    for (at, plain) in [log, du, stat].iter().enumerate() {
        assert!(card(&lab, plain).is_none(), "{}", &plain[..60]);
        blocks
            .push(json!({"type": "tool_result", "tool_use_id": at.to_string(), "content": plain}));
    }
    let real = records(60);
    blocks.push(json!({"type": "tool_result", "tool_use_id": "real", "content": real}));
    let record = json!({"type": "user", "cwd": lab.work, "message": {"content": blocks}});
    lab.write(".claude/projects/p/s.jsonl", &record.to_string());
    let found = lab.json(&["discover", "--agent", "claude"]);
    assert_eq!(found["payloads"], 1, "{found}");
    assert_eq!(found["skipped"], 3);
}

#[test]
fn a_new_option_before_a_word_is_not_a_command() {
    let lab = Lab::new();
    fs::write(lab.work.join("wrap.json"), r#"[{"wrap":2},{"wrap":1}]"#).unwrap();
    // `wrap` is a field here, and the file after it is no program.
    assert_eq!(
        lab.ok(&["--sort", "wrap", "--limit", "1", "wrap.json"]),
        "[{\"wrap\":1}]\n"
    );
    let out = send(&mut lab.lyot(&["init", "--mixed", "--status"]), "");
    assert_eq!(out.status.code(), Some(2));
    assert!(text(&out).is_empty(), "{}", text(&out));
}
