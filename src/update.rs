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

#[cfg(not(windows))]
const INSTALLER: &str = include_str!("../install/install.sh");
#[cfg(windows)]
const INSTALLER: &str = include_str!("../install/install.ps1");
const RECEIPT: &str = ".lyot-install.json";
const HERE: &str = env!("CARGO_PKG_VERSION");
const NPM: &str = "npm install -g @agentoss/lyot@latest";
const UV: &str = "uv tool upgrade lyot";
const UVX: &str = "uvx lyot@latest";
const PIPX: &str = "pipx upgrade lyot";
const PIP: &str = "pip install -U lyot";
const BREW: &str = "brew upgrade lyot";
const SCOOP: &str = "scoop update lyot";
const CARGO: &str = "cargo install --locked lyot";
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

/// The installer that puts this version in this folder, or only prints the newest version.
#[cfg(not(windows))]
fn prepare(script: &str, install: Option<(&Path, &str)>) -> Command {
    let mut command = Command::new("sh");
    command.args(["-c", script, "install.sh"]);
    match install {
        Some((dir, version)) => {
            command
                .arg("--bin-dir")
                .arg(dir)
                .args(["--version", version, "--no-run-demo"])
        }
        None => command.arg("--print-latest"),
    };
    command
}

/// The script and its values travel in variables. So nothing has to be quoted, no file is left
/// behind, and a policy against script files does not matter.
#[cfg(windows)]
fn prepare(script: &str, install: Option<(&Path, &str)>) -> Command {
    use std::os::windows::process::CommandExt;
    // A console of its own that nobody sees. The change to UTF-8 stays in there.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let windows = env::var_os("SystemRoot").map_or_else(|| r"C:\Windows".into(), PathBuf::from);
    let mut command = Command::new(windows.join(r"System32\WindowsPowerShell\v1.0\powershell.exe"));
    let options = if let Some((dir, version)) = install {
        command
            .env("LYOT_INSTALL_DIR", dir)
            .env("LYOT_INSTALL_VERSION", version);
        "-BinDir $env:LYOT_INSTALL_DIR -Version $env:LYOT_INSTALL_VERSION -NoRunDemo"
    } else {
        "-PrintLatest"
    };
    command
        .env("LYOT_INSTALLER", script)
        // From PowerShell 7 this names modules that Windows PowerShell cannot load.
        .env_remove("PSModulePath")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!(
            "[Console]::OutputEncoding = New-Object System.Text.UTF8Encoding $false; \
             & ([scriptblock]::Create($env:LYOT_INSTALLER)) {options}"
        ))
        .creation_flags(CREATE_NO_WINDOW);
    command
}

fn installer(script: &str, install: Option<(&Path, &str)>) -> Result<String, String> {
    let out = prepare(script, install)
        .stdin(Stdio::null())
        .output()
        .map_err(|_| {
            let shell = if cfg!(windows) { "PowerShell" } else { "sh" };
            format!("Update failed: cannot start {shell}. Nothing changed.")
        })?;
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

/// The folder of this program, also when a package manager put a link to it on the PATH.
fn folder() -> Option<PathBuf> {
    let mut exe = env::current_exe().ok()?;
    // Linux follows the link itself. Windows would answer with a form of the path that
    // PowerShell does not understand.
    if cfg!(not(windows)) {
        exe = fs::canonicalize(&exe).unwrap_or(exe);
    }
    exe.parent().map(Path::to_owned)
}

/// A folder as a person has to type it in a shell, so that one such as Zoë's programs arrives whole.
fn quoted(dir: &Path) -> String {
    let inside = if cfg!(windows) { "''" } else { r#"'"'"'"# };
    format!("'{}'", dir.display().to_string().replace('\'', inside))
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
    let home = dir.parent()?;
    // As in /opt/homebrew/Cellar/lyot/0.1.7/bin. Homebrew links to it from its own bin folder.
    if home
        .parent()
        .is_some_and(|dir| dir.ends_with("Cellar/lyot"))
    {
        return Some(BREW);
    }
    // As in scoop\apps\lyot\current. The note is Scoop's own.
    if home.ends_with("apps/lyot") && dir.join("install.json").is_file() {
        return Some(SCOOP);
    }
    // uv and pipx give each tool a folder of its own and leave a note in it.
    if home.join("uv-receipt.toml").is_file() {
        return Some(UV);
    }
    if home.join("pipx_metadata.json").is_file() {
        return Some(PIPX);
    }
    // uvx runs a copy from uv's cache, as in archive-v0/F4aVzEC-GXcr2YLn/bin.
    let cache = home.parent().and_then(Path::file_name);
    if home.join("pyvenv.cfg").is_file()
        && cache.is_some_and(|name| {
            let name = name.to_string_lossy();
            ["archive-v", "environments-v", "builds-v"]
                .iter()
                .any(|kind| name.starts_with(kind))
        })
    {
        return Some(UVX);
    }
    if packaged(home) {
        return Some(PIP);
    }
    if dir.join(RECEIPT).is_file() {
        return Some("lyot update");
    }
    // cargo install and cargo binstall list what they installed. A copy built from a checkout
    // is listed too, but with its folder in place of the registry.
    if fs::read_to_string(home.join(".crates.toml")).is_ok_and(|list| {
        list.lines()
            .any(|line| line.starts_with("\"lyot ") && line.contains("(registry+"))
    }) {
        return Some(CARGO);
    }
    #[cfg(windows)]
    return copied(dir, |name| env::var_os(name).map(PathBuf::from));
    #[cfg(not(windows))]
    None
}

/// On Windows, uv and pipx put a copy of the program in .local\bin and keep their note elsewhere.
#[cfg(any(windows, test))]
fn copied(dir: &Path, var: impl Fn(&str) -> Option<PathBuf>) -> Option<&'static str> {
    if !dir.ends_with(".local/bin") {
        return None;
    }
    [
        ("UV_TOOL_DIR", "lyot/uv-receipt.toml", UV),
        ("APPDATA", "uv/tools/lyot/uv-receipt.toml", UV),
        ("APPDATA", "uv/data/tools/lyot/uv-receipt.toml", UV),
        ("PIPX_HOME", "venvs/lyot/pipx_metadata.json", PIPX),
        (
            "LOCALAPPDATA",
            "pipx/pipx/venvs/lyot/pipx_metadata.json",
            PIPX,
        ),
        ("USERPROFILE", "pipx/venvs/lyot/pipx_metadata.json", PIPX),
        (
            "USERPROFILE",
            ".local/pipx/venvs/lyot/pipx_metadata.json",
            PIPX,
        ),
    ]
    .iter()
    .find(|(name, note, _)| var(name).is_some_and(|root| root.join(note).is_file()))
    .map(|(.., command)| *command)
}

/// Whether a Python here lists Lyot, as in lib/python3.12/site-packages/lyot-0.1.2.dist-info.
/// Windows has Lib\site-packages, or only site-packages for one user's Python.
fn packaged(home: &Path) -> bool {
    let list = |dir: PathBuf| fs::read_dir(dir).into_iter().flatten().flatten();
    let ours = |entry: fs::DirEntry| {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        name.starts_with("lyot-") && name.ends_with(".dist-info")
    };
    list(home.join("lib"))
        .map(|python| python.path())
        .chain([home.join("Lib"), home.to_owned()])
        .any(|python| {
            ["site-packages", "dist-packages"]
                .iter()
                .any(|kind| list(python.join(kind)).any(ours))
        })
}

pub fn run(check: bool, progress: bool) -> Result<Report, String> {
    let dir = folder();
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
    let tag = installer(INSTALLER, None)?;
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
    installer(INSTALLER, Some((&dir, &report.latest)))?;
    let starts = Command::new(dir.join(format!("lyot{}", env::consts::EXE_SUFFIX)))
        .arg("--version")
        .stdin(Stdio::null())
        .output()
        .is_ok_and(|o| {
            String::from_utf8_lossy(&o.stdout).trim() == format!("lyot {}", report.latest)
        });
    if !starts {
        let dir = quoted(&dir);
        let back = if cfg!(windows) {
            format!(
                "& ([scriptblock]::Create((irm https://get.lyot.dev/install.ps1))) -BinDir {dir} -Version {HERE}"
            )
        } else {
            format!(
                "curl -fsSL https://get.lyot.dev/install.sh | sh -s -- --bin-dir {dir} --version {HERE}"
            )
        };
        return Err(format!(
            "Update failed: Lyot {} is in place but does not start here.\nGo back with: {back}",
            report.latest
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
    use super::{BREW, CARGO, PIP, PIPX, SCOOP, UV, UVX, command, copied, installer, quoted, rank};
    use std::{fs, path::Path};

    /// Stands in for the installer. Answers with what it was given.
    const ECHO: &str = if cfg!(windows) {
        r#"param([string]$BinDir, [string]$Version, [switch]$NoRunDemo, [switch]$PrintLatest)
if ($PrintLatest) { Write-Output "v1.2.3"; return }
[Console]::Error.WriteLine("error: $BinDir|$Version|$NoRunDemo")
exit 1"#
    } else {
        r#"if [ "$1" = --print-latest ]; then echo v1.2.3; exit; fi
echo "error: $2|$4|$([ "$5" = --no-run-demo ] && echo True)" >&2
exit 1"#
    };

    #[test]
    fn the_installer_gets_its_values_unchanged() {
        assert_eq!(installer(ECHO, None).unwrap().trim(), "v1.2.3");
        let odd = Path::new("/tmp/Zo\u{eb}'s $HOME; `x` %PATH% & y");
        assert_eq!(
            installer(ECHO, Some((odd, "9.9.9"))).unwrap_err(),
            format!("Update failed: {}|9.9.9|True", odd.display())
        );
    }

    #[test]
    fn a_folder_is_quoted_as_its_shell_reads_it() {
        let plain = Path::new("/home/zoe/my bin");
        assert_eq!(quoted(plain), "'/home/zoe/my bin'");
        let odd = quoted(Path::new("/home/zoe/Zo\u{eb}'s $HOME `x`"));
        if cfg!(windows) {
            assert_eq!(odd, "'/home/zoe/Zo\u{eb}''s $HOME `x`'");
        } else {
            assert_eq!(odd, "'/home/zoe/Zo\u{eb}'\"'\"'s $HOME `x`'");
        }
    }

    #[test]
    fn the_windows_installer_fits_in_a_variable() {
        let script = include_str!("../install/install.ps1");
        assert!(script.is_ascii() && script.len() < 32_000);
    }

    #[test]
    fn each_kind_of_copy_has_its_command() {
        let root = tempfile::tempdir().unwrap();
        let place = |dir: &str, notes: &[&str]| {
            let dir = root.path().join(dir);
            fs::create_dir_all(&dir).unwrap();
            for note in notes {
                let note = dir.parent().unwrap().join(note);
                fs::create_dir_all(note.parent().unwrap()).unwrap();
                fs::write(note, "").unwrap();
            }
            dir
        };
        let listed = "Lib/site-packages/lyot-9.dist-info/METADATA";
        for (dir, notes, expected) in [
            ("a/bin", &[][..], None),
            (
                "b/bin",
                &["bin/.lyot-install.json"][..],
                Some("lyot update"),
            ),
            ("c/Scripts", &[listed][..], Some(PIP)),
            (
                "Python312/Scripts",
                &["site-packages/lyot-9.dist-info/METADATA"][..],
                Some(PIP),
            ),
            (
                "tools/lyot/Scripts",
                &["uv-receipt.toml", "pyvenv.cfg", listed][..],
                Some(UV),
            ),
            (
                "venvs/lyot/Scripts",
                &["pipx_metadata.json", "pyvenv.cfg", listed][..],
                Some(PIPX),
            ),
            (
                "cache/archive-v0/F4aVzEC-GXcr2YLn/Scripts",
                &["pyvenv.cfg", listed][..],
                Some(UVX),
            ),
            ("Cellar/lyot/9.9.9/bin", &[][..], Some(BREW)),
            ("Cellar/other/9.9.9/bin", &[][..], None),
            (
                "scoop/apps/lyot/current",
                &["current/install.json"][..],
                Some(SCOOP),
            ),
            ("work/apps/lyot/current", &[][..], None),
            (
                "archive-v0/x/bin",
                &["bin/.lyot-install.json"][..],
                Some("lyot update"),
            ),
        ] {
            assert_eq!(command(&place(dir, notes)), expected, "{dir}");
        }
        let cargo = place("cargo/bin", &[".crates.toml"]);
        let list = cargo.parent().unwrap().join(".crates.toml");
        for (source, expected) in [
            (
                "registry+https://github.com/rust-lang/crates.io-index",
                Some(CARGO),
            ),
            ("path+file:///home/zoe/lyot", None),
        ] {
            let entry = format!("[v1]\n\"lyot 9.9.9 ({source})\" = [\"lyot\"]\n");
            fs::write(&list, entry).unwrap();
            assert_eq!(command(&cargo), expected, "{source}");
        }
        let bin = place("home/.local/bin", &[]);
        for (name, note, expected) in [
            ("APPDATA", "uv/tools/lyot/uv-receipt.toml", UV),
            ("UV_TOOL_DIR", "lyot/uv-receipt.toml", UV),
            (
                "LOCALAPPDATA",
                "pipx/pipx/venvs/lyot/pipx_metadata.json",
                PIPX,
            ),
            ("USERPROFILE", "pipx/venvs/lyot/pipx_metadata.json", PIPX),
        ] {
            let kept = place(&format!("{name}/x"), &[note]);
            let var = |asked: &str| (asked == name).then(|| kept.parent().unwrap().to_owned());
            assert_eq!(copied(&bin, var), Some(expected), "{name}");
            assert_eq!(copied(kept.parent().unwrap(), var), None);
            assert_eq!(copied(&bin, |_| None), None);
        }
    }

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
