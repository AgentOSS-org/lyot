//! What an agent meets when it guesses, and that the answer gets it to a
//! working command on the next try.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

const RUNS: &str = r#"{"next_cursor":"canary","runs":[{"id":7,"status":"ok","conclusion":"success"},{"id":8,"status":"fail","conclusion":"failure"}]}"#;
const TINY: &str = r#"[{"id":7,"status":"ok"},{"id":8,"status":"fail"}]"#;

struct Lab {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

/// Exit code, stdout and stderr.
type Done = (i32, String, String);

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        Self { _dir: dir, root }
    }
    fn command(&self) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_lyot"));
        command
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("LYOT_HOME", self.root.join("state"));
        for name in ["LYOT_AGENT", "LYOT_WORKSPACE", "LYOT_PROJECT"] {
            command.env_remove(name);
        }
        command
    }
    fn finish(command: &mut Command, input: &str) -> Done {
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A refusal can come before stdin is read, so this can fail.
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (
            out.status.code().unwrap(),
            text(out.stdout),
            text(out.stderr),
        )
    }
    fn run(&self, args: &[&str], input: &str) -> Done {
        Self::finish(self.command().args(args), input)
    }
    /// Stdout of a command that works.
    fn ok(&self, args: &[&str], input: &str) -> String {
        let (code, out, err) = self.run(args, input);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    }
    /// Stderr of a command that fails with this code and prints nothing.
    fn refused(&self, args: &[&str], input: &str, code: i32) -> String {
        let (got, out, err) = self.run(args, input);
        assert_eq!((got, out.as_str()), (code, ""), "{args:?}: {err}");
        assert!(!err.contains("canary"), "{err}");
        err
    }
}

fn json(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn a_guessed_option_is_named_with_the_one_to_use() {
    let lab = Lab::new();
    for (option, hint) in [
        ("--select", "Use --keep a,b (commas, no spaces)."),
        ("--fields", "Use --keep a,b (commas, no spaces)."),
        ("--columns", "Use --keep a,b (commas, no spaces)."),
        (
            "--filter",
            "Use --where 'field=value' (repeat --where for AND).",
        ),
        (
            "--query",
            "Use --where 'field=value' (repeat --where for AND).",
        ),
        ("--path", "Use --rows /pointer."),
        ("--drop", "Use --exclude field."),
        ("-o", "Use --format compact|table|lines|json."),
        ("--output", "Use --format compact|table|lines|json."),
        ("-f", "Use --format compact|table|lines|json."),
        (
            "--limit",
            "Lyot does not limit rows; use --where, or pipe --format lines into head.",
        ),
        (
            "--file",
            "Redirect files with < FILE, or use lyot try FILE.",
        ),
    ] {
        let said = format!("Unknown option \"{option}\". {hint}");
        let error = lab.refused(&["--stateless", option, "canary"], TINY, 2);
        assert_eq!(error, format!("E_INVALID  {said}\n"));
        let error = lab.refused(&["--json", option, "canary"], TINY, 2);
        assert_eq!(json(&error)["error"]["message"], said);
        // The value is never repeated, however it is attached.
        if option.starts_with("--") {
            lab.refused(&[&format!("{option}=canary")], TINY, 2);
        }
    }
    let error = lab.refused(&["--bogus"], TINY, 2);
    let said = "E_INVALID  Unknown option \"--bogus\". Run lyot --help to see options.\n";
    assert!(error.starts_with(said), "{error}");
    let error = lab.refused(&["--kep", "id"], TINY, 2);
    let said = "Unknown option \"--kep\". Did you mean --keep?";
    assert!(error.contains(said), "{error}");
}

#[test]
fn a_hint_never_names_an_option_that_the_command_lacks() {
    let lab = Lab::new();
    let error = lab.refused(&["team", "approve", "4", "--filter", "x"], "", 2);
    let said = "Unknown option \"--filter\". Run lyot team approve --help to see options.";
    assert!(error.contains(said), "{error}");
    assert!(!error.contains("--where"), "{error}");
    let error = lab.refused(&["run", "--save", "x", "--", "cat"], "", 2);
    assert!(error.contains("your-command | lyot"), "{error}");
}

#[test]
fn an_option_that_could_be_a_secret_is_not_repeated() {
    let lab = Lab::new();
    let long = format!("--canary{}", "a".repeat(40));
    for option in [
        "--canary9",
        "--Canary",
        "--canary\u{1b}[2J",
        "--canary_x",
        &long,
    ] {
        let error = lab.refused(&[option], TINY, 2);
        assert!(error.starts_with("E_INVALID  Unknown option. "), "{error}");
        assert!(!error.contains('\u{1b}') && !error.contains("aaaa"));
    }
    // A name that sounds like another kind of failure does not change the code.
    let error = lab.refused(&["--storage-conflict"], TINY, 2);
    assert!(error.starts_with("E_INVALID"), "{error}");
}

#[test]
fn show_takes_the_field_with_or_without_its_option() {
    let lab = Lab::new();
    let run = json(&lab.ok(&["--json", "--cache-hours", "1"], RUNS));
    let id = run["entry"]["id"].as_str().unwrap();
    let place = "/runs/1/status";
    assert_eq!(lab.ok(&["show", id, place], ""), "\"fail\"\n");
    assert_eq!(lab.ok(&["show", id, "--field", place], ""), "\"fail\"\n");
    let error = lab.refused(&["show", id], "", 2);
    assert!(error.contains("Missing --field <FIELD>."), "{error}");
    let error = lab.refused(&["show", id, place, "--field", place], "", 2);
    assert!(error.contains("Cannot combine"), "{error}");
}

#[test]
fn a_path_without_its_slash_gets_the_pointer_to_use() {
    let lab = Lab::new();
    for (typed, meant) in [
        ("$.items", "/items"),
        (".items", "/items"),
        (".items[]", "/items"),
        ("items", "/items"),
        ("$.data.items[*]", "/data/items"),
        ("data.items", "/data/items"),
        (".items[0].pods", "/items/0/pods"),
        ("$['my list']", "'/my list'"),
    ] {
        let error = lab.refused(&["--stateless", "--rows", typed, "--keep", "id"], RUNS, 2);
        let said = format!("\nUse --rows {meant}\n");
        assert!(error.ends_with(&said), "{typed}: {error}");
    }
    // No single pointer enters every entry of a list.
    for typed in [".items[].pods", "$.items[*].pods", "$", ".[]"] {
        let error = lab.refused(&["--stateless", "--rows", typed], RUNS, 2);
        assert!(!error.contains("Use --rows"), "{typed}: {error}");
    }
}

const FAILED: [&str; 6] = [
    "--rows",
    "/runs",
    "--keep",
    "id,status",
    "--where",
    "conclusion=failure",
];

fn read(command: &str, file: &str) -> String {
    if cfg!(windows) {
        format!("type {file} | {command}")
    } else {
        format!("{command} < {file}")
    }
}

#[test]
fn a_filter_that_works_is_saved_by_the_same_command() {
    let lab = Lab::new();
    let save = [&FAILED[..], &["--save", "ci"]].concat();
    let rows = "[{\"id\":8,\"status\":\"fail\"}]\n";
    let (code, out, err) = lab.run(&save, RUNS);
    assert_eq!((code, out.as_str()), (0, rows), "{err}");
    let receipt = format!(
        "Saved ci as version 1. Next time: {}\n",
        read("lyot ci", "FILE")
    );
    assert!(err.starts_with(&receipt), "{err}");
    assert_eq!(lab.ok(&["ci"], RUNS), rows);
    // It counts for the name it was saved under.
    let history = json(&lab.ok(&["--json", "history"], ""));
    assert_eq!(history[1]["source"], "ci");
    // The same again is not another version, so undo keeps its history.
    let (_, out, err) = lab.run(&save, RUNS);
    assert_eq!(out, rows);
    assert!(
        err.starts_with("ci is already saved like this, as version 1."),
        "{err}"
    );
    // What ran is what is saved. Nothing of an earlier filter stays.
    let (_, out, err) = lab.run(&["--rows", "/runs", "--keep", "id", "--save", "ci"], RUNS);
    assert_eq!(out, "[{\"id\":7},{\"id\":8}]\n");
    assert!(
        err.contains("Saved ci as version 2.") && err.contains("lyot undo ci"),
        "{err}"
    );
    assert_eq!(lab.ok(&["ci"], RUNS), out);
    lab.ok(&["undo", "ci"], "");
    assert_eq!(lab.ok(&["ci"], RUNS), rows);
    // A saved filter with one more option can be saved under another name.
    lab.ok(&["ci", "--format", "lines", "--save", "ci.lines"], RUNS);
    assert_eq!(
        lab.ok(&["ci.lines"], RUNS),
        "{\"id\":8,\"status\":\"fail\"}\n"
    );
}

#[test]
fn saving_with_json_prints_one_value_and_nothing_else() {
    let lab = Lab::new();
    let save = [&["--json"], &FAILED[..], &["--save", "ci"]].concat();
    let (code, out, err) = lab.run(&save, RUNS);
    assert_eq!((code, err.as_str()), (0, ""));
    let reply = json(&out);
    assert_eq!(reply["output"]["text"], "[{\"id\":8,\"status\":\"fail\"}]");
    assert_eq!(reply["saved"]["source"], "ci");
    assert_eq!(reply["saved"]["version"], 1);
    assert_eq!(reply["saved"]["changed"], true);
    assert_eq!(reply["saved"]["next"], read("lyot ci", "FILE"));
}

#[test]
fn a_filter_that_fails_or_cannot_be_saved_leaves_nothing() {
    let lab = Lab::new();
    let error = lab.refused(&["--stateless", "--keep", "id", "--save", "ci"], TINY, 2);
    assert!(
        error.contains("Cannot combine --save with --stateless."),
        "{error}"
    );
    assert!(!lab.root.join("state").exists());
    for (args, input, said) in [
        (&["--keep", "nope"][..], TINY, "No field is called"),
        (
            &["--keep", "id", "--max-tokens", "1"],
            TINY,
            "Token budget exceeded.",
        ),
        (&["--keep", "id"], "canary", "Invalid JSON"),
        (&["--stats"], TINY, "There is nothing to save yet."),
    ] {
        let error = lab.refused(&[args, &["--save", "ci"]].concat(), input, 2);
        assert!(error.contains(said), "{error}");
    }
    let error = lab.refused(&["try", "--save", "ci"], TINY, 2);
    assert!(error.contains("Unknown option \"--save\"."), "{error}");
    let error = lab.refused(&["--save", "ci", "stats"], TINY, 2);
    assert!(
        error.contains("Use --save only on a stdin filter"),
        "{error}"
    );
    let error = lab.refused(&["--keep", "id", "--save", "a b"], TINY, 2);
    assert!(error.contains("Choose a short source name"), "{error}");
    assert_eq!(lab.ok(&["--json", "profile", "list"], ""), "[]\n");
    assert_eq!(lab.ok(&["--json", "history"], ""), "[]\n");
}

#[test]
fn a_saved_filter_keeps_its_guard_and_its_agent() {
    let lab = Lab::new();
    lab.ok(&["--keep", "id", "--save", "ci"], TINY);
    lab.ok(&["schema", "learn", "ci"], TINY);
    // The guard would refuse this input next time, so it is not saved now.
    let moved = TINY.replace("status", "state");
    let error = lab.refused(&["--keep", "id,state", "--save", "ci"], &moved, 2);
    assert!(error.starts_with("E_DRIFT"), "{error}");
    assert!(
        lab.ok(&["profile", "show", "ci"], "")
            .contains("\"version\": 1")
    );
    let mut command = lab.command();
    command.env("LYOT_AGENT", "triage");
    command.args(["--keep", "status", "--save", "mine"]);
    assert_eq!(Lab::finish(&mut command, TINY).0, 0);
    let versions = lab.ok(&["profile", "versions", "mine"], "");
    assert_eq!(versions, "1  --keep status (triage: Saved with --save)\n");
}

#[test]
fn a_missing_comma_never_applies_a_saved_filter() {
    let lab = Lab::new();
    let save = [
        "profile",
        "update",
        "status",
        "--keep",
        "id",
        "--where",
        "status=ok",
    ];
    lab.ok(&save, "");
    let error = lab.refused(&["--keep", "id", "status"], TINY, 2);
    assert_eq!(
        error,
        "E_INVALID  \"status\" names both a field and a saved filter. Use --keep id,status for both fields, or lyot status --keep id for the saved filter.\n"
    );
    // Both of the commands that it offers work.
    let both = lab.ok(&["--keep", "id,status", "--format", "json"], TINY);
    assert_eq!(both, format!("{TINY}\n"));
    assert_eq!(lab.ok(&["status", "--keep", "id"], TINY), "[{\"id\":7}]\n");
    for (args, said) in [
        (
            &["--rows", "/runs"][..],
            "Use --keep status for the field, or lyot status --rows /runs",
        ),
        (
            &["--exclude", "id"],
            "Use --exclude id,status for both fields",
        ),
        (
            &["--retain", "next_cursor"],
            "Use --retain next_cursor,status for both fields",
        ),
        (
            &["--where", "id=7"],
            "or lyot status --where 'id=7' for the saved filter.",
        ),
        (
            &["--json", "--keep", "id"],
            "or lyot status --json --keep id for the saved",
        ),
    ] {
        let error = lab.refused(&[args, &["status"]].concat(), RUNS, 2);
        assert!(error.contains(said), "{args:?}: {error}");
    }
    // Where the input has no such field, the word can only mean the filter.
    lab.ok(&["profile", "update", "first", "--where", "id=7"], "");
    assert_eq!(lab.ok(&["--keep", "id", "first"], TINY), "[{\"id\":7}]\n");
    // A name with dots can be a nested field.
    lab.ok(&["profile", "update", "user.login", "--keep", "id"], "");
    let nested = r#"[{"id":1,"user":[{"login":"canary"}]}]"#;
    let error = lab.refused(&["--keep", "id", "user.login"], nested, 2);
    assert!(error.contains("--keep id,user.login"), "{error}");
}

#[test]
fn no_filter_takes_the_name_of_a_command() {
    let lab = Lab::new();
    fs::write(lab.root.join("rules.json"), r#"{"keep":["id"]}"#).unwrap();
    for name in [
        "try",
        "run",
        "demo",
        "hello",
        "stats",
        "usage",
        "history",
        "sources",
        "show",
        "more",
        "inspect",
        "benchmark",
        "replay",
        "diff",
        "profile",
        "add",
        "remove",
        "rename",
        "transform",
        "format",
        "undo",
        "reset",
        "schema",
        "team",
        "skill",
        "settings",
        "present",
        "update",
        "upgrade",
        "version",
        "help",
        "ui",
    ] {
        let said = format!(
            "E_INVALID  \"{name}\" is a Lyot command. Choose another name, such as {name}-json.\n"
        );
        for args in [
            &["profile", "update", name, "--keep", "id"][..],
            &["profile", "import", name, "rules.json"],
            &["--keep", "id", "--save", name],
        ] {
            assert_eq!(lab.refused(args, TINY, 2), said);
        }
    }
    for args in [
        &["format", "stats", "table"][..],
        &["remove", "stats", "id"],
        &["reset", "stats"],
        &["profile", "reset", "stats"],
    ] {
        assert!(lab.refused(args, "", 2).contains("is a Lyot command"));
    }
    assert_eq!(lab.ok(&["--json", "profile", "list"], ""), "[]\n");
    // The name that it suggests works, and so does one that only looks close.
    for name in ["stats-json", "runs", "Stats"] {
        lab.ok(&["--keep", "id", "--save", name], TINY);
        assert_eq!(lab.ok(&[name], TINY), "[{\"id\":7},{\"id\":8}]\n");
    }
    // As a label for input it never needed a saved filter.
    assert!(
        lab.ok(&["--source", "stats", "--keep", "id"], TINY)
            .contains('8')
    );
}

#[test]
fn a_file_name_gets_a_command_to_run_in_either_order() {
    let lab = Lab::new();
    for name in ["runs.json", "a b.json"] {
        fs::write(lab.root.join(name), RUNS).unwrap();
    }
    for name in ["./runs.json", "runs.json"] {
        let wanted = read("lyot --rows /runs --keep id --where 'status!=ok'", name);
        let view = ["--rows", "/runs", "--keep", "id", "--where", "status!=ok"];
        for args in [[&[name], &view[..]].concat(), [&view[..], &[name]].concat()] {
            let error = lab.refused(&args, "", 4);
            let said = format!("No saved filter \"{name}\", but that file exists.");
            assert!(error.contains(&said), "{args:?}: {error}");
            let said = format!("Try: lyot try {name} or {wanted}\n");
            assert!(error.ends_with(&said), "{args:?}: {error}");
        }
    }
    let error = lab.refused(&["./a b.json", "--stateless", "--keep", "id"], "", 4);
    assert!(
        error.contains(&read("lyot --stateless --keep id", "'./a b.json'")),
        "{error}"
    );
    // With input on stdin a plain name is still a label.
    assert!(
        lab.ok(&["runs.json", "--rows", "/runs", "--keep", "id"], RUNS)
            .contains('7')
    );
}

#[test]
fn a_benchmark_is_a_few_numbers_until_you_ask_for_the_text() {
    let lab = Lab::new();
    let args = ["--json", "benchmark", "--rows", "/runs", "--keep", "id"];
    let short = lab.ok(&args, RUNS);
    assert!(short.len() < 1500 && !short.contains("canary"), "{short}");
    let full = lab.ok(&[&args[..], &["--include-text"]].concat(), RUNS);
    let (short, full) = (json(&short), json(&full));
    let short = short.as_array().unwrap();
    let full = full.as_array().unwrap();
    assert_eq!(short.len(), full.len());
    for (short, full) in short.iter().zip(full) {
        for key in ["text", "fields", "omitted"] {
            assert!(short.get(key).is_none(), "{key}: {short}");
            assert!(full.get(key).is_some(), "{key}: {full}");
        }
        for key in ["format", "input_tokens", "output_tokens", "omitted_count"] {
            assert_eq!(short[key], full[key]);
            assert!(!short[key].is_null(), "{key}: {short}");
        }
        assert_eq!(
            full["omitted_count"].as_u64().unwrap(),
            full["omitted"].as_array().unwrap().len() as u64
        );
    }
    let error = lab.refused(&["benchmark", "--include-text"], RUNS, 2);
    assert!(error.contains("--json"), "{error}");
}

#[test]
fn demo_shows_an_agent_the_same_report_as_a_person() {
    let lab = Lab::new();
    let shown = lab.ok(&["demo"], "");
    let reply = json(&lab.ok(&["--json", "demo"], ""));
    let report = &reply["report"];
    assert_eq!(report["sample"], "build-report");
    let squeezed = |text: &str| text.split_whitespace().collect::<String>();
    let text = squeezed(report["text"].as_str().unwrap());
    assert!(squeezed(&shown).contains(&text), "{shown}");
    assert_eq!(
        report["command"],
        "lyot --rows /failures --keep job,error --format table"
    );
    assert_eq!(report["input_tokens"], 8826);
    assert_eq!(report["output_tokens"], 30);
    // What 0.1.5 printed is still there, and says which sample it is.
    assert_eq!(reply["sample"], "inbox");
    assert!(reply["output"]["text"].is_string() && reply["source"].is_string());
}

#[test]
fn a_dry_run_never_says_that_it_installed_anything() {
    let lab = Lab::new();
    let act = |extra: &[&str]| {
        let args = ["--json", "skill", "install", "--agent", "claude"];
        let args = [&args[..], extra].concat();
        let reply = json(&lab.ok(&args, ""));
        reply["targets"][0]["action"].as_str().unwrap().to_owned()
    };
    assert_eq!(act(&["--dry-run"]), "would_install");
    assert_eq!(act(&[]), "installed");
    assert_eq!(act(&["--dry-run"]), "would_keep");
    assert_eq!(act(&[]), "unchanged");
}

#[test]
fn a_quoted_command_line_is_told_to_pipe() {
    let lab = Lab::new();
    for (typed, code, said) in [
        (
            "cat canary | head",
            2,
            "lyot run takes one program, not a shell pipeline. For a pipe: your-command | lyot --keep a,b",
        ),
        (
            "cat canary.json",
            2,
            "lyot run takes a program and its arguments, not one quoted line. Leave out the quotes: lyot run -- PROGRAM ARGS",
        ),
        (
            "canary-missing",
            1,
            "Command could not start. Check PATH and executable permissions.",
        ),
    ] {
        let error = lab.refused(&["run", "--", typed], "", code);
        let first = error.lines().next().unwrap();
        assert!(first.ends_with(said), "{error}");
        let error = json(&lab.refused(&["--json", "run", "--", typed], "", code));
        assert_eq!(error["error"]["child_exit"], Value::Null);
        assert!(error["error"].get("child_exit").is_some());
    }
}

#[cfg(unix)]
#[test]
fn a_failed_command_gives_its_exit_code_and_stderr_only_if_asked() {
    let lab = Lab::new();
    let script = "echo canary; printf 'one\\n\\033[2Jbroken pod\\n' >&2; exit 7";
    let quiet = lab.refused(&["run", "--", "sh", "-c", script], "", 1);
    assert!(quiet.contains("Discarded stdout and stderr."), "{quiet}");
    assert!(quiet.contains("--show-stderr") && !quiet.contains("broken pod"));
    let error = lab.refused(&["--json", "run", "--", "sh", "-c", script], "", 1);
    let error = json(&error);
    assert_eq!(error["error"]["child_exit"], 7);
    assert!(error["error"].get("child_stderr").is_none());

    let asked = ["run", "--show-stderr", "--", "sh", "-c", script];
    let error = lab.refused(&asked, "", 1);
    let said = "The program's own stderr, last lines:\n  | one\n  | \\u{1b}[2Jbroken pod\n";
    assert!(error.contains(said), "{error}");
    let error = json(&lab.refused(&[&["--json"], &asked[..]].concat(), "", 1));
    assert_eq!(error["error"]["child_exit"], 7);
    assert_eq!(error["error"]["child_stderr"], "one\n\\u{1b}[2Jbroken pod");

    // Killed, too slow, and fine but not JSON.
    for (script, code, exit) in [
        ("kill -9 $$", 1, Value::Null),
        ("echo slow >&2; sleep 30", 1, Value::Null),
        ("echo canary text", 2, 0.into()),
    ] {
        let args = ["--json", "run", "--show-stderr", "--timeout", "1", "--"];
        let args = [&args[..], &["sh", "-c", script]].concat();
        let error = json(&lab.refused(&args, "", code));
        assert_eq!(error["error"]["child_exit"], exit, "{script}: {error}");
        if script.contains("slow") {
            assert_eq!(error["error"]["child_stderr"], "slow");
        }
    }
}

#[cfg(unix)]
#[test]
fn a_warning_from_a_command_that_works_stays_off_stdout() {
    let lab = Lab::new();
    let script = "echo careful >&2; echo '[{\"id\":1,\"b\":2}]'";
    let view = ["--stateless", "--keep", "id", "--show-stderr"];
    let args = [&["run"], &view[..], &["--", "sh", "-c", script]].concat();
    let (code, out, err) = lab.run(&args, "");
    assert_eq!((code, out.contains("careful")), (0, false), "{err}");
    assert!(err.contains("  | careful\n"), "{err}");
    let reply = json(&lab.ok(&[&["--json"], &args[..]].concat(), ""));
    assert_eq!(reply["child_stderr"], "careful");
    // More than a pipe holds must not block the program.
    let script = "yes noise | head -c 300000 >&2; echo '[{\"id\":1}]'";
    let args = [&["run"], &view[..], &["--", "sh", "-c", script]].concat();
    let (code, _, err) = lab.run(&args, "");
    assert_eq!(code, 0, "{err}");
    assert_eq!(err.matches("noise").count(), 20);
}

/// Three lists and two keys beside them. Every value is a canary.
fn shop() -> String {
    let words = "canary words ".repeat(12);
    let list = |n: usize| {
        let rows = (0..n).map(|i| format!(r#"{{"id":{i},"note":"{words}"}}"#));
        rows.collect::<Vec<_>>().join(",")
    };
    format!(
        r#"{{"meta":{{"page":"canary"}},"next_cursor":"canary","customers":[{}],"orders":[{}],"warnings":[{}],"deep":{{"x/y":[{}]}}}}"#,
        list(90),
        list(50),
        list(5),
        list(2)
    )
}

#[test]
fn try_names_what_is_outside_the_list_it_measured() {
    let lab = Lab::new();
    let text = lab.ok(&["try"], &shop());
    let said = "\nOther lists: /orders (50), /warnings (5), /deep/x~1y (2)\nTop-level keys for --retain: deep, meta, next_cursor\n";
    assert!(text.contains(said), "{text}");
    assert!(text.find("(outside this list)").unwrap() < text.find(said).unwrap());
    let found = lab.ok(&["--json", "try"], &shop());
    assert!(!text.contains("canary") && !found.contains("canary"));
    let found = json(&found);
    assert_eq!(found["rows"], "/customers");
    assert_eq!(
        found["other_lists"][0],
        serde_json::json!({"rows":"/orders","records":50})
    );
    assert_eq!(found["other_lists"].as_array().unwrap().len(), 3);
    let keys = ["deep", "meta", "next_cursor", "orders", "warnings"];
    assert_eq!(found["outside_keys"], serde_json::json!(keys));
    // Each name that it prints works where it says.
    for list in found["other_lists"].as_array().unwrap() {
        let rows = list["rows"].as_str().unwrap();
        lab.ok(&["--stateless", "--rows", rows, "--keep", "id"], &shop());
    }
    let retain = ["--stateless", "--rows", "/orders", "--keep", "id"];
    lab.ok(&[&retain[..], &["--retain", "meta"]].concat(), &shop());
    // Nothing else is there.
    let found = json(&lab.ok(&["--json", "try"], TINY));
    assert!(found.get("other_lists").is_none() && found.get("outside_keys").is_none());
}

#[test]
fn try_measures_the_list_you_point_at() {
    let lab = Lab::new();
    fs::write(lab.root.join("shop.json"), shop()).unwrap();
    for args in [
        &["--json", "try", "--rows", "/orders"][..],
        &["--json", "try", "shop.json", "--rows", "/orders"],
        &["--json", "--rows", "/orders", "try", "shop.json"],
    ] {
        let found = json(&lab.ok(args, &shop()));
        assert_eq!(
            (&found["rows"], &found["records"]),
            (&"/orders".into(), &50.into())
        );
        let total = found["fields"].as_array().unwrap().iter();
        let total: u64 = total.map(|f| f["tokens"].as_u64().unwrap()).sum();
        assert_eq!(
            total + found["outside_tokens"].as_u64().unwrap(),
            found["input_tokens"].as_u64().unwrap()
        );
        let argv: Vec<_> = found["suggestion"]["argv"]
            .as_array()
            .unwrap()
            .iter()
            .collect();
        assert!(argv.iter().any(|a| *a == "/orders"), "{argv:?}");
    }
    // One entry of a list, and a list inside it.
    let nested = r#"{"a":[{"id":1},{"id":2,"b":[{"c":1,"d":2},{"c":3,"d":4}]}]}"#;
    let found = json(&lab.ok(&["--json", "try", "--rows", "/a/1/b"], nested));
    assert_eq!(
        (&found["records"], &found["field_count"]),
        (&2.into(), &2.into())
    );
    let found = json(&lab.ok(&["--json", "try", "--rows", "/a/1"], nested));
    assert_eq!(
        (&found["records"], &found["field_count"]),
        (&1.into(), &2.into())
    );

    let error = lab.refused(&["try", "--rows", "/order"], &shop(), 2);
    assert!(error.contains("Did you mean \"/orders\"?"), "{error}");
    let error = lab.refused(&["try", "--rows", "orders"], &shop(), 2);
    assert!(error.contains("Use --rows /orders"), "{error}");
    let error = lab.refused(&["try", "--keep", "id"], &shop(), 2);
    assert!(error.contains("--rows is the only view option"), "{error}");
    assert!(lab.ok(&["try", "--help"], "").contains("--rows <"));
}

#[test]
fn try_suggests_a_command_that_saved_state_cannot_change() {
    let lab = Lab::new();
    let filter = |lab: &Lab| {
        let found = json(&lab.ok(&["--json", "try"], &shop()));
        let command = found["suggestion"]["command"].as_str().unwrap().to_owned();
        assert!(command.starts_with("lyot --st"), "{command}");
        assert_eq!(
            command.contains(" --stateless "),
            found["suggestion"]["argv"][1] == "--stateless"
        );
        command.contains(" --stateless ")
    };
    assert!(!filter(&lab));
    assert!(!lab.root.join("state").exists());
    // A filter with another name does not touch plain stdin.
    lab.ok(&["profile", "update", "ci", "--keep", "id"], "");
    assert!(!filter(&lab));
    lab.ok(&["profile", "update", "stdin", "--exclude", "note?"], "");
    assert!(filter(&lab));
}

#[cfg(unix)]
#[test]
fn an_unusable_data_directory_says_how_to_go_on_without_it() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new();
    let state = lab.root.join("state");
    let mode = |path: &PathBuf, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    let filter = |home: &PathBuf| {
        let mut command = lab.command();
        command.env("LYOT_HOME", home).args(["--json", "try"]);
        let (code, out, err) = Lab::finish(&mut command, &shop());
        assert_eq!(code, 0, "{err}");
        json(&out)["suggestion"]["command"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    fs::create_dir(&state).unwrap();
    for bits in [0o755, 0o500] {
        mode(&state, bits);
        let error = lab.run(&["--keep", "id"], TINY).2;
        let said = "Or add --stateless to run without saving.";
        assert!(
            error.contains("chmod 700") && error.contains(said),
            "{error}"
        );
        assert!(filter(&state).starts_with("lyot --stateless "), "{bits:o}");
        lab.ok(&["--stateless", "--keep", "id"], TINY);
    }
    mode(&state, 0o700);
    assert!(!filter(&state).contains("--stateless"));
    // It would have to be made where nothing can be.
    let shut = lab.root.join("shut");
    fs::create_dir(&shut).unwrap();
    mode(&shut, 0o500);
    if fs::write(shut.join("x"), "").is_ok() {
        return; // An administrator can write anywhere.
    }
    let inside = shut.join("deeper/state");
    assert!(filter(&inside).starts_with("lyot --stateless "));
    let mut command = lab.command();
    command.env("LYOT_HOME", &inside).args(["--keep", "id"]);
    let error = Lab::finish(&mut command, TINY).2;
    assert!(error.contains("--stateless"), "{error}");
}

#[test]
fn a_limit_out_of_range_is_refused_before_asking_to_confirm_it() {
    let lab = Lab::new();
    for (args, said) in [
        (&["--max-entries", "0"][..], "between 1 and 10000 entries"),
        (&["--max-entries", "10001"], "between 1 and 10000 entries"),
        (&["--retention-hours", "721"], "between 0 and 720 hours"),
        (
            &["--retention-hours", "721", "--max-entries", "5"],
            "between 0 and 720 hours",
        ),
    ] {
        for yes in [&[][..], &["--yes"]] {
            let error = lab.refused(&[&["settings"], args, yes].concat(), "", 2);
            assert!(error.contains(said), "{args:?}: {error}");
            assert!(!error.contains("Pass --yes"), "{args:?}: {error}");
        }
    }
    let error = lab.refused(&["settings", "--max-entries", "5"], "", 2);
    assert!(error.contains("Pass --yes"), "{error}");
}

const SPARSE: &str = r#"[{"id":1,"age":3,"note":"canary"},{"id":2,"age":9}]"#;

#[test]
fn a_condition_on_a_sparse_field_shows_its_own_way_to_allow_that() {
    let lab = Lab::new();
    for (condition, fix) in [
        ("note=canary", "'note?=...'"),
        ("note!=canary", "'note?!=...'"),
        ("note==canary", "'note?=...'"),
    ] {
        let error = lab.refused(&["--stateless", "--where", condition], SPARSE, 2);
        let said = format!(
            "\"note\" is in 1 of 2 records. Use --where {fix} to treat missing records as null."
        );
        assert!(error.contains(&said), "{error}");
        let works = fix.trim_matches('\'').replace("...", "canary");
        lab.ok(&["--stateless", "--where", &works], SPARSE);
    }
    // A kept field still gets the advice for --keep.
    let error = lab.refused(&["--stateless", "--keep", "note"], SPARSE, 2);
    assert!(error.contains("Use \"note?\" to show null"), "{error}");
}

#[test]
fn a_comparison_by_size_or_pattern_is_not_taken_for_a_field() {
    let lab = Lab::new();
    for condition in ["age>=5", "age<=5", "note~=canary"] {
        for args in [
            &["--stateless", "--where", condition][..],
            &["profile", "update", "ci", "--where", condition],
        ] {
            let error = lab.refused(args, SPARSE, 2);
            let said = "Write --where as FIELD=VALUE or FIELD!=VALUE";
            assert!(error.contains(said) && error.contains("Use jq"), "{error}");
        }
    }
    // These are values, so they still work.
    let odd = r#"[{"a":">=5"},{"a":"~x"}]"#;
    assert!(
        lab.ok(&["--stateless", "--where", "a=>=5"], odd)
            .contains(">=5")
    );
    assert!(
        lab.ok(&["--stateless", "--where", "a=~x"], odd)
            .contains("~x")
    );
}

#[test]
fn conditions_joined_by_a_comma_get_a_hint_when_nothing_matches() {
    let lab = Lab::new();
    let said = "Hint: repeat --where for multiple conditions.\n";
    for condition in ["id=1,age=3", "id=1, age!=3", "id=1,note?=canary"] {
        let args = ["--stateless", "--where", condition];
        let (code, _, err) = lab.run(&args, SPARSE);
        assert_eq!((code, err.contains(said)), (0, true), "{err}");
        assert!(err.contains("Note: 0 of 2 records match.\n"), "{err}");
        assert!(!err.contains("Note: Hint"), "{err}");
    }
    // Not a field here, quoted on purpose, or a match all the same.
    let odd = r#"[{"id":"1,age=3","age":3},{"id":"2","age":9}]"#;
    for (condition, input) in [
        ("id=1,nope=3", SPARSE),
        ("id=1,2", SPARSE),
        ("id=\"7,age=3\"", odd),
        ("id=1,age=3", odd),
    ] {
        let (code, _, err) = lab.run(&["--stateless", "--where", condition], input);
        assert_eq!(
            (code, err.contains("Hint:")),
            (0, false),
            "{condition}: {err}"
        );
    }
}

#[test]
fn a_guard_names_what_it_would_hide_and_how_to_keep_it() {
    let lab = Lab::new();
    let input =
        r#"{"next_cursor":"canary","meta":{"hasMore":true},"runs":[{"id":7,"errors":["canary"]}]}"#;
    lab.ok(
        &["profile", "update", "ci", "--rows", "/runs", "--keep", "id"],
        "",
    );
    let error = lab.refused(&["--json", "schema", "learn", "ci"], input, 2);
    let error = &json(&error)["error"];
    assert_eq!(
        error["message"],
        "Guarded view could hide warnings, errors or pagination: \"meta.hasMore\", top-level \"next_cursor\", \"runs.errors\"."
    );
    let hint = error["hint"].as_str().unwrap();
    let fix = "lyot profile update NAME --retain meta,next_cursor\n";
    assert!(hint.contains(fix), "{hint}");
    assert!(hint.contains("Select what is inside a record with --keep."));
    // What it says to do works.
    let update = ["profile", "update", "ci", "--retain", "meta,next_cursor"];
    lab.ok(&[&update[..], &["--keep", "id,errors"]].concat(), "");
    lab.ok(&["schema", "learn", "ci"], input);

    // A list that is already kept is not lost on the way, and a name that
    // sounds like another failure does not change the code.
    let input = r#"{"total":1,"storage":{"error":"canary"},"runs":[{"id":7}]}"#;
    let keep = ["profile", "update", "db", "--rows", "/runs", "--keep", "id"];
    lab.ok(&[&keep[..], &["--retain", "total"]].concat(), "");
    let error = lab.refused(&["schema", "learn", "db"], input, 2);
    assert!(error.starts_with("E_INVALID"), "{error}");
    assert!(error.contains("--retain total,storage\n"), "{error}");
    // The host hook does not name fields.
    let input = r#"[{"id":1,"x":2}]"#;
    lab.ok(&["profile", "update", "hook", "--keep", "id"], "");
    lab.ok(&["present", "hook"], input);
    let error = lab.refused(&["present", "hook"], r#"[{"id":1,"error":"canary"}]"#, 2);
    assert!(
        !error.contains('"') && error.contains("Review --retain"),
        "{error}"
    );
}

#[test]
fn drift_explains_a_filter_that_lost_its_field() {
    let lab = Lab::new();
    let update = ["profile", "update", "ci", "--keep", "id", "--where"];
    lab.ok(&[&update[..], &["state=canary"]].concat(), "");
    let learned = r#"[{"id":1,"state":"canary"}]"#;
    lab.ok(&["schema", "learn", "ci"], learned);
    let error = lab.refused(&["ci"], r#"[{"id":1,"stat":"canary"}]"#, 2);
    assert!(
        error.starts_with("E_DRIFT  Schema drift detected"),
        "{error}"
    );
    for part in [
        "\nNo field is called \"state\". Did you mean \"stat\"?\nFields: id, stat\n",
        "\nDo not rerun a consuming command.",
        "\nThis filter is saved. See it with lyot profile show ci.\n",
    ] {
        assert!(error.contains(part), "{part}: {error}");
    }
    // The filter still works here, so only the shape needs a look.
    let more = r#"[{"id":1,"state":"canary","new":1}]"#;
    let error = lab.refused(&["ci"], more, 2);
    assert!(!error.contains("No field is called"), "{error}");
    assert!(
        error.contains("\nDo not rerun a consuming command."),
        "{error}"
    );
    // Where only some records lost it, a ? alone would not satisfy the guard.
    let error = lab.refused(&["ci"], r#"[{"id":1,"state":"canary"},{"id":2}]"#, 2);
    assert!(!error.contains("--where"), "{error}");
}
