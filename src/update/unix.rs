//! Only unpack the requested executables. Tar never chooses a destination on disk.
use super::{RECEIPT, digest, rank};
use serde_json::{Value, json};
use std::{
    fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::Path,
    process::{Command, Stdio},
};

fn unpack(file: &Path, stage: &Path, version: &str) -> Result<(), String> {
    let tar = |flags: &str| {
        let mut cmd = Command::new("tar");
        cmd.env_remove("TAR_OPTIONS")
            .env("LC_ALL", "C")
            .args([flags])
            .arg(file)
            .stdin(Stdio::null());
        cmd
    };
    let listing = |flags: &str| {
        tar(flags)
            .output()
            .ok()
            .filter(|r| r.status.success() && r.stderr.is_empty())
            .and_then(|r| String::from_utf8(r.stdout).ok())
            .ok_or("cannot read the archive")
    };
    let names = listing("-tzf")?;
    let details = listing("-tvzf")?;
    let legacy = rank(version) < rank("0.2.0");
    for (member, detail) in names.lines().zip(details.lines()) {
        let name = member.strip_prefix("./").unwrap_or(member);
        if !matches!(name, "lyot" | "lyot-server") || (name == "lyot-server" && !legacy) {
            continue;
        }
        if !detail.starts_with('-')
            || ![3, 6, 9]
                .iter()
                .any(|&at| detail.as_bytes().get(at) == Some(&b'x'))
        {
            return Err("invalid executable in release archive".into());
        }
        let path = stage.join(name);
        let dest =
            fs::File::create_new(&path).map_err(|_| "duplicate or unavailable executable")?;
        let status = tar("-xzOf")
            .arg(member)
            .stdout(dest)
            .stderr(Stdio::null())
            .status();
        if !status.is_ok_and(|s| s.success()) {
            return Err("cannot unpack the release".into());
        }
        fs::set_permissions(path, fs::Permissions::from_mode(0o755))
            .map_err(|_| "cannot prepare the new executable")?;
    }
    if legacy && !stage.join("lyot-server").is_file() {
        return Err("missing legacy server".into());
    }
    let answer = Command::new(stage.join("lyot"))
        .arg("--version")
        .stdin(Stdio::null())
        .output();
    if !answer.is_ok_and(|r| {
        r.status.success() && String::from_utf8_lossy(&r.stdout).trim() == format!("lyot {version}")
    }) {
        return Err(format!(
            "Lyot v{version} does not start on this computer. Nothing changed."
        ));
    }
    Ok(())
}

pub(super) fn install(dir: &Path, file: &Path, version: &str, pinned: bool) -> Result<(), String> {
    let lock = fs::File::open(dir).map_err(|_| "cannot open install folder")?;
    let meta = lock.metadata().map_err(|_| "cannot check install folder")?;
    if meta.uid() != rustix::process::geteuid().as_raw() || meta.mode() & 0o022 != 0 {
        return Err(
            "use a private install folder that you own, or run the signed installer again.".into(),
        );
    }
    let stage = tempfile::tempdir_in(dir).map_err(|_| "cannot stage the release beside Lyot")?;
    let next = stage.path();
    unpack(file, next, version)?;

    // Same flock as install.sh. Re-read ownership and hashes under the lock.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    loop {
        match lock.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(50))
            }
            Err(_) => return Err("another installation is in progress.".into()),
        }
    }
    let receipt = dir.join(RECEIPT);
    let bad = "refusing to replace an unmanaged or modified installation.";
    let owned: Value = serde_json::from_reader(lyot::os::open_plain(&receipt).map_err(|_| bad)?)
        .map_err(|_| bad)?;
    if !pinned
        && owned["version"]
            .as_str()
            .and_then(|s| s.strip_prefix('v'))
            .and_then(rank)
            > rank(version)
    {
        return Err("a newer version was installed while downloading. Nothing changed.".into());
    }
    let mut hashes = json!({});
    let mut old = json!({});
    let names = ["lyot", "lyot-server"];
    for name in names {
        let dest = dir.join(name);
        match dest.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                let sum = digest(&dest)?;
                if owned["hashes"][name] != sum && owned["replacing"][name] != sum {
                    return Err(bad.into());
                }
                old[name] = Value::String(sum);
                fs::hard_link(&dest, next.join(format!("old-{name}"))).map_err(|_| bad)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound && name == "lyot-server" => (),
            _ => return Err(bad.into()),
        }
        if next.join(name).is_file() {
            hashes[name] = Value::String(digest(&next.join(name))?);
        }
    }
    let failed = "cannot replace this installation.";
    fs::hard_link(&receipt, next.join("old-receipt")).map_err(|_| failed)?;
    let mut note = json!({"version":format!("v{version}"),"hashes":hashes});
    let save = |name: &str, data: &Value| -> io::Result<()> {
        use std::{io::Write, os::unix::fs::OpenOptionsExt};
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(next.join(name))?;
        f.write_all(data.to_string().as_bytes())?;
        f.sync_all()
    };
    save("final", &note).map_err(|_| failed)?;
    // An interrupted swap remains recoverable by the installer with either generation of files.
    note["replacing"] = old;
    save("first", &note).map_err(|_| failed)?;
    fs::rename(next.join("first"), &receipt).map_err(|_| failed)?;
    let swap = || -> io::Result<()> {
        for name in names {
            if next.join(name).is_file() {
                fs::rename(next.join(name), dir.join(name))?;
            } else if dir.join(name).exists() {
                fs::remove_file(dir.join(name))?;
            }
        }
        fs::rename(next.join("final"), &receipt)
    };
    if swap().is_err() {
        let undo = || -> io::Result<()> {
            for name in names {
                let backup = next.join(format!("old-{name}"));
                if backup.exists() {
                    fs::rename(backup, dir.join(name))?;
                } else if dir.join(name).exists() {
                    fs::remove_file(dir.join(name))?;
                }
            }
            fs::rename(next.join("old-receipt"), receipt)
        };
        if undo().is_err() {
            return Err(format!(
                "rollback needs attention. Previous files are in {}",
                stage.keep().display()
            ));
        }
        return Err(failed.into());
    }
    Ok(())
}
