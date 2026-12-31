//! `lyot skill install`, `uninstall` and `status`, run as a person would, each in a home of its own.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::{Command, Output},
};

const GUIDE: &str = include_str!("../skills/lyot/SKILL.md");
const CLAUDE: &str = ".claude/skills/lyot/SKILL.md";
const AGENTS: &str = ".agents/skills/lyot/SKILL.md";
const GEMINI: &str = ".gemini/config/skills/lyot/SKILL.md";

struct Lab {
    _dir: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (home, project) = (root.join("home"), root.join("project"));
        fs::create_dir(&home).unwrap();
        fs::create_dir(&project).unwrap();
        Self {
            _dir: dir,
            home,
            project,
        }
    }
    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_lyot"))
            .args(args)
            .current_dir(&self.project)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("LYOT_HOME", self.home.join("lyot-data"))
            .env_remove("CLAUDE_CONFIG_DIR")
            .output()
            .unwrap()
    }
    fn ok(&self, args: &[&str]) -> String {
        let out = self.run(args);
        let errors = String::from_utf8(out.stderr).unwrap();
        assert!(out.status.success(), "{args:?}: {errors}");
        assert_eq!(errors, "");
        String::from_utf8(out.stdout).unwrap()
    }
    fn refused(&self, args: &[&str]) -> String {
        let out = self.run(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}");
        assert!(out.stdout.is_empty());
        String::from_utf8(out.stderr).unwrap()
    }
    /// The state and the action for each place.
    fn json(&self, args: &[&str]) -> Vec<(String, String)> {
        let all: Vec<_> = ["--json", "skill"].iter().chain(args).copied().collect();
        let out: Value = serde_json::from_str(&self.ok(&all)).unwrap();
        let word = |v: &Value| v.as_str().unwrap_or_default().to_owned();
        let targets = out["targets"].as_array().unwrap();
        targets
            .iter()
            .map(|t| (word(&t["state"]), word(&t["action"])))
            .collect()
    }
    fn states(&self, args: &[&str]) -> Vec<String> {
        self.json(args).into_iter().map(|t| t.0).collect()
    }
    fn actions(&self, args: &[&str]) -> Vec<String> {
        self.json(args).into_iter().map(|t| t.1).collect()
    }
}

fn put(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// Every file below a folder.
fn files(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut left = vec![root.to_owned()];
    while let Some(dir) = left.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                left.push(path);
            } else {
                let name = path.strip_prefix(root).unwrap().to_str().unwrap();
                found.push(name.replace('\\', "/"));
            }
        }
    }
    found.sort();
    found
}

#[test]
fn printing_the_skill_still_works() {
    let lab = Lab::new();
    let full = include_str!("../docs/agent-reference.md");
    assert_eq!(lab.ok(&["skill"]), GUIDE);
    assert_eq!(lab.ok(&["skill", "--full"]), full);
    assert_eq!(lab.ok(&["--stateless", "skill"]), GUIDE);
    for (args, text) in [
        (vec!["skill", "--json"], GUIDE),
        (vec!["--json", "skill", "--full"], full),
    ] {
        let out: Value = serde_json::from_str(&lab.ok(&args)).unwrap();
        assert_eq!(out, serde_json::json!({"skill":text}));
    }
    lab.refused(&["skill", "--full", "install"]);
    lab.refused(&["skill", "nonsense"]);
    assert!(files(&lab.home).is_empty());
}

#[test]
fn installs_once_and_removes_only_its_own_files() {
    let lab = Lab::new();
    let other = lab.home.join(".claude/skills/other/SKILL.md");
    let beside = lab.home.join(".agents/skills/lyot/notes.md");
    put(&other, "other");
    put(&beside, "notes");
    assert_eq!(lab.states(&["status"]), ["absent", "absent"]);
    assert_eq!(lab.actions(&["install"]), ["installed", "installed"]);
    for place in [CLAUDE, AGENTS] {
        assert_eq!(fs::read_to_string(lab.home.join(place)).unwrap(), GUIDE);
    }
    assert_eq!(lab.actions(&["install"]), ["unchanged", "unchanged"]);
    assert_eq!(lab.states(&["status"]), ["installed", "installed"]);
    assert_eq!(lab.actions(&["uninstall"]), ["removed", "removed"]);
    assert_eq!(lab.actions(&["uninstall"]), ["absent", "absent"]);
    // No temporary file, database or empty skill folder stays.
    assert_eq!(
        files(&lab.home),
        [
            ".agents/skills/lyot/notes.md",
            ".claude/skills/other/SKILL.md"
        ]
    );
    assert!(!lab.home.join(".claude/skills/lyot").exists());
}

#[test]
fn agents_choose_the_folders() {
    for (agent, home, project) in [
        ("claude", vec![CLAUDE], vec![CLAUDE]),
        ("codex", vec![AGENTS], vec![AGENTS]),
        ("opencode,cursor,gemini", vec![AGENTS], vec![AGENTS]),
        ("antigravity", vec![GEMINI], vec![AGENTS]),
        ("codex,antigravity", vec![AGENTS, GEMINI], vec![AGENTS]),
        ("all", vec![AGENTS, CLAUDE, GEMINI], vec![AGENTS, CLAUDE]),
    ] {
        let lab = Lab::new();
        lab.ok(&["skill", "install", "--agent", agent]);
        assert_eq!(files(&lab.home), home, "{agent}");
        assert!(files(&lab.project).is_empty());
        lab.ok(&["skill", "uninstall", "--agent", agent]);
        assert!(files(&lab.home).is_empty());
        lab.ok(&["skill", "install", "--project", "--agent", agent]);
        assert_eq!(files(&lab.project), project, "{agent}");
        assert!(files(&lab.home).is_empty());
    }
    let lab = Lab::new();
    lab.ok(&["skill", "install", "--agent", "claude", "--agent", "codex"]);
    assert_eq!(files(&lab.home), [AGENTS, CLAUDE]);
    lab.refused(&["skill", "install", "--agent", "someone"]);
    // Antigravity joins by itself only where Gemini's folder is.
    fs::create_dir(lab.home.join(".gemini")).unwrap();
    let default = ["unchanged", "unchanged", "installed"];
    assert_eq!(lab.actions(&["install"]), default);
}

#[test]
fn a_dry_run_changes_nothing() {
    let lab = Lab::new();
    let plan = lab.json(&["install", "--dry-run"]);
    assert_eq!(plan[0], ("absent".into(), "would_install".into()));
    let told = |args: &[&str], word: &str| {
        let text = lab.ok(args);
        let lines: Vec<_> = text.lines().collect();
        let (last, rest) = lines.split_last().unwrap();
        assert_eq!(*last, "Dry run. Nothing changed.");
        assert!(rest.iter().all(|l| l.starts_with(word)), "{text}");
    };
    told(&["skill", "install", "--dry-run"], "would install  ");
    assert!(files(&lab.home).is_empty());
    lab.ok(&["skill", "install"]);
    let plan = lab.json(&["uninstall", "--dry-run"]);
    assert_eq!(plan[0], ("installed".into(), "would_remove".into()));
    told(&["skill", "uninstall", "--dry-run"], "would remove  ");
    told(&["skill", "install", "--dry-run"], "would keep  ");
    for file in [AGENTS, CLAUDE] {
        fs::write(lab.home.join(file), "mine").unwrap();
    }
    let force = ["skill", "install", "--dry-run", "--force"];
    told(&force, "would replace  ");
    for file in [AGENTS, CLAUDE] {
        fs::write(lab.home.join(file), include_str!("skill-0.1.5.md")).unwrap();
    }
    told(&["skill", "install", "--dry-run"], "would update  ");
    assert_eq!(files(&lab.home), [AGENTS, CLAUDE]);
}

#[test]
fn an_edited_skill_stays_unless_forced() {
    let lab = Lab::new();
    let edited = format!("{GUIDE}\nMy own note.\n");
    put(&lab.home.join(AGENTS), &edited);
    for command in ["install", "uninstall"] {
        assert!(lab.refused(&["skill", command]).contains("--force"));
        lab.refused(&["skill", command, "--dry-run"]);
        // The other folder is left alone too.
        assert_eq!(files(&lab.home), [AGENTS]);
        assert_eq!(fs::read_to_string(lab.home.join(AGENTS)).unwrap(), edited);
    }
    assert_eq!(lab.states(&["status"]), ["absent", "customized"]);
    assert_eq!(
        lab.actions(&["install", "--force"]),
        ["installed", "replaced"]
    );
    assert_eq!(fs::read_to_string(lab.home.join(AGENTS)).unwrap(), GUIDE);
    fs::write(lab.home.join(AGENTS), [0xff, 0xfe]).unwrap();
    assert_eq!(lab.states(&["status"]), ["installed", "customized"]);
    lab.ok(&["skill", "uninstall", "--force"]);
    assert!(files(&lab.home).is_empty());
}

#[test]
fn an_older_release_updates_without_force() {
    let lab = Lab::new();
    let newer = include_str!("skill-0.1.5.md");
    // The guide that 0.1.2 to 0.1.4 shipped.
    let older = newer
        .replace(
            "those that have one. An empty list counts as having one.",
            "those that have one, even an empty list.",
        )
        .replace(" `profile update` saves these.", "");
    assert_ne!(older, newer);
    put(&lab.home.join(AGENTS), &GUIDE.replace('\n', "\r\n"));
    for old in [newer, &older] {
        put(&lab.home.join(CLAUDE), old);
        assert_eq!(lab.states(&["status"]), ["outdated", "installed"]);
        assert_eq!(lab.actions(&["install"]), ["updated", "unchanged"]);
    }
    put(&lab.home.join(CLAUDE), newer);
    assert_eq!(lab.actions(&["uninstall"]), ["removed", "removed"]);
}

#[test]
fn a_folder_in_place_of_the_file_is_refused() {
    let lab = Lab::new();
    fs::create_dir_all(lab.home.join(CLAUDE)).unwrap();
    assert_eq!(lab.states(&["status"]), ["blocked", "absent"]);
    lab.refused(&["skill", "install", "--force"]);
    lab.refused(&["skill", "uninstall", "--force"]);
    assert!(files(&lab.home).is_empty());
}

#[cfg(unix)]
#[test]
fn links_are_never_followed() {
    use std::os::unix::fs::symlink;
    let lab = Lab::new();
    let outside = lab.project.join("outside");
    let target = outside.join("SKILL.md");
    put(&target, GUIDE);
    let check = |args: &[&str]| {
        for command in ["install", "uninstall"] {
            let all: Vec<_> = ["skill", command, "--force", "--agent", "claude"]
                .iter()
                .chain(args)
                .copied()
                .collect();
            assert!(lab.refused(&all).contains("link"));
        }
        assert_eq!(fs::read_to_string(&target).unwrap(), GUIDE);
        assert_eq!(files(&outside), ["SKILL.md"]);
    };
    // The file, a link that leads nowhere, then the skill's folder.
    let file = lab.home.join(CLAUDE);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    symlink(&target, &file).unwrap();
    check(&[]);
    fs::remove_file(&file).unwrap();
    symlink(lab.project.join("nowhere"), &file).unwrap();
    check(&[]);
    fs::remove_dir_all(file.parent().unwrap()).unwrap();
    symlink(&outside, file.parent().unwrap()).unwrap();
    check(&[]);
    // Somebody else's project can hold a link higher up.
    symlink(&outside, lab.project.join(".claude")).unwrap();
    check(&["--project"]);
}

/// `--force` is about edits. It never reaches a file through a link, whatever that file holds.
#[cfg(unix)]
#[test]
fn force_leaves_the_target_of_a_link_alone() {
    use std::os::unix::fs::{MetadataExt, symlink};
    let lab = Lab::new();
    let outside = lab.project.join("outside");
    let precious = outside.join("SKILL.md");
    put(&precious, "precious");
    let before = fs::metadata(&precious).unwrap();
    for (folder, option) in [
        (".claude/skills", "claude"),
        (".agents/skills", "codex"),
        (".gemini/config/skills", "antigravity"),
    ] {
        let skill = lab.home.join(folder).join("lyot");
        for whole in [true, false] {
            if whole {
                fs::create_dir_all(skill.parent().unwrap()).unwrap();
                symlink(&outside, &skill).unwrap();
            } else {
                fs::create_dir_all(&skill).unwrap();
                symlink(&precious, skill.join("SKILL.md")).unwrap();
            }
            for command in ["install", "uninstall"] {
                lab.refused(&["skill", command, "--force", "--agent", option]);
                // One bad place stops the good ones as well.
                lab.refused(&["skill", command, "--force", "--agent", "all"]);
            }
            assert_eq!(lab.states(&["status", "--agent", option]), ["blocked"]);
            if whole {
                assert!(skill.is_symlink());
                fs::remove_file(&skill).unwrap();
            } else {
                assert!(skill.join("SKILL.md").is_symlink());
                fs::remove_dir_all(&skill).unwrap();
            }
        }
    }
    // A second name for the same file is not a link to follow: only this name changes.
    let named = lab.home.join(CLAUDE);
    for command in ["install", "uninstall"] {
        fs::create_dir_all(named.parent().unwrap()).unwrap();
        fs::hard_link(&precious, &named).unwrap();
        lab.ok(&["skill", command, "--force", "--agent", "claude"]);
        let _ = fs::remove_file(&named);
    }
    // In a project, no folder on the way may be a link either.
    for place in [".claude", ".claude/skills", ".agents", ".agents/skills"] {
        put(&outside.join("skills/lyot/SKILL.md"), "precious");
        put(&outside.join("lyot/SKILL.md"), "precious");
        let link = lab.project.join(place);
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        symlink(&outside, &link).unwrap();
        for command in ["install", "uninstall"] {
            lab.refused(&["skill", command, "--force", "--project"]);
        }
        fs::remove_file(&link).unwrap();
        for file in ["SKILL.md", "lyot/SKILL.md", "skills/lyot/SKILL.md"] {
            assert_eq!(fs::read_to_string(outside.join(file)).unwrap(), "precious");
        }
    }
    let after = fs::metadata(&precious).unwrap();
    assert_eq!((after.ino(), after.len()), (before.ino(), before.len()));
}

/// A project can come from anybody, and so can the names of its folders.
#[cfg(unix)]
#[test]
fn a_hostile_folder_name_cannot_change_the_screen_or_stop_the_program() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let run = |lab: &Lab, dir: &Path, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_lyot"))
            .args(args)
            .current_dir(dir)
            .env("HOME", &lab.home)
            .output()
            .unwrap();
        assert!(matches!(out.status.code(), Some(0 | 2)), "{out:?}");
        String::from_utf8([out.stdout, out.stderr].concat()).unwrap()
    };
    // macOS keeps no names that are not text.
    let names: &[&[u8]] = if cfg!(target_os = "macos") {
        &["x\u{1b}[2J\u{202e}y".as_bytes()]
    } else {
        &["x\u{1b}[2J\u{202e}y".as_bytes(), b"x\xff"]
    };
    for name in names {
        let lab = Lab::new();
        let dir = lab.project.join(OsStr::from_bytes(name));
        fs::create_dir(&dir).unwrap();
        for args in [
            &["skill", "status", "--project"][..],
            &["skill", "install", "--project"],
            &["skill", "uninstall", "--project"],
        ] {
            let text = run(&lab, &dir, args);
            assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text}");
            let json = run(&lab, &dir, &[&["--json"], args].concat());
            let out: Value = serde_json::from_str(&json).unwrap();
            assert_eq!(out["targets"].as_array().unwrap().len(), 2);
        }
        put(&dir.join(CLAUDE), "mine");
        let text = run(&lab, &dir, &["skill", "install", "--project"]);
        assert!(text.contains("--force"));
        assert!(!text.contains(['\u{1b}', '\u{202e}']), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn a_linked_folder_at_home_is_the_owners_choice() {
    let lab = Lab::new();
    fs::create_dir_all(lab.home.join(".agents/skills")).unwrap();
    fs::create_dir(lab.home.join(".claude")).unwrap();
    std::os::unix::fs::symlink("../.agents/skills", lab.home.join(".claude/skills")).unwrap();
    lab.ok(&["skill", "install"]);
    assert_eq!(fs::read_to_string(lab.home.join(CLAUDE)).unwrap(), GUIDE);
    assert_eq!(lab.states(&["status"]), ["installed", "installed"]);
    lab.ok(&["skill", "uninstall"]);
    assert!(files(&lab.home).is_empty());
}

#[cfg(unix)]
#[test]
fn a_failed_write_leaves_no_temporary_file() {
    use std::os::unix::fs::PermissionsExt;
    let lab = Lab::new();
    let dir = lab.home.join(".claude/skills/lyot");
    fs::create_dir_all(&dir).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    if fs::write(dir.join("probe"), "").is_ok() {
        return; // An administrator can write anywhere.
    }
    let out = lab.run(&["skill", "install", "--agent", "claude"]);
    assert!(!out.status.success());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(files(&lab.home).is_empty());
}

#[test]
fn needs_a_home_folder() {
    let lab = Lab::new();
    let out = Command::new(env!("CARGO_BIN_EXE_lyot"))
        .args(["skill", "install"])
        .current_dir(&lab.project)
        .env_remove("USERPROFILE")
        .env("HOME", "relative")
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(files(&lab.project).is_empty());
}
