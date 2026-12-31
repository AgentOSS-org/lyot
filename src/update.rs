//! `lyot update`. The only client command that contacts get.lyot.dev, and only when someone runs it.
//! Verify both signed manifests before inspecting the archive. No downloaded script is executed.
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
use serde::Serialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
#[cfg(unix)]
use unix::install;
#[cfg(windows)]
use windows::install;

const ALLOWED_SIGNERS_CONTENT: &str = r#"release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBMrdSYLBZWaQgO4WOl00abt04bTMEe2we2Z8uOQH/rYv/XVSTiK42z2TlhLn3ZYpcekBecAFqTJuVkOJ5JvOvLU=
release@agentoss.org namespaces="agentoss-release" ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAIbmlzdHAyNTYAAABBBPgbvJxlLB1rXyDaTJ2s2CBWQrOzMBv7tqCkdUP9Eo9whoEuFv6HIR+iTS2xruaj7oGCwD0fZz81Mxs/HSFnjiM="#;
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
const NOTES: &str = "https://lyot.dev/changelog";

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

fn digest(file: &Path) -> Result<String, String> {
    let mut hasher = Sha256::new();
    let mut input = fs::File::open(file).map_err(|_| "cannot open a file to check its digest")?;
    use std::{fmt::Write as _, io::Read};
    let mut buf = [0; 65536];
    loop {
        let n = input
            .read(&mut buf)
            .map_err(|_| "cannot check file digest")?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let mut hex = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(hex, "{byte:02x}");
    }
    Ok(hex)
}

fn archive() -> Result<String, String> {
    let target = match (env::consts::OS, env::consts::ARCH) {
        ("linux", arch @ ("x86_64" | "aarch64")) => format!("{arch}-unknown-linux-gnu.tar.gz"),
        ("macos", arch @ ("x86_64" | "aarch64")) => format!("{arch}-apple-darwin.tar.gz"),
        ("windows", "x86_64") => "x86_64-pc-windows-msvc.zip".into(),
        _ => return Err("no signed build for this platform".into()),
    };
    Ok(format!("lyot-{target}"))
}

fn fetch(work: &Path, files: &[(&str, u64)]) -> Result<(), String> {
    let mut curl = Command::new("curl");
    curl.args(["-q", "--fail-early"]);
    for (i, (name, limit)) in files.iter().enumerate() {
        if i != 0 {
            curl.arg("--next");
        }
        curl.args([
            "-fsS",
            "--proto",
            "=https",
            "--tlsv1.2",
            "--connect-timeout",
            "10",
            "--max-time",
            "1800",
            "--speed-time",
            "30",
            "--speed-limit",
            "100",
            "--max-filesize",
        ])
        .arg(limit.to_string())
        .arg("-o")
        .arg(work.join(name.rsplit('/').next().unwrap_or(name)))
        .arg(format!("https://get.lyot.dev/{name}"));
    }
    let result = curl
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if !result.is_ok_and(|s| s.success()) {
        return Err(format!(
            "cannot download {} from get.lyot.dev. Check your connection and curl.",
            files[0].0
        ));
    }
    for (name, limit) in files {
        if !work
            .join(name.rsplit('/').next().unwrap_or(name))
            .metadata()
            .is_ok_and(|m| m.len() <= *limit)
        {
            return Err("download size mismatch".into());
        }
    }
    Ok(())
}

fn verified(work: &Path, name: &str) -> Result<String, String> {
    let path = work.join(name);
    let data = fs::File::open(&path).map_err(|_| "cannot read the signed list")?;
    let status = Command::new("ssh-keygen")
        .args(["-Y", "verify", "-f"])
        .arg(work.join("signers"))
        .args(["-I", "release@agentoss.org", "-n", "agentoss-release", "-s"])
        .arg(work.join(format!("{name}.sig")))
        .stdin(data)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| "install OpenSSH ssh-keygen to verify releases.")?;
    if !status.success() {
        return Err(format!(
            "the signature on {name} is not valid. Nothing changed."
        ));
    }
    fs::read_to_string(path).map_err(|_| "cannot read the signed list".into())
}

const SMALL: u64 = 4 * 1024 * 1024;
fn index(work: &Path) -> Result<Value, String> {
    fs::write(work.join("signers"), format!("{ALLOWED_SIGNERS_CONTENT}\n"))
        .map_err(|_| "cannot prepare release keys")?;
    fetch(
        work,
        &[("releases.json", SMALL), ("releases.json.sig", SMALL)],
    )?;
    let index: Value = serde_json::from_str(&verified(work, "releases.json")?)
        .map_err(|_| "invalid release index")?;
    if index["schema"] != 1
        || index["slug"] != "lyot"
        || index["domain"] != "lyot.dev"
        || index["download_host"] != "get.lyot.dev"
    {
        return Err("wrong release index".into());
    }
    Ok(index)
}

fn artifact<'a>(index: &'a Value, version: &str, name: &str) -> Result<&'a Value, String> {
    let tag = format!("v{version}");
    let mut releases = index["releases"]
        .as_array()
        .ok_or("invalid releases")?
        .iter()
        .filter(|r| r["version"] == tag);
    let release = releases
        .next()
        .ok_or_else(|| format!("there is no Lyot {tag} in the release list."))?;
    if releases.next().is_some() {
        return Err("duplicate release".into());
    }
    let mut files = release["artifacts"]
        .as_array()
        .ok_or("invalid artifacts")?
        .iter()
        .filter(|f| f["name"] == name);
    let file = files.next().ok_or("archive not available on this system")?;
    if files.next().is_some() || file["path"] != format!("{tag}/{name}") {
        return Err("wrong archive path".into());
    }
    Ok(file)
}

fn download(work: &Path, version: &str, name: &str, file: &Value) -> Result<PathBuf, String> {
    let size = file["bytes"]
        .as_u64()
        .filter(|n| (1..=268435456).contains(n))
        .ok_or("wrong archive size")?;
    let sums = format!("v{version}/SHA256SUMS");
    fetch(
        work,
        &[
            (&sums, SMALL),
            (&format!("{sums}.sig"), SMALL),
            (&format!("v{version}/{name}"), size + SMALL),
        ],
    )?;
    let sums = verified(work, "SHA256SUMS")?;
    let mut hashes = sums.lines().filter_map(|line| {
        let (hash, path) = line.split_once(' ')?;
        (path.strip_prefix([' ', '*'])? == name).then_some(hash)
    });
    let expected = hashes.next().ok_or("no signed digest for this archive")?;
    if hashes.next().is_some() || file["sha256"] != expected {
        return Err("signed digests disagree".into());
    }
    let archive = work.join(name);
    if !archive.metadata().is_ok_and(|m| m.len() == size) || digest(&archive)? != expected {
        return Err("archive SHA-256 or size mismatch".into());
    }
    Ok(archive)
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

/// What updates a copy in this folder. A package manager keeps its own record of the files, so
/// look for one first.
fn command(dir: &Path) -> Option<&'static str> {
    if dir
        .components()
        .any(|part| part.as_os_str() == "node_modules")
    {
        return Some(NPM);
    }
    if dir == Path::new("/usr/bin") {
        return Some(if Path::new("/usr/bin/apt").exists() {
            "sudo apt install --only-upgrade lyot"
        } else if Path::new("/usr/bin/dnf").exists() {
            "sudo dnf upgrade lyot"
        } else if Path::new("/usr/bin/pacman").exists() {
            "sudo pacman -Syu lyot"
        } else {
            "your system package manager"
        });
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
    // cargo install and cargo binstall list what they installed. A copy built from a checkout
    // is listed too, but with its folder in place of the registry.
    if fs::read_to_string(home.join(".crates.toml")).is_ok_and(|list| {
        list.lines()
            .any(|line| line.starts_with("\"lyot ") && line.contains("(registry+"))
    }) {
        return Some(CARGO);
    }
    #[cfg(windows)]
    if let Some(cmd) = copied(dir, |name| env::var_os(name).map(PathBuf::from)) {
        return Some(cmd);
    }
    dir.join(RECEIPT).is_file().then_some("lyot update")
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

pub fn run(
    check: bool,
    requested: Option<&str>,
    force: bool,
    progress: bool,
) -> Result<Report, String> {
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
    let attempt = || -> Result<Report, String> {
        let work = tempfile::tempdir().map_err(|_| "cannot create a temporary folder")?;
        let index = index(work.path())?;
        let latest = requested.unwrap_or(index["latest"].as_str().ok_or("invalid release tag")?);
        let latest = latest.strip_prefix('v').unwrap_or(latest);
        if !latest
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b".-".contains(&b))
            || latest.ends_with('-')
        {
            return Err("invalid release tag".into());
        }
        let order = rank(latest).ok_or("invalid release tag")?;
        let newer = order > rank(HERE).ok_or("invalid local version")?;
        let name = archive()?;
        let file = artifact(&index, latest, &name)?;
        let mut report = Report {
            installed: HERE.into(),
            latest: latest.into(),
            available: newer,
            updated: false,
            command,
        };
        let explicit = requested.is_some() && latest != HERE;
        if check || !(newer || explicit || (force && latest == HERE)) {
            return Ok(report);
        }
        let dir = dir.as_deref().ok_or("cannot locate installed copy")?;
        if progress {
            let _ = writeln!(
                std::io::stderr().lock(),
                "What's new: {NOTES}\nDownloading Lyot {latest} from get.lyot.dev"
            );
        }
        let path = download(work.path(), latest, &name, file)?;
        install(dir, &path, latest, requested.is_some())?;
        report.installed.clone_from(&report.latest);
        report.available = false;
        report.updated = true;
        Ok(report)
    };
    attempt().map_err(|e| format!("Update failed: {e}"))
}

pub fn describe(r: &Report) -> String {
    let Report {
        installed, latest, ..
    } = r;
    if r.updated {
        format!(
            "Updated Lyot from {HERE} to {latest}. Your filters and history are unchanged.\n\
             What's new: {NOTES}"
        )
    } else if r.available {
        format!(
            "Lyot {latest} is available. You have {installed}.\n\
             What's new: {NOTES}\n\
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
    use super::{
        ALLOWED_SIGNERS_CONTENT, BREW, CARGO, PIP, PIPX, SCOOP, UV, UVX, command, copied, rank,
    };
    use std::{fs, path::Path};

    #[test]
    fn the_installers_and_updater_trust_the_same_keys() {
        let sh = include_str!("../install/install.sh");
        let keys = sh
            .split_once("ALLOWED_SIGNERS_CONTENT='")
            .unwrap()
            .1
            .split_once('\'')
            .unwrap()
            .0;
        assert_eq!(keys.as_bytes(), ALLOWED_SIGNERS_CONTENT.as_bytes());
        let ps = include_str!("../install/install.ps1").replace("\r\n", "\n");
        assert_eq!(
            ps.split_once("$AllowedSigners = @'\n")
                .unwrap()
                .1
                .split_once("\n'@")
                .unwrap()
                .0,
            keys
        );
    }

    #[test]
    fn system_copies_have_an_upgrade_hint() {
        assert_ne!(command(Path::new("/usr/bin")), Some("lyot update"));
        assert!(command(Path::new("/usr/bin")).is_some());
    }

    #[test]
    fn the_windows_installer_fits_in_a_variable() {
        let script = include_str!("../install/install.ps1");
        assert!(script.is_ascii() && script.len() < 32_000);
        let (_, body) = script.split_once("# BEGIN INSTALLER DOWNLOAD").unwrap();
        let (download, catch) = body.split_once("# END INSTALLER DOWNLOAD").unwrap();
        assert!(download.contains("Save-Archive $index $tag"));
        assert!(catch.trim_start().starts_with("} catch {"));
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
