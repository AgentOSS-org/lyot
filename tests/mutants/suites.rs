//! Lets a mutation run judge each mutant by the Python suites as well, and by
//! the small-range tests in proofs/. Most of Lyot's checks live there, so
//! `cargo test` alone would call a mutant missed that a suite catches.
//! tests/mutants.sh copies this file into tests/ of a scratch tree. Cargo
//! does not build it from here.
use std::{
    env, fs,
    os::unix::fs::PermissionsExt,
    process::{Command, Stdio},
};

#[test]
fn python_suites() {
    let names = env::var("LYOT_MUTANT_SUITES").unwrap_or_default();
    // One at a time and stop at the first failure, so a mutation job stays one
    // busy process.
    for name in names.split(',').filter(|n| !n.is_empty()) {
        // A private folder for each suite, as tests/suites.py gives it. Some
        // suites refuse a folder that the group may write to.
        let tmp = tempfile::Builder::new()
            .prefix("lyot-suite-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .expect("scratch folder");
        let mut command = if name == "proofs" {
            // The proof crate cuts its functions out of this same tree.
            let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
            cargo.args(["test", "--quiet", "--locked", "--manifest-path"]);
            cargo.arg("proofs/Cargo.toml");
            cargo
        } else {
            let mut python = Command::new("python3");
            python.arg(format!("tests/{name}.py"));
            python.arg(env!("CARGO_BIN_EXE_lyot"));
            python
        };
        let status = command
            .env("TMPDIR", tmp.path())
            .env("TEMP", tmp.path())
            .env("TMP", tmp.path())
            .env("PYTHONDONTWRITEBYTECODE", "1")
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .status()
            .expect("python3 and cargo on PATH");
        assert!(status.success(), "suite {name} failed");
    }
}
