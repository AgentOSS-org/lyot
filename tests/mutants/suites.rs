//! Lets a mutation run judge each mutant by the Python suites as well. Most of
//! Lyot's checks live there, so `cargo test` alone would call a mutant missed
//! that a suite catches. tests/mutants.sh copies this file into tests/ of a
//! scratch tree. Cargo does not build it from here.
use std::{
    env,
    process::{Command, Stdio},
};

#[test]
fn python_suites() {
    let names = env::var("LYOT_MUTANT_SUITES").unwrap_or_default();
    // One at a time and stop at the first failure, so a mutation job stays one
    // busy process.
    for name in names.split(',').filter(|n| !n.is_empty()) {
        // A private folder for each suite, as tests/suites.py gives it.
        let tmp = tempfile::tempdir().expect("scratch folder");
        let status = Command::new("python3")
            .arg(format!("tests/{name}.py"))
            .arg(env!("CARGO_BIN_EXE_lyot"))
            .env("TMPDIR", tmp.path())
            .env("TEMP", tmp.path())
            .env("TMP", tmp.path())
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .status()
            .expect("python3 on PATH");
        assert!(status.success(), "suite {name} failed");
    }
}
