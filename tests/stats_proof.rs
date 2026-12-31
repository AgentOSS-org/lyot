//! End-to-end tests for persistent local token-savings tracking, per-format breakdown,
//! shareable PNG proof cards (`lyot stats --save`), and upgrading legacy v0.1.x databases.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Lab {
    _dir: tempfile::TempDir,
    root: PathBuf,
    state: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let state = root.join("state");
        Self {
            _dir: dir,
            root,
            state,
        }
    }

    fn run(&self, args: &[&str], input: &str) -> (i32, String, String) {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_lyot"));
        cmd.current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("LYOT_HOME", &self.state)
            .env("TERM", "dumb")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd.spawn().unwrap();
        if !input.is_empty() {
            let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        } else {
            drop(child.stdin.take());
        }
        let out = child.wait_with_output().unwrap();
        (
            out.status.code().unwrap(),
            String::from_utf8(out.stdout).unwrap(),
            String::from_utf8(out.stderr).unwrap(),
        )
    }

    fn ok(&self, args: &[&str], input: &str) -> String {
        let (code, out, err) = self.run(args, input);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    }

    fn json(&self, args: &[&str], input: &str) -> Value {
        let mut all = vec!["--json"];
        all.extend_from_slice(args);
        serde_json::from_str(&self.ok(&all, input)).unwrap()
    }
}

fn check_png(path: &Path) {
    let bytes = fs::read(path).unwrap();
    assert!(
        bytes.len() > 2_000,
        "PNG unexpectedly tiny: {}",
        bytes.len()
    );
    assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n", "missing PNG header");
    let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
    let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
    assert_eq!((width, height), (1200, 630));
}

#[test]
fn multi_format_stats_persist_across_clear_and_render_png_proof_card() {
    let lab = Lab::new();

    // Empty state is truthful and clean.
    let empty = lab.json(&["stats"], "");
    assert_eq!(empty["runs"], 0);
    assert_eq!(empty["saved_tokens"], 0);
    assert_eq!(empty["by_format"], json!([]));

    // Build realistic multi-format inputs with private values that must never appear in stats.
    let json_rows: Vec<Value> = (0..120)
        .map(|i| {
            json!({
                "id": i,
                "status": if i % 5 == 0 { "failed" } else { "ok" },
                "secret_blob": format!("canary-json-{i}-{}", "padding ".repeat(24))
            })
        })
        .collect();
    let json_input = serde_json::to_string(&json!({"runs": json_rows})).unwrap();

    let mut xml_input = String::from("<testsuite name=\"ci\">");
    for i in 0..20 {
        xml_input.push_str(&format!(
            "<testcase name=\"test_{i}\" status=\"ok\"><system-out>canary-xml-{i} {}</system-out></testcase>",
            "verbose log output ".repeat(15)
        ));
    }
    xml_input.push_str("</testsuite>");

    let mut yaml_input = String::new();
    for i in 0..15 {
        yaml_input.push_str(&format!(
            "- name: pod-{i}\n  phase: Running\n  annotations: \"canary-yaml-{i} {}\"\n",
            "kubernetes metadata ".repeat(12)
        ));
    }

    let mut toml_input = String::new();
    for i in 0..12 {
        toml_input.push_str(&format!(
            "[[package]]\nname = \"crate-{i}\"\nversion = \"1.0.{i}\"\nchecksum = \"canary-toml-{i}-{}\"\n",
            "a1b2c3d4".repeat(12)
        ));
    }

    let mut csv_input = String::from("id,region,detail\n");
    for i in 0..20 {
        csv_input.push_str(&format!(
            "{i},us-east,\"canary-csv-{i} {}\"\n",
            "long billing description ".repeat(10)
        ));
    }

    // Track runs across 5 formats.
    let first = lab.json(
        &[
            "--source",
            "private.ci.runs",
            "--rows",
            "/runs",
            "--keep",
            "id,status",
            "--cache-hours",
            "1",
        ],
        &json_input,
    );
    let entry_id = first["entry"]["id"].as_str().unwrap();

    // --stateless and replay must NOT inflate counters.
    lab.ok(
        &["--stateless", "--rows", "/runs", "--keep", "id"],
        &json_input,
    );
    lab.ok(&["replay", entry_id], "");

    lab.ok(
        &[
            "--source",
            "private.junit",
            "--rows",
            "/testcase",
            "--keep",
            "@name,@status",
        ],
        &xml_input,
    );
    lab.ok(
        &["--source", "private.k8s", "--keep", "name,phase"],
        &yaml_input,
    );
    lab.ok(
        &[
            "--source",
            "private.lock",
            "--rows",
            "/package",
            "--keep",
            "name,version",
        ],
        &toml_input,
    );
    lab.ok(
        &["--source", "private.billing", "--keep", "id,region"],
        &csv_input,
    );

    // Claude Code PostToolUse hook interception also counts automatically.
    let big_hook_json = serde_json::to_string(&json!({
        "hook_event_name": "PostToolUse",
        "tool_name": "Bash",
        "tool_input": {"command": "gh api repos/org/app/actions/runs"},
        "tool_response": {"stdout": json_input, "stderr": "", "interrupted": false}
    }))
    .unwrap();
    let (code, hook_out, hook_err) = lab.run(&["hook", "claude"], &big_hook_json);
    assert_eq!(code, 0, "{hook_err}");
    assert!(hook_out.contains("updatedToolOutput"), "{hook_out}");

    // Clearing history must preserve lifetime, daily, and per-format stats.
    lab.ok(&["clear", "--yes"], "");
    assert_eq!(lab.json(&["history"], ""), json!([]));

    let stats = lab.json(&["stats"], "");
    let serialized = serde_json::to_string(&stats).unwrap();
    assert!(!serialized.contains("private."), "{serialized}");
    assert!(!serialized.contains("canary-"), "{serialized}");

    assert_eq!(stats["runs"], 6);
    assert_eq!(stats["retained_runs"], 0);
    assert_eq!(stats["all_time"]["calls"], 6);
    assert_eq!(stats["today"]["calls"], 6);
    assert_eq!(stats["last_7_days"]["calls"], 6);
    assert_eq!(stats["cached"], 0);
    let saved = stats["saved_tokens"].as_u64().unwrap();
    let input = stats["input_tokens"].as_u64().unwrap();
    let output = stats["output_tokens"].as_u64().unwrap();
    assert_eq!(saved, input.saturating_sub(output));
    assert!(saved > 1_000, "expected meaningful savings: {stats}");
    let pct = stats["reduction"]
        .as_str()
        .unwrap()
        .strip_suffix('%')
        .unwrap()
        .parse::<f64>()
        .unwrap();
    assert!(pct > 50.0, "{stats}");

    let by_format = stats["by_format"].as_array().unwrap();
    assert_eq!(by_format.len(), 5, "{by_format:?}");
    let names: Vec<&str> = by_format
        .iter()
        .map(|row| row["format"].as_str().unwrap())
        .collect();
    for expected in ["JSON", "XML", "YAML", "TOML", "CSV"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }
    // Sorted by saved tokens (input - output) descending.
    let saved_seq: Vec<i64> = by_format
        .iter()
        .map(|row| row["input"].as_i64().unwrap() - row["output"].as_i64().unwrap())
        .collect();
    assert!(
        saved_seq.windows(2).all(|w| w[0] >= w[1]),
        "by_format not sorted descending: {saved_seq:?}"
    );
    let json_row = by_format.iter().find(|r| r["format"] == "JSON").unwrap();
    assert_eq!(json_row["calls"], 2, "direct JSON run + hook JSON run");

    // Save shareable PNG proof card (default path and explicit path, plus --json mode).
    let default_out = lab.ok(&["stats", "--save"], "");
    assert!(
        default_out.contains("Saved ") && default_out.contains("lyot-stats.png"),
        "{default_out}"
    );
    check_png(&lab.root.join("lyot-stats.png"));

    let custom = lab.root.join("proof-card.png");
    let custom_out = lab.ok(&["stats", "--save", custom.to_str().unwrap()], "");
    assert!(custom_out.contains("proof-card.png"), "{custom_out}");
    check_png(&custom);

    let custom_json_path = lab.root.join("proof-card-json.png");
    let saved_json = lab.json(&["stats", "--save", custom_json_path.to_str().unwrap()], "");
    assert_eq!(saved_json["image"], custom_json_path.to_str().unwrap());
    assert_eq!(saved_json["calls"], 6);
    check_png(&custom_json_path);

    // Promoted `lyot usage` shows per-source breakdown and daily trend, and reset-usage wipes all.
    let usage = lab.json(&["usage"], "");
    assert_eq!(usage["totals"]["calls"], 6);
    let trend = lab.json(&["usage", "--trend", "private.junit", "--days", "7"], "");
    assert_eq!(trend["points"].as_array().unwrap().len(), 7);
    assert_eq!(trend["points"][6]["calls"], 1);

    lab.ok(&["reset-usage", "--yes"], "");
    let after = lab.json(&["stats"], "");
    assert_eq!(after["runs"], 0);
    assert_eq!(after["by_format"], json!([]));
    assert_eq!(lab.json(&["usage"], "")["total"], 0);
}

#[test]
fn upgrades_legacy_v01x_database_without_losing_counters() {
    let lab = Lab::new();
    fs::create_dir_all(&lab.state).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&lab.state, fs::Permissions::from_mode(0o700)).unwrap();
    }

    let db_path = lab.state.join("default.sqlite3");
    let db = Connection::open(&db_path).unwrap();
    db.execute_batch(include_str!("../src/store/schema.sql"))
        .unwrap();
    db.execute_batch(
        "CREATE TABLE usage_local(source TEXT PRIMARY KEY, calls INTEGER NOT NULL, input INTEGER NOT NULL, output INTEGER NOT NULL, updated INTEGER NOT NULL) STRICT, WITHOUT ROWID;
         CREATE TABLE usage_days(source TEXT NOT NULL, day INTEGER NOT NULL, calls INTEGER NOT NULL, input INTEGER NOT NULL, output INTEGER NOT NULL, PRIMARY KEY(source, day)) STRICT, WITHOUT ROWID;
         CREATE TABLE enrollment(id INTEGER PRIMARY KEY CHECK(id=1), project TEXT NOT NULL);
         CREATE TABLE usage_pending(source TEXT PRIMARY KEY, dirty INTEGER NOT NULL DEFAULT 1);
         CREATE TABLE pending_days(source TEXT NOT NULL, day INTEGER NOT NULL, dirty INTEGER NOT NULL DEFAULT 1, PRIMARY KEY(source, day));
         CREATE TRIGGER count_success AFTER INSERT ON events BEGIN
           INSERT INTO usage_local(source, calls, input, output, updated) VALUES(NEW.source, 1, NEW.input_tokens, NEW.output_tokens, NEW.created)
             ON CONFLICT(source) DO UPDATE SET calls=calls+1, input=input+excluded.input, output=output+excluded.output, updated=max(updated,excluded.updated);
           INSERT INTO usage_days(source, day, calls, input, output) VALUES(NEW.source, NEW.created - (NEW.created % 86400), 1, NEW.input_tokens, NEW.output_tokens)
             ON CONFLICT(source, day) DO UPDATE SET calls=calls+1, input=input+excluded.input, output=output+excluded.output;
           INSERT INTO usage_pending(source, dirty) VALUES(NEW.source, 1) ON CONFLICT(source) DO UPDATE SET dirty=1;
         END;
         INSERT INTO usage_local(source, calls, input, output, updated) VALUES('old.ci', 42, 50000, 1200, unixepoch());
         INSERT INTO usage_days(source, day, calls, input, output) VALUES('old.ci', (unixepoch() / 86400) * 86400, 5, 6000, 200);",
    )
    .unwrap();
    drop(db);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&db_path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    // Reading stats on the legacy DB preserves pre-upgrade counters seamlessly.
    let before = lab.json(&["stats"], "");
    assert_eq!(before["runs"], 42);
    assert_eq!(before["input_tokens"], 50000);
    assert_eq!(before["output_tokens"], 1200);
    assert_eq!(before["saved_tokens"], 48800);
    assert_eq!(before["today"]["calls"], 5);

    // Running a new command upgrades cleanly and tracks the new format too.
    lab.ok(
        &["--source", "new.xml", "--keep", "item.name"],
        "<items><item><name>alpha</name><noise>dropped text</noise></item></items>",
    );
    let after = lab.json(&["stats"], "");
    assert_eq!(after["runs"], 43);
    assert_eq!(after["today"]["calls"], 6);
    let formats = after["by_format"].as_array().unwrap();
    assert_eq!(formats.len(), 1);
    assert_eq!(formats[0]["format"], "XML");
    assert_eq!(formats[0]["calls"], 1);
}
