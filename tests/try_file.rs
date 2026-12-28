//! `lyot try FILE` reads what `lyot try < FILE` reads, with the same limits.
//! No message repeats the path or anything the file holds.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::Value;
use std::{
    fs::{self, File},
    io::Write,
    path::PathBuf,
    process::{Command, Output, Stdio},
};

const LIMIT: u64 = 64 * 1024 * 1024;

/// Large enough that a filter is worth suggesting.
fn data() -> String {
    let note = "canary words that take up room ".repeat(20);
    let row = |id: u8| format!(r#"{{"id":{id},"name":"canary é","note":"{note}"}}"#);
    format!(r#"{{"runs":[{},{}]}}"#, row(1), row(2))
}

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
    fn put(&self, name: &str, data: &[u8]) {
        fs::write(self.root.join(name), data).unwrap();
    }
    fn run(&self, args: &[&str], stdin: Stdio) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lyot"))
            .args(args)
            .current_dir(&self.root)
            .env("HOME", &self.root)
            .env("USERPROFILE", &self.root)
            .env("LYOT_HOME", self.root.join("state"))
            .stdin(stdin)
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str], stdin: Stdio) -> String {
        let out = self.run(args, stdin);
        let errors = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{args:?}: {errors}");
        assert_eq!(errors, "");
        String::from_utf8(out.stdout).unwrap()
    }
    fn refused(&self, args: &[&str]) -> String {
        let out = self.run(args, Stdio::null());
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        let errors = String::from_utf8(out.stderr).unwrap();
        assert!(!errors.contains("canary"), "{errors}");
        errors
    }
    fn open(&self, name: &str) -> Stdio {
        File::open(self.root.join(name)).unwrap().into()
    }
}

fn facts(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

fn wide(text: &str) -> Vec<u8> {
    let units = std::iter::once(0xfeff).chain(text.encode_utf16());
    units.flat_map(u16::to_le_bytes).collect()
}

#[test]
fn a_file_reads_like_stdin_in_every_encoding() {
    let lab = Lab::new();
    lab.put("plain.json", data().as_bytes());
    lab.put("marked.json", format!("\u{feff}{}", data()).as_bytes());
    lab.put("wide.json", &wide(&data()));
    let plain = facts(&lab.ok(&["--json", "try"], lab.open("plain.json")));
    let filter = plain["suggestion"]["command"].as_str().unwrap();
    for name in ["plain.json", "marked.json", "wide.json"] {
        assert_eq!(
            facts(&lab.ok(&["--json", "try"], lab.open(name))),
            plain,
            "{name}"
        );
        let mut named = facts(&lab.ok(&["try", name, "--json"], Stdio::null()));
        // Only the command differs, because it has to name the file.
        let command = named["suggestion"]["command"].take();
        assert!(command.as_str().unwrap().contains(name), "{command}");
        assert!(command.as_str().unwrap().contains(filter), "{command}");
        named["suggestion"]["command"] = filter.into();
        assert_eq!(named, plain, "{name}");
    }
    let text = lab.ok(&["try", "plain.json"], Stdio::null());
    assert!(text.starts_with("2 records at /runs."), "{text}");
    assert!(text.contains("\nRun this, then change --keep"), "{text}");
    assert!(!text.contains("canary"), "{text}");
    let piped = lab.ok(&["try"], lab.open("plain.json"));
    assert!(piped.contains("\nSwap \"lyot try\" for this"), "{piped}");
    assert!(!piped.contains("plain.json"), "{piped}");
    // The named file wins over stdin, and nothing is saved.
    lab.put("other.json", br#"[{"other":1}]"#);
    assert_eq!(lab.ok(&["try", "plain.json"], lab.open("other.json")), text);
    assert!(!lab.root.join("state").exists());
}

#[test]
fn a_single_dash_means_stdin() {
    let lab = Lab::new();
    lab.put("plain.json", data().as_bytes());
    // A file with that name is only read when a folder comes before it.
    lab.put("-", br#"[{"other":1}]"#);
    for flags in [&["try"][..], &["--json", "try"]] {
        let dash = [flags, &["-"]].concat();
        let text = lab.ok(&dash, lab.open("plain.json"));
        assert_eq!(text, lab.ok(flags, lab.open("plain.json")));
        assert!(!text.contains("< -"), "{text}");
    }
    let named = facts(&lab.ok(&["--json", "try", "./-"], lab.open("plain.json")));
    assert_eq!(named["fields"][0]["name"], "other");
    let errors = lab.refused(&["try", "-"]);
    assert!(errors.contains("No JSON on stdin."), "{errors}");
    assert_eq!(errors, lab.refused(&["try"]));
}

#[cfg(unix)]
#[test]
fn the_suggested_command_runs_as_printed() {
    let lab = Lab::new();
    let name = "it's $(id) data.json";
    lab.put(name, data().as_bytes());
    let shown = facts(&lab.ok(&["--json", "try", name], Stdio::null()));
    let command = shown["suggestion"]["command"].as_str().unwrap();
    let lyot = PathBuf::from(env!("CARGO_BIN_EXE_lyot"));
    let folder = lyot.parent().unwrap();
    let out = Command::new("sh")
        .args(["-c", command])
        .current_dir(&lab.root)
        .env("LYOT_HOME", lab.root.join("state"))
        .env("PATH", format!("{}:/usr/bin:/bin", folder.display()))
        .output()
        .unwrap();
    let errors = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{command}: {errors}");
    let promised = format!("{} tokens", shown["suggestion"]["output_tokens"]);
    assert!(errors.contains(&promised), "{errors}");
    // A name that could change the screen is not repeated.
    lab.put("a\u{1b}[2Jb.json", data().as_bytes());
    let text = lab.ok(&["try", "a\u{1b}[2Jb.json"], Stdio::null());
    assert!(text.contains(" < FILE\n"), "{text}");
    assert!(!text.contains('\u{1b}'));
}

#[test]
fn what_cannot_be_read_is_refused_without_quoting_it() {
    let lab = Lab::new();
    fs::create_dir(lab.root.join("canary")).unwrap();
    lab.put("canary.txt", b"canary: not JSON");
    lab.put("canary.bin", b"\x80canary\xff");
    lab.put("canary.empty", b" \n");
    for (name, said) in [
        ("canary.none", "No file has that name."),
        ("canary", "That is a folder."),
        ("canary.txt", "Invalid JSON"),
        ("canary.bin", "Supply UTF-8 JSON."),
        ("canary.empty", "That file is empty."),
    ] {
        let errors = lab.refused(&["try", name]);
        assert!(
            errors.starts_with(&format!("E_INVALID  {said}")),
            "{name}: {errors}"
        );
        let report = facts(&lab.refused(&["--json", "try", name]));
        assert_eq!(report["error"]["code"], "E_INVALID");
    }
    lab.refused(&["try", "canary.txt", "canary.bin"]);
}

#[test]
fn the_size_limit_is_the_same_as_for_stdin() {
    let lab = Lab::new();
    let path = lab.root.join("large.json");
    // One byte decides. Lyot looks at the size first, so text that is not JSON
    // shows the difference without counting the tokens of 64 MiB.
    let mut file = File::create(&path).unwrap();
    file.write_all(&vec![b'x'; usize::try_from(LIMIT).unwrap()])
        .unwrap();
    let errors = lab.refused(&["try", "large.json"]);
    assert!(errors.contains("Invalid JSON"), "{errors}");
    file.write_all(b"x").unwrap();
    drop(file);
    let errors = lab.refused(&["try", "large.json"]);
    assert!(errors.contains("Input exceeds 64 MiB."), "{errors}");
    let piped = lab.run(&["try"], lab.open("large.json"));
    assert_eq!(String::from_utf8(piped.stderr).unwrap(), errors);
}

#[cfg(unix)]
#[test]
fn links_pipes_and_devices_behave_as_they_do_for_a_shell() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let lab = Lab::new();
    lab.put("plain.json", data().as_bytes());
    symlink("plain.json", lab.root.join("link.json")).unwrap();
    let text = lab.ok(&["try", "link.json"], Stdio::null());
    assert!(text.starts_with("2 records"));
    let text = lab.ok(&["try", "/dev/stdin"], lab.open("plain.json"));
    assert!(text.starts_with("2 records"));
    // This one never ends, so only the limit stops it.
    let errors = lab.refused(&["try", "/dev/zero"]);
    assert!(errors.contains("Input exceeds 64 MiB."), "{errors}");
    let closed = lab.root.join("closed.json");
    lab.put("closed.json", data().as_bytes());
    fs::set_permissions(&closed, PermissionsExt::from_mode(0o000)).unwrap();
    if File::open(&closed).is_ok() {
        return; // An administrator can read anything.
    }
    let errors = lab.refused(&["try", "closed.json"]);
    assert!(errors.contains("Unable to read that file."), "{errors}");
}
