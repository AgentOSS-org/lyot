//! What Lyot answers to the first things people type: a word that is not a
//! saved filter, `lyot help`, and numbers and options that do not fit.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
};

const CHECKS: &str =
    r#"{"checks":[{"name":"lint","result":"canary"},{"name":"test","result":"ok"}]}"#;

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
    /// Exit code, stdout and stderr.
    fn run(&self, args: &[&str]) -> (i32, String, String) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_lyot"))
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("LYOT_HOME", self.root.join("state"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A refusal comes before stdin is read, so this can fail.
        let _ = child.stdin.take().unwrap().write_all(CHECKS.as_bytes());
        let out = child.wait_with_output().unwrap();
        let text = |bytes| String::from_utf8(bytes).unwrap();
        (
            out.status.code().unwrap(),
            text(out.stdout),
            text(out.stderr),
        )
    }
    fn ok(&self, args: &[&str]) -> String {
        let (code, out, err) = self.run(args);
        assert_eq!(code, 0, "{args:?}: {err}");
        out
    }
    fn refused(&self, args: &[&str], code: i32) -> String {
        let (got, out, err) = self.run(args);
        assert_eq!((got, out.as_str()), (code, ""), "{args:?}: {err}");
        assert!(!err.contains("canary"), "{err}");
        err
    }
}

#[test]
fn a_space_instead_of_a_comma_never_drops_a_field() {
    let lab = Lab::new();
    let split = ["--rows", "/checks", "--keep", "name", "result"];
    for more in [&[][..], &["--stateless"], &["--json"]] {
        let error = lab.refused(&[&split, more].concat(), 2);
        assert!(error.contains("--keep name,result"), "{error}");
        assert!(error.contains("--source result"), "{error}");
    }
    // Names that no source can have get the same help.
    let error = lab.refused(&["--rows", "/checks", "--keep", "name", "note?"], 2);
    assert!(error.contains("--keep 'name,note?'"), "{error}");
    assert!(error.contains("--source NAME"), "{error}");
    for view in [
        &["--rows", "/checks"][..],
        &["--exclude", "name"],
        &["--retain", "checks"],
        &["--where", "name=lint"],
    ] {
        let error = lab.refused(&[view, &["mine"]].concat(), 2);
        assert!(error.contains("--source mine"), "{error}");
    }
    // Before those options the word labels the input, as it always has.
    let view = ["--rows", "/checks", "--keep", "name"];
    for label in [&["label"][..], &["--stats", "label"]] {
        let shown = lab.ok(&[label, &view].concat());
        assert!(shown.contains("lint") && !shown.contains("canary"));
    }
    assert!(lab.ok(&["history"]).contains("label"));
    let error = lab.refused(&["--rows", "/checks", "--keep", "name", "\u{1b}[2J"], 2);
    assert!(!error.contains('\u{1b}'));
    // Options on both sides still leave the word after one that selects.
    lab.refused(&["--rows", "/checks", "result", "--keep", "name"], 2);
    assert!(!lab.ok(&["history"]).contains("result"));
    // A label and a saved filter both still work.
    lab.ok(&["--rows", "/checks", "--keep", "name", "--source", "mine"]);
    lab.ok(&[
        "profile", "update", "mine", "--rows", "/checks", "--keep", "name",
    ]);
    let view = lab.ok(&["mine", "--where", "result=ok"]);
    assert_eq!(view, "[{\"name\":\"test\"}]\n");
}

#[test]
fn a_file_in_place_of_a_filter_says_how_to_read_it() {
    let lab = Lab::new();
    fs::write(lab.root.join("c.json"), "canary").unwrap();
    fs::create_dir(lab.root.join("sub")).unwrap();
    fs::write(lab.root.join("sub/a b.json"), "canary").unwrap();
    let read = if cfg!(windows) {
        "type c.json | lyot"
    } else {
        "lyot < c.json"
    };
    let error = lab.refused(&["c.json"], 4);
    assert!(
        error.contains("No saved filter \"c.json\", but that file exists."),
        "{error}"
    );
    assert!(
        error.contains(&format!("lyot try c.json or {read}")),
        "{error}"
    );
    assert!(
        lab.refused(&["sub/a b.json"], 4)
            .contains("lyot try 'sub/a b.json'")
    );
    // With filter flags, passing an existing JSON file reads and filters it directly.
    fs::write(lab.root.join("checks.json"), CHECKS).unwrap();
    let direct = lab.ok(&["--rows", "/checks", "--keep", "name", "checks.json"]);
    assert!(direct.contains("lint"), "{direct}");
    // Before the options with piped stdin, it is still a label even if a file shares the name.
    let labelled = lab.ok(&["c.json", "--rows", "/checks", "--keep", "name"]);
    assert!(labelled.contains("lint"), "{labelled}");
    // Neither a folder nor a missing file, and a saved filter comes first.
    assert!(lab.refused(&["sub"], 4).contains("Saved filter not found"));
    assert!(
        lab.refused(&["d.json"], 4)
            .contains("Saved filter not found")
    );
    lab.ok(&[
        "profile", "update", "c.json", "--rows", "/checks", "--keep", "name",
    ]);
    assert!(lab.ok(&["c.json"]).contains("lint"));
}

#[cfg(unix)]
#[test]
fn an_unsafe_or_endless_file_name_is_not_repeated() {
    let lab = Lab::new();
    let long = "n".repeat(230);
    for name in ["conflict\u{1b}[2J.json", &long] {
        fs::write(lab.root.join(name), "canary").unwrap();
        let error = lab.refused(&[name], 4);
        assert!(error.contains("No saved filter has that name"), "{error}");
        assert!(error.contains("lyot try FILE or lyot < FILE"), "{error}");
        assert!(!error.contains('\u{1b}') && !error.contains(&long));
    }
}

#[test]
fn help_and_version_work_as_words() {
    let lab = Lab::new();
    assert_eq!(lab.ok(&["help"]), lab.ok(&["--help"]));
    assert_eq!(lab.ok(&["version"]), lab.ok(&["--version"]));
    assert_eq!(lab.ok(&["help", "try"]), lab.ok(&["try", "--help"]));
    assert_eq!(
        lab.ok(&["help", "team", "sync"]),
        lab.ok(&["team", "sync", "--help"])
    );
    let error = lab.refused(&["help", "tyr"], 2);
    assert!(error.contains("Did you mean try?"), "{error}");
    assert!(lab.refused(&["hepl"], 4).contains("lyot help?"));
    let settings = lab.ok(&["help", "settings"]);
    assert!(settings.contains("from 0 to 720") && settings.contains("from 1 to 10000"));
}

#[test]
fn help_and_version_create_no_files() {
    let lab = Lab::new();
    for args in [
        &["help"][..],
        &["help", "try"],
        &["help", "team", "sync"],
        &["version"],
        &["version", "--json"],
        &["--help"],
        &["--version"],
    ] {
        lab.ok(args);
    }
    lab.refused(&["help", "tyr"], 2);
    // This folder is the working directory and HOME, and would hold LYOT_HOME.
    let made: Vec<_> = fs::read_dir(&lab.root).unwrap().collect();
    assert!(made.is_empty(), "{made:?}");
}

#[test]
fn a_number_or_an_option_that_does_not_fit_says_why() {
    let lab = Lab::new();
    // Each option without a sign, and whether it accepts 0.
    for (command, flag, zero) in [
        (&[][..], "--cache-hours", true),
        (&["settings"], "--retention-hours", true),
        (&["usage"], "--offset", true),
        (&["profile", "list"], "--offset", true),
        (&["team", "state"], "--offset", true),
        (&["team", "status"], "--offset", true),
        (&[], "--max-tokens", false),
        (&["history"], "--limit", false),
        (&["search", "x"], "--limit", false),
        (&["usage"], "--limit", false),
        (&["profile", "list"], "--limit", false),
        (&["team", "state"], "--limit", false),
        (&["team", "status"], "--limit", false),
        (&["settings", "--yes"], "--max-entries", false),
        (&["run"], "--timeout", false),
        (&["team", "join"], "--port", false),
    ] {
        let given = |value: &str| {
            let option = format!("{flag}={value}");
            lab.run(&[command, &[&option]].concat())
        };
        let (code, _, error) = given("-1");
        let wanted = if zero {
            "Supply a non-negative integer (0 or greater) for"
        } else {
            "Supply a positive integer (1 or greater) for"
        };
        assert_eq!(code, 2);
        assert!(error.contains(wanted), "{command:?} {flag}: {error}");
        let (code, _, error) = given("0");
        if zero {
            assert!(!error.contains("integer"), "{command:?} {flag}: {error}");
        } else {
            assert_eq!(code, 2, "{command:?} {flag}: {error}");
            assert!(!error.contains("smaller"), "{command:?} {flag}: {error}");
        }
    }
    for flag in ["--max-tokens", "--cache-hours"] {
        let error = lab.refused(&[&format!("{flag}=x")], 2);
        assert!(error.contains("Supply an integer for"), "{error}");
        let error = lab.refused(&[&format!("{flag}={}", "9".repeat(30))], 2);
        assert!(error.contains("Supply a smaller integer for"), "{error}");
    }
    let error = lab.refused(&["benchmark", "some-id", "--source", "ci"], 2);
    assert!(
        error.contains("--source cannot be combined with a retained run ID."),
        "{error}"
    );
    assert!(!error.contains("positionally"), "{error}");
}

#[test]
fn an_optional_condition_that_nothing_has_is_an_empty_result() {
    let lab = Lab::new();
    let ask = |test| ["--rows", "/checks", "--keep", "name", "--where", test];
    let (code, out, err) = lab.run(&ask("status.reason?=CrashLoopBackOff"));
    assert_eq!((code, out.as_str()), (0, "[]\n"), "{err}");
    assert!(err.contains("Note: 0 of 2 records match."), "{err}");
    assert!(
        err.contains("No record here has \"status.reason\""),
        "{err}"
    );
    let error = lab.refused(&ask("status.reason=CrashLoopBackOff"), 2);
    assert!(error.contains("Missing field"), "{error}");
}
