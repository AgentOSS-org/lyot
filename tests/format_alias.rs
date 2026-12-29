//! `--format json` is another name for compact. Clients up to 0.1.5 refuse a
//! profile that says json, so no saved or exported profile may ever hold it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::Value;
use std::{
    fs,
    io::Write,
    path::Path,
    process::{Command, Output, Stdio},
};

const DATA: &str = r#"{"runs":[{"name":"a","ok":true},{"name":"b","ok":false}]}"#;

fn run(home: &Path, args: &[&str], input: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_lyot"))
        .args(args)
        .env("HOME", home)
        .env("USERPROFILE", home)
        .env("LYOT_HOME", home.join("data"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A command that reads no input can close the pipe first.
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

fn ok(home: &Path, args: &[&str], input: &str) -> String {
    let out = run(home, args, input);
    let errors = String::from_utf8_lossy(&out.stderr).into_owned();
    assert!(out.status.success(), "{args:?}: {errors}");
    String::from_utf8(out.stdout).unwrap()
}

fn home() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap();
    (dir, path)
}

#[test]
fn one_shot_views_match_compact() {
    let (_dir, home) = home();
    let json = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
    for args in [
        &["--stateless", "--rows", "/runs", "--keep", "name"][..],
        &["--stateless", "--json", "--rows", "/runs"],
        &["demo"],
        &["--json", "demo"],
        &["--stateless", "--json", "resolve"],
    ] {
        let with = |format| [args, &["--format", format]].concat();
        let compact = ok(&home, &with("compact"), DATA);
        assert_eq!(ok(&home, &with("json"), DATA), compact, "{args:?}");
        json(&compact);
    }
    let view = ok(&home, &["--stateless", "--json", "--format=json"], DATA);
    assert_eq!(json(&view)["output"]["format"], "compact");
    // The wrapped program is this one, because every system has it.
    let lyot = env!("CARGO_BIN_EXE_lyot");
    let ran = |format| {
        let args = [
            "--stateless",
            "run",
            "--format",
            format,
            "--",
            lyot,
            "doctor",
        ];
        ok(&home, &args, "")
    };
    assert_eq!(ran("json"), ran("compact"));
    // Other words are still refused, and the list names each format once.
    let out = run(&home, &["--stateless", "--format", "yaml"], DATA);
    assert_eq!(out.status.code(), Some(2));
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(
        errors.contains("auto, compact, chat, table, lines"),
        "{errors}"
    );
}

#[test]
fn saved_profiles_only_ever_say_compact() {
    let (_dir, home) = home();
    let update = ["profile", "update", "ci", "--rows", "/runs", "--keep"];
    let saved = ok(
        &home,
        &[&update[..], &["name", "--format", "json"]].concat(),
        "",
    );
    assert!(saved.contains("--format compact"), "{saved}");
    assert_eq!(
        ok(&home, &["ci"], DATA),
        "[{\"name\":\"a\"},{\"name\":\"b\"}]\n"
    );
    ok(&home, &["format", "views", "json"], "");
    for name in ["ci", "views"] {
        let exported = ok(&home, &["--json", "profile", "export", name], "");
        let profile: Value = serde_json::from_str(&exported).unwrap();
        assert_eq!(profile["format"], "compact");
        for command in ["show", "versions"] {
            let text = ok(&home, &["--json", "profile", command, name], "");
            assert!(!text.contains(r#""format":"json""#), "{text}");
        }
    }
    // Look at the files themselves, including what SQLite has not merged yet.
    let mut left = vec![home.join("data")];
    let mut compact = false;
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
                continue;
            }
            let bytes = fs::read(&path).unwrap();
            let holds = |text: &[u8]| bytes.windows(text.len()).any(|w| w == text);
            assert!(!holds(br#""format":"json""#), "{path:?}");
            compact |= holds(br#""format":"compact""#);
        }
    }
    assert!(compact);
    // A rules file is shared with older clients, so it must say compact too.
    let rules = home.join("rules.json");
    fs::write(&rules, r#"{"format":"json"}"#).unwrap();
    let args = ["profile", "import", "shared", rules.to_str().unwrap()];
    assert_eq!(run(&home, &args, "").status.code(), Some(2));
}
