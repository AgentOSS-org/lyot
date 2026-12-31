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
            .env_remove("CLAUDE_CONFIG_DIR")
            .env_remove("CODEX_HOME")
            .env("XDG_DATA_HOME", self.root.join(".local/share"))
            .env("XDG_CONFIG_HOME", self.root.join(".config"))
            .env("APPDATA", self.root.join(".config"))
            .env("LYOT_WORKSPACE", "default")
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

#[test]
fn exclusive_exports_and_numbering() {
    let lab = Lab::new();
    for (command, flag, stem) in [
        ("hello", "--save", "lyot-card"),
        ("stats", "--share", "lyot-stats"),
    ] {
        let first = format!("{stem}.png");
        fs::write(lab.root.join(&first), b"notes").unwrap();
        for n in [2, 3] {
            let out = lab.json(&[command, flag], "");
            assert_eq!(out["image"], format!("{stem}-{n}.png"));
            check_png(&lab.root.join(out["image"].as_str().unwrap()));
        }
        let (code, out, err) = lab.run(&[command, flag, &first], "");
        assert_eq!(code, 2);
        assert!(out.is_empty() && err.contains("--force"));
        assert_eq!(fs::read(lab.root.join(&first)).unwrap(), b"notes");
        lab.ok(&[command, flag, &first, "--force"], "");
        check_png(&lab.root.join(&first));
    }
}

#[cfg(unix)]
#[test]
fn exports_never_write_through_links_even_with_force() {
    use std::os::unix::fs::symlink;
    let lab = Lab::new();
    let target = lab.root.join("private");
    let link = lab.root.join("lyot-stats.png");
    symlink(&target, &link).unwrap();
    assert_eq!(
        lab.json(&["stats", "--save"], "")["image"],
        "lyot-stats-2.png"
    );
    assert!(!target.exists());
    fs::write(&target, b"keep me").unwrap();
    for cmd in ["stats", "hello"] {
        for force in [false, true] {
            let mut args = vec![cmd, "--save", "lyot-stats.png"];
            if force {
                args.push("--force");
            }
            assert_eq!(lab.run(&args, "").0, 2);
            assert!(link.is_symlink());
            assert_eq!(fs::read(&target).unwrap(), b"keep me");
        }
    }
}

#[test]
fn gross_net_and_alias_contracts() {
    let lab = Lab::new();
    let input = r#"[{"id":7,"detail":"build report should stay private"}]"#;
    let run = lab.json(
        &[
            "--cache-hours",
            "1",
            "--keep",
            "id",
            "--source",
            "private.ci",
        ],
        input,
    );
    let id = run["entry"]["id"].as_str().unwrap();
    let first = run["output"]["output_tokens"].as_i64().unwrap();
    let original = run["output"]["input_tokens"].as_i64().unwrap();
    assert_eq!(
        lab.ok(&["replay", id, "--info"], ""),
        lab.ok(&["inspect", id], "")
    );
    for args in [
        &["replay", id, "--path", "/bad"][..],
        &["replay", id, "--raw", "--keep", "id"],
        &["replay", id, "--raw", "--info"],
    ] {
        let (code, out, _) = lab.run(args, "");
        assert!(code != 0 && out.is_empty());
    }
    assert_eq!(lab.json(&["stats"], "")["recovery_reads"], 0);
    assert_eq!(lab.ok(&["raw", id], ""), input);
    let stats = lab.json(&["stats"], "");
    assert_eq!(stats["gross_saved_tokens"], original - first);
    assert_eq!(stats["recovered_tokens"], original);
    assert_eq!(stats["net_saved_tokens"], -first);
    assert_eq!(stats["today"]["net_saved_tokens"], -first);
    assert_eq!(lab.ok(&["replay", id, "--raw"], ""), input);
    assert_eq!(lab.ok(&["replay", id, "--path", "/0/id"], ""), "7\n");
    assert_eq!(lab.ok(&["show", id, "/0/id"], ""), "7\n");
    assert_eq!(
        lab.ok(&["replay", id, "--keep", "id"], ""),
        lab.ok(&["replay", id, "--original"], "")
    );
    let recovered = 2 * original + 2 + 2 * first;
    let summary = lab.json(&["stats", "--share"], "");
    assert_eq!(summary["recovered_tokens"], recovered);
    assert_eq!(summary["recovery_reads"], 6);
    assert_eq!(summary["calls"], 1);
    assert!(!summary.to_string().contains("private.ci"));
    let rows = lab.json(&["stats", "--by", "source"], "");
    assert_eq!(rows["rows"][0]["name"], "private.ci");
    assert_eq!(
        rows["rows"][0]["net_saved_tokens"],
        original - first - recovered
    );
    let daily = lab.json(&["stats", "--daily", "--days", "3"], "");
    assert_eq!(daily["points"].as_array().unwrap().len(), 3);
    assert_eq!(daily["points"][2]["recovered_tokens"], recovered);
    assert_eq!(lab.run(&["stats", "--reset"], "").0, 2);
    lab.ok(&["stats", "--reset", "--yes"], "");
    assert_eq!(lab.json(&["stats"], "")["recovered_tokens"], 0);
    assert_eq!(lab.ok(&["raw", id], ""), input);
    assert_eq!(lab.json(&["stats"], "")["net_saved_tokens"], -original);
    lab.ok(&["reset-usage", "--yes"], "");
    assert_eq!(lab.json(&["stats"], "")["recovery_reads"], 0);
}

#[test]
fn growth_and_samples_are_labelled() {
    let lab = Lab::new();
    assert!(lab.ok(&["hello"], "").contains("SAMPLE"));
    assert!(lab.ok(&["demo"], "").contains("SAMPLE"));
    assert_eq!(lab.json(&["stats"], "")["runs"], 0);
    lab.ok(&["--format", "table", "--keep", "a"], r#"[{"a":1}]"#);
    let saved = lab.json(&["stats", "--share"], "");
    assert_eq!(saved["net_saved_tokens"], -6);
    assert_eq!(saved["reduction"], "-100.0%");
    assert!(lab.ok(&["stats", "--save"], "").contains("+6 more tokens"));
}

#[test]
fn help_fits_a_short_terminal_and_links_to_all_commands() {
    let lab = Lab::new();
    let help = lab.ok(&["--help"], "");
    assert!(help.lines().all(|l| l.chars().count() <= 80) && help.lines().count() <= 18);
    assert!(help.contains("Get Started:") && help.contains("Manage:") && help.contains("setup"));
    for name in ["init", "try", "stats", "discover", "replay"] {
        assert!(help.contains(name));
    }
    let full = lab.ok(&["help", "--all"], "");
    for name in [
        "profile apply",
        "hook install",
        "reset-usage",
        "inspect",
        "raw",
        "schema repair",
        "--tokenizer",
    ] {
        assert!(full.contains(name));
    }
    assert!(!lab.state.exists());
}

#[test]
fn legacy_discover_cannot_start_a_scan() {
    let lab = Lab::new();
    let input = r#"[{"id":7,"note":"secret"}]"#;
    lab.ok(&["profile", "update", "old", "--keep", "id"], "");
    let db = Connection::open(lab.state.join("default.sqlite3")).unwrap();
    db.execute("INSERT INTO revisions SELECT 'discover',version,undo_to,profile FROM revisions WHERE source='old'",[]).unwrap();
    drop(db);
    let explicit = lab.ok(&["profile", "apply", "discover"], input);
    let (code, piped, note) = lab.run(&["discover"], input);
    assert_eq!(code, 0, "{note}");
    assert_eq!(explicit, "[{\"id\":7}]\n");
    assert_eq!(piped, explicit);
    assert!(note.contains("lyot profile apply discover"));
    assert_eq!(
        lab.run(&["profile", "apply", "absent", "--keep", "id"], input)
            .0,
        4
    );
}

#[test]
fn discover_reads_uncheckpointed_profiles_without_writing_usage() {
    use rusqlite::config::DbConfig;

    let lab = Lab::new();
    lab.ok(&["profile", "update", "old", "--keep", "id"], "");
    let path = lab.state.join("default.sqlite3");
    let wal = lab.state.join("default.sqlite3-wal");
    // Match the hooks' close policy. Both ordinary usage and a newly saved
    // legacy filter can be committed only in the WAL when discover starts.
    let write = |sql: &str| {
        let db = Connection::open(&path).unwrap();
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .unwrap();
        db.execute_batch(sql).unwrap();
    };
    write("INSERT INTO usage_local VALUES('hook.test',1,3000,150,unixepoch())");
    let main_before = fs::read(&path).unwrap();
    let wal_before = fs::read(&wal).unwrap();
    assert!(!wal_before.is_empty());
    assert_eq!(lab.json(&["discover"], "")["sessions"], 0);
    assert_eq!(fs::read(&path).unwrap(), main_before);
    assert_eq!(fs::read(&wal).unwrap(), wal_before);
    write(
        "INSERT INTO revisions SELECT 'discover',version,undo_to,profile FROM revisions WHERE source='old'",
    );
    assert_eq!(fs::read(&path).unwrap(), main_before);
    let (code, out, note) = lab.run(&["discover"], r#"[{"id":7,"note":"secret"}]"#);
    assert_eq!(code, 0, "{note}");
    assert_eq!(out, "[{\"id\":7}]\n");
    assert!(note.contains("lyot profile apply discover"));
}

fn transcript(lab: &Lab, rel: &str, items: &[Value]) {
    let path = lab.root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let content = items
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    fs::write(path, content).unwrap();
}

#[test]
fn discover_scans_real_layouts_with_no_private_output_or_writes() {
    let lab = Lab::new();
    let payload = json!([{"id":1,"secret_field":"canary ".repeat(3000)}]).to_string();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis();
    let claude = json!({"sessionId":"hidden","type":"user","cwd":lab.root,"message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"T1","content":[{"type":"text","text":payload}]}]}});
    let mut old = claude.clone();
    old["timestamp"] = json!("2001-02-03T00:00:00.000Z");
    old["message"]["content"][0]["tool_use_id"] = json!("T0");
    let mut other = claude.clone();
    other["cwd"] = json!("/outside");
    other["sessionId"] = json!("other");
    other["message"]["content"][0]["tool_use_id"] = json!("T2");
    transcript(
        &lab,
        ".claude/projects/hidden/session.jsonl",
        &[old, claude.clone(), claude, other],
    );
    transcript(
        &lab,
        ".codex/sessions/2026/12/31/rollout-id.jsonl",
        &[
            json!({"type":"session_meta","payload":{"id":"hidden","cwd":lab.root}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"abc","output":format!("Exit code: 0\nWall time: 0.5 seconds\nOutput:\n{payload}")}}),
            json!({"type":"response_item","payload":{"type":"function_call_output","call_id":"skip","output":"[Lyot intercepted a response]"}}),
            json!({"type":"response_item","payload":{"type":"message","role":"user","content":payload}}),
        ],
    );
    let op = lab.root.join(".local/share/opencode/opencode.db");
    let cursor = lab
        .root
        .join(if cfg!(target_os = "macos") {
            "Library/Application Support"
        } else {
            ".config"
        })
        .join("Cursor/User/globalStorage/state.vscdb");
    for db in [&op, &cursor] {
        fs::create_dir_all(db.parent().unwrap()).unwrap();
    }
    {
        let db = Connection::open(&op).unwrap();
        db.execute_batch("CREATE TABLE session(id TEXT,directory TEXT);CREATE TABLE part(session_id TEXT,time_created INTEGER,data TEXT);").unwrap();
        db.execute(
            "INSERT INTO session VALUES('hidden',?1)",
            [lab.root.to_str().unwrap()],
        )
        .unwrap();
        let part = json!({"type":"tool","callID":"C1","tool":"bash","state":{"status":"completed","output":payload,"metadata":{"exit":0}}});
        db.execute(
            "INSERT INTO part VALUES('hidden',?1,?2)",
            rusqlite::params![i64::try_from(now).unwrap(), part.to_string()],
        )
        .unwrap();
    }
    {
        let db = Connection::open(&cursor).unwrap();
        db.execute_batch("CREATE TABLE cursorDiskKV(key TEXT PRIMARY KEY,value BLOB);")
            .unwrap();
        let composer = json!({"workspaceIdentifier":{"uri":{"fsPath":lab.root}}});
        let bubble = json!({"createdAt":now,"toolFormerData":{"toolCallId":"C1","name":"run_terminal_cmd","status":"completed","result":json!({"output":payload,"exitCodeV2":0}).to_string()}});
        db.execute(
            "INSERT INTO cursorDiskKV VALUES('composerData:c1',?1),('bubbleId:c1:b1',?2)",
            [composer.to_string(), bubble.to_string()],
        )
        .unwrap();
    }
    let before = [fs::read(&op).unwrap(), fs::read(&cursor).unwrap()];
    let result = lab.json(&["discover"], "");
    assert_eq!(result["sessions"], 4, "{result}");
    assert_eq!(result["tool_calls"], 5);
    assert_eq!(result["skipped"], 2);
    assert_eq!(result["by_format"]["JSON"]["payloads"], 4);
    let tokens = lyot::engine::tokens(&payload, "o200k_base").unwrap();
    assert_eq!(result["input_tokens"], 4 * tokens);
    let cards = result["card_tokens"].as_u64().unwrap();
    assert!(cards > 0);
    assert_eq!(
        result["recoverable_tokens"],
        result["input_tokens"].as_u64().unwrap() - cards
    );
    for agent in ["codex", "claude", "opencode", "cursor"] {
        let single = lab.json(&["discover", "--agent", agent], "");
        assert_eq!(single["next"], format!("lyot init -g --agent {agent}"));
        assert_eq!(single["input_tokens"], tokens);
        assert_eq!(single["card_tokens"], cards / 4);
    }
    let plain = lab.ok(&["discover", "--all"], "");
    assert!(
        plain.contains("5 large results") && plain.contains("lyot init -g --agent claude"),
        "{plain}"
    );
    for needle in [
        "canary",
        "secret_field",
        "hidden",
        lab.root.to_str().unwrap(),
    ] {
        assert!(!result.to_string().contains(needle) && !plain.contains(needle));
    }
    assert!(!lab.state.exists());
    for (path, bytes) in [&op, &cursor].into_iter().zip(before) {
        assert_eq!(fs::read(path).unwrap(), bytes);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
    lab.ok(&["--keep", "id"], &payload);
    let store = lab.state.join("default.sqlite3");
    let before = fs::read(&store).unwrap();
    lab.ok(&["discover"], "");
    assert_eq!(fs::read(store).unwrap(), before);
    assert_eq!(
        fs::read_dir(&lab.state).unwrap().count(),
        if cfg!(windows) { 2 } else { 1 }
    );
}

#[test]
fn discover_measures_all_formats_and_skips_incomplete_or_small_records() {
    let lab = Lab::new();
    let blob = "private ".repeat(3000);
    let data = [
        ("JSON", json!([{"id":1,"detail":blob}]).to_string()),
        (
            "JSONL",
            format!("{{\"id\":1,\"detail\":\"{blob}\"}}\n{{\"id\":2,\"detail\":\"ok\"}}"),
        ),
        (
            "YAML",
            format!("- id: 1\n  detail: \"{blob}\"\n- id: 2\n  detail: ok"),
        ),
        (
            "XML",
            format!("<items><item><id>1</id><detail>{blob}</detail></item></items>"),
        ),
        ("TOML", format!("[[item]]\nid = 1\ndetail = \"{blob}\"")),
        ("CSV", format!("id,detail\n1,{blob}\n2,ok\n3,ok")),
        ("TSV", format!("id\tdetail\n1\t{blob}\n2\tok\n3\tok")),
    ];
    let mut blocks = data
        .iter()
        .map(|(id, text)| json!({"type":"tool_result","content":text,"tool_use_id":id}))
        .collect::<Vec<_>>();
    for (id, text) in [
        ("tiny", "{}"),
        ("broken", "["),
        ("missing", "<persisted-output>private</persisted-output>"),
    ] {
        blocks.push(json!({"type":"tool_result","content":text,"tool_use_id":id}));
    }
    blocks.push(
        json!({"type":"tool_result","content":data[0].1,"truncated":true,"tool_use_id":"cut"}),
    );
    transcript(
        &lab,
        ".claude/projects/group/id.jsonl",
        &[json!({"type":"user","cwd":lab.root,"message":{"content":blocks}})],
    );
    let report = lab.json(&["discover", "--agent", "claude", "--days", "1"], "");
    assert_eq!(report["payloads"], 7, "{report}");
    assert_eq!(report["skipped"], 4);
    for (format, text) in data {
        assert_eq!(
            report["by_format"][format]["input_tokens"],
            lyot::engine::tokens(&text, "o200k_base").unwrap(),
            "{format}"
        );
    }
    assert!(!lab.state.exists());
}
