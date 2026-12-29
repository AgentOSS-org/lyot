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
