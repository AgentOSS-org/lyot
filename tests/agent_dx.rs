//! What an agent meets when it guesses, and that the answer gets it to a
//! working command on the next try.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::Value;
use std::{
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
