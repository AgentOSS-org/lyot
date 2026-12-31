//! Runs the Claude Code hook and the plugins of other agents against this build. Needs Node, and
//! says so when there is none.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use std::process::Command;

fn node(script: &str) {
    let dir = tempfile::tempdir().unwrap();
    let run = Command::new("node")
        .args([script, env!("CARGO_BIN_EXE_lyot")])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .env("TMPDIR", dir.path())
        .output();
    let out = match run {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("Skipped {script}: node is not installed.");
            return;
        }
        run => run.unwrap(),
    };
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn hook_checks() {
    node("tests/claude_code.mjs");
}

#[test]
fn plugins_in_stub_hosts() {
    node("tests/plugins.mjs");
}

#[test]
fn hook_demo() {
    node("examples/claude_code_demo.mjs");
}
