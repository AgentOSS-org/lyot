//! A home folder of its own for each test, and the program to run in it.
#![allow(clippy::unwrap_used, dead_code, unreachable_pub)]
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
};

pub const LYOT: &str = env!("CARGO_BIN_EXE_lyot");

/// Everything that could lead from a test to the settings of whoever runs it.
const FOREIGN: [&str; 16] = [
    "CLAUDE_CONFIG_DIR",
    "CODEX_HOME",
    "COPILOT_HOME",
    "GEMINI_CLI_HOME",
    "GROK_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "OPENCODE_CONFIG",
    "OPENCODE_CONFIG_DIR",
    "LYOT_ROUTES",
    "LYOT_HOOK_MIN_TOKENS",
    "LYOT_CACHE_HOURS",
    "LYOT_WORKSPACE",
    "LYOT_DISABLED",
    "LYOT_HOOK_DEBUG",
    "FIELDKEEP_HOME",
];

pub struct Lab {
    _dir: tempfile::TempDir,
    pub home: PathBuf,
    pub work: PathBuf,
    pub state: PathBuf,
}

impl Lab {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let lab = Self {
            home: root.join("home"),
            work: root.join("work"),
            state: root.join("state"),
            _dir: dir,
        };
        fs::create_dir_all(&lab.home).unwrap();
        fs::create_dir_all(&lab.work).unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        lab
    }

    /// Put a file in the home folder.
    pub fn write(&self, name: &str, text: &str) -> PathBuf {
        let path = self.home.join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn read(&self, name: &str) -> String {
        fs::read_to_string(self.home.join(name)).unwrap()
    }

    /// A program for the PATH, as a shell script.
    #[cfg(unix)]
    pub fn program(&self, name: &str, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = self.bin().join(name);
        fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub fn bin(&self) -> PathBuf {
        self.home.parent().unwrap().join("bin")
    }

    /// The program with nothing of the outside in it but the system's own folders.
    pub fn command(&self, program: impl AsRef<Path>) -> Command {
        let mut command = Command::new(program.as_ref());
        for name in FOREIGN {
            command.env_remove(name);
        }
        let system = if cfg!(windows) {
            std::env::var_os("PATH").unwrap_or_default()
        } else {
            "/usr/bin:/bin".into()
        };
        let mut path = vec![self.bin()];
        path.extend(std::env::split_paths(&system));
        command
            .current_dir(&self.work)
            .env("HOME", &self.home)
            .env("USERPROFILE", &self.home)
            .env("APPDATA", self.home.join("AppData/Roaming"))
            .env("LYOT_HOME", &self.state)
            .env("PATH", std::env::join_paths(path).unwrap());
        command
    }

    pub fn lyot(&self, args: &[&str]) -> Command {
        let mut command = self.command(LYOT);
        command.args(args);
        // Agents that are on this computer are not in the lab.
        if cfg!(unix) {
            command.env("PATH", self.bin());
        }
        command
    }

    /// Run it and expect it to work.
    pub fn ok(&self, args: &[&str]) -> String {
        let out = send(&mut self.lyot(args), "");
        assert!(
            out.status.success(),
            "{args:?}: {}{}",
            text(&out),
            err(&out)
        );
        text(&out)
    }

    pub fn json(&self, args: &[&str]) -> Value {
        let all: Vec<&str> = ["--json"].iter().chain(args).copied().collect();
        serde_json::from_str(&self.ok(&all)).unwrap()
    }

    /// Send an event to a hook as the agent would. Nothing comes back if Lyot leaves it alone.
    pub fn hook(&self, args: &[&str], event: &Value) -> Option<Value> {
        answer(&send(&mut self.lyot(args), &event.to_string()))
    }
}

/// What an agent sees of a hook. Whatever happens, it must never see an error.
pub fn answer(out: &Output) -> Option<Value> {
    assert_eq!(out.status.code(), Some(0), "{}", err(out));
    assert_eq!(err(out), "", "an agent could show this to somebody");
    let text = text(out);
    (!text.is_empty()).then(|| serde_json::from_str(&text).unwrap())
}

pub fn send(command: &mut Command, stdin: &str) -> Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // A program that ends before it reads everything is fine.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

pub fn text(out: &Output) -> String {
    String::from_utf8(out.stdout.clone()).unwrap()
}

pub fn err(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// Structured data of about this many records. Forty are about 3,000 tokens.
pub fn records(count: usize) -> String {
    let runs: Vec<Value> = (0..count)
        .map(|n| {
            json!({
                "id": 1000 + n,
                "name": format!("job-{n}"),
                "status": if n == 7 { "failure" } else { "success" },
                "url": format!("https://api.example.com/repos/o/r/actions/runs/{n}"),
                "message": format!("Change {n} moves the retry limit out of the loop and into the client, where it belongs"),
            })
        })
        .collect();
    json!({"total_count": count, "runs": runs}).to_string()
}

/// The ID that a card gives for the original.
pub fn run_id(card: &str) -> String {
    let id = card
        .lines()
        .find_map(|line| line.split_once("lyot raw "))
        .map(|(_, id)| id.trim().to_owned())
        .unwrap_or_else(|| panic!("no ID in {card}"));
    assert_eq!(id.len(), 16, "{id}");
    assert_ne!(id, "0".repeat(16));
    id
}
