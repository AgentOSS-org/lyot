//! `lyot update`. The only client command that contacts get.lyot.dev, and only when someone runs it.
//!
//! The installer that shipped with this build does the work. It carries the release keys, so an
//! update never runs a script it has just downloaded.
use serde::Serialize;
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const INSTALLER: &str = include_str!("../install/install.sh");
const RECEIPT: &str = ".lyot-install.json";
const HERE: &str = env!("CARGO_PKG_VERSION");
const NPM: &str = "npm install -g @agentoss/lyot@latest";
const NOTES: &str = "https://github.com/AgentOSS-org/lyot/releases/tag/v";

#[derive(Debug, Serialize)]
pub struct Report {
    /// The version in place when the command ends.
    installed: String,
    latest: String,
    available: bool,
    updated: bool,
    /// What brings this copy up to date. Unknown for one that somebody built.
    #[serde(skip)]
    command: Option<&'static str>,
}

/// Order releases. A trial such as 1.2.0-rc.1 comes before 1.2.0.
fn rank(version: &str) -> Option<([u64; 3], bool)> {
    let (numbers, trial) = match version.split_once('-') {
        Some((numbers, _)) => (numbers, true),
        None => (version, false),
    };
    let mut parts = numbers.split('.').map(|n| n.parse().ok());
    let rank = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some((rank, !trial))
}

fn installer(args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new("sh")
        .args(["-c", INSTALLER, "install.sh"])
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| "Update failed: cannot start sh. Nothing changed.")?;
    if out.status.success() {
        return String::from_utf8(out.stdout)
            .map_err(|_| "Update failed: unreadable installer output.".into());
    }
    let errors = String::from_utf8_lossy(&out.stderr);
    let reason = errors
        .lines()
        .rev()
        .find_map(|l| l.strip_prefix("error: "))
        .unwrap_or("the installer stopped early.");
    Err(format!("Update failed: {reason}"))
}

/// What updates a copy in this folder. A package manager keeps its own record of the files, so
/// look for one first.
fn command(dir: &Path) -> Option<&'static str> {
    if dir
        .components()
        .any(|part| part.as_os_str() == "node_modules")
    {
        return Some(NPM);
    }
    // uv and pipx give each tool a folder of its own and leave a note in it.
    let home = dir.parent()?;
    if home.join("uv-receipt.toml").is_file() {
        return Some("uv tool upgrade lyot");
    }
    if home.join("pipx_metadata.json").is_file() {
        return Some("pipx upgrade lyot");
    }
    if packaged(home) {
        return Some("pip install -U lyot");
    }
    dir.join(RECEIPT).is_file().then_some("lyot update")
}

/// Whether a Python here lists Lyot, as in lib/python3.12/site-packages/lyot-0.1.2.dist-info.
fn packaged(home: &Path) -> bool {
    let list = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten();
    let ours = |entry: fs::DirEntry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with("lyot-") && name.ends_with(".dist-info")
    };
    list(home.join("lib")).any(|python| {
        ["site-packages", "dist-packages"]
            .iter()
            .any(|kind| list(python.path().join(kind)).any(ours))
    })
}

pub fn run(check: bool, progress: bool) -> Result<Report, String> {
    let dir = env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(Path::to_owned));
    let command = dir.as_deref().and_then(command);
    // Only a copy that the installer manages is ever replaced.
    if !check && command != Some("lyot update") {
        let hint = command.map_or_else(
            || {
                "Update it the way you installed it, for example with git pull and cargo install."
                    .into()
            },
            |command| format!("Update it with: {command}"),
        );
        return Err(format!(
            "Update failed: this copy did not come from Lyot's installer, so it was left alone.\n{hint}"
        ));
    }
    let tag = installer(&["--print-latest".as_ref()])?;
    let latest = tag.trim().trim_start_matches('v').to_owned();
    let newer = rank(&latest).ok_or("Update failed: the release list has no usable version.")?
        > rank(HERE).ok_or("Update failed: this build has no release version.")?;
    let mut report = Report {
        installed: HERE.into(),
        latest,
        available: newer,
        updated: false,
        command,
    };
    let Some(dir) = dir.filter(|_| newer && !check) else {
        return Ok(report);
    };
    if progress {
        let _ = writeln!(
            std::io::stderr().lock(),
            "Downloading Lyot {} from get.lyot.dev",
            report.latest
        );
    }
    installer(&[
        "--bin-dir".as_ref(),
        dir.as_os_str(),
        "--version".as_ref(),
        report.latest.as_ref(),
        "--no-run-demo".as_ref(),
    ])?;
    let starts = Command::new(dir.join("lyot"))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout).trim() == format!("lyot {}", report.latest)
        });
    if !starts {
        return Err(format!(
            "Update failed: Lyot {} is in place but does not start here.\n\
             Go back with: curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --bin-dir '{}' --version {HERE}",
            report.latest,
            dir.display()
        ));
    }
    report.installed.clone_from(&report.latest);
    report.available = false;
    report.updated = true;
    Ok(report)
}

pub fn describe(r: &Report) -> String {
    let Report {
        installed, latest, ..
    } = r;
    if r.updated {
        format!(
            "Updated Lyot from {HERE} to {latest}. Your filters and history are unchanged.\n\
             What's new: {NOTES}{latest}\n\
             If lyot-server is running, restart it to use the new version."
        )
    } else if r.available {
        format!(
            "Lyot {latest} is available. You have {installed}.\n\
             What's new: {NOTES}{latest}\n\
             {}",
            r.command.map_or_else(
                || "Install it the way you installed this copy.".into(),
                |command| format!("Install it with: {command}"),
            )
        )
    } else if installed == latest {
        format!("Lyot {installed} is the latest version.")
    } else {
        format!("You have Lyot {installed}, which is newer than the latest release, {latest}.")
    }
}

#[cfg(test)]
mod tests {
    use super::rank;

    #[test]
    fn releases_are_ordered_by_number() {
        let sorted = ["0.1.1", "0.1.2", "0.1.10", "0.2.0-rc.1", "0.2.0", "1.0.0"];
        for pair in sorted.windows(2) {
            assert!(rank(pair[0]) < rank(pair[1]), "{pair:?}");
        }
        for wrong in ["", "1", "1.2", "1.2.3.4", "1.2.x", "v1.2.3", "1..3"] {
            assert_eq!(rank(wrong), None, "{wrong}");
        }
    }
}
