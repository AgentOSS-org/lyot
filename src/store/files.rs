use super::{Checked, Result, accounts};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, config::DbConfig};
use rustix::{
    fd::OwnedFd,
    fs::{self, AtFlags, FileType, Mode, OFlags},
    io::Errno,
    process::geteuid,
};
use std::{
    env,
    path::{Component, Path, PathBuf},
    time::Duration,
};

const BAD_HOME: &str = "Set HOME or LYOT_HOME to an absolute path without .. in it.";
const NO_ACCESS: &str =
    "Unable to open or create the Lyot data directory. Check that you own HOME or LYOT_HOME.";
const HIDDEN: &str = "Lyot can't confirm who owns the path to its saved data, which is common inside a sandbox. Add --stateless to filter without saved data.";
const LINKED: &str = "The path to the Lyot data directory includes a symlink or a file. Set LYOT_HOME to a real directory path, such as \"$(realpath ~)/.local/share/lyot\".";
const NOT_PRIVATE: &str = "Other accounts can open the Lyot data directory. Run chmod 700 ~/.local/share/lyot, or chmod 700 \"$LYOT_HOME\" if you set it.";
const BAD_FILE: &str =
    "Use a private, owner-only workspace database (0600) and regular, unlinked SQLite sidecars.";
const DIRECTORY: OFlags = OFlags::DIRECTORY
    .union(OFlags::CLOEXEC)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::RDONLY);

pub(super) fn home() -> Result<PathBuf> {
    if let Some(path) = crate::compat::local("HOME") {
        return Ok(path.into());
    }
    let data = match env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()) {
        Some(path) => PathBuf::from(path),
        None => PathBuf::from(
            env::var_os("HOME")
                .filter(|p| !p.is_empty())
                .ok_or(BAD_HOME)?,
        )
        .join(".local/share"),
    };
    if !data.is_absolute() {
        return Err(BAD_HOME.into());
    }
    // Prefer the new directory even if it is empty. A broken symlink or a
    // denied lookup must fail validation rather than select a different store.
    let exists = |path: &Path| match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(NO_ACCESS),
    };
    let current = data.join("lyot");
    let old = data.join("fieldkeep");
    Ok(if !exists(&current)? && exists(&old)? {
        old
    } else {
        current
    })
}

// Linux reports owners that a user namespace does not map as 65534.
fn foreign(owner: u32) -> &'static str {
    if owner == 65534 { HIDDEN } else { NO_ACCESS }
}

// Pin each ancestor while walking. Refuse ancestors other accounts can write.
// The sticky exception permits a private child of /tmp but never /tmp as the
// home. The home itself needs mode 0700 even when its group is private.
fn private_dir(path: &Path) -> Result<OwnedFd> {
    if !path.is_absolute()
        || path.file_name().is_none()
        || path.components().any(|c| matches!(c, Component::ParentDir))
    {
        return Err(BAD_HOME.into());
    }
    let uid = geteuid().as_raw();
    let mut dir = fs::open("/", DIRECTORY, Mode::empty()).map_err(|_| NO_ACCESS)?;
    let mut walked = PathBuf::from("/");
    for item in path.components().skip(1) {
        let Component::Normal(name) = item else {
            return Err(BAD_HOME.into());
        };
        let open = || fs::openat(&dir, name, DIRECTORY, Mode::empty());
        let next = match open() {
            Ok(child) => child,
            Err(Errno::NOENT) => {
                match fs::mkdirat(&dir, name, Mode::RWXU) {
                    Ok(()) | Err(Errno::EXIST) => (),
                    Err(_) => return Err(NO_ACCESS.into()),
                }
                open().map_err(|_| NO_ACCESS)?
            }
            Err(Errno::LOOP | Errno::NOTDIR) => return Err(LINKED.into()),
            Err(_) => return Err(NO_ACCESS.into()),
        };
        walked.push(name);
        let meta = fs::fstat(&next).map_err(|_| NO_ACCESS)?;
        if meta.st_uid != uid && meta.st_uid != 0 {
            return Err(foreign(meta.st_uid).into());
        }
        if accounts::shared(&next, &meta) {
            return Err(if walked == path {
                NOT_PRIVATE.into()
            } else {
                shared_parents(path, &walked)
            });
        }
        dir = next;
    }
    let meta = fs::fstat(&dir).map_err(|_| NO_ACCESS)?;
    if meta.st_uid != uid {
        return Err(NO_ACCESS.into());
    }
    if meta.st_mode & 0o777 != 0o700 {
        return Err(NOT_PRIVATE.into());
    }
    Ok(dir)
}

// List every shared parent at once, so one command fixes them all. Name them
// relative to ~ only. Other paths stay out of the message.
fn shared_parents(path: &Path, first: &Path) -> String {
    let home = env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    let shared = |dir: &&Path| {
        fs::open(*dir, DIRECTORY, Mode::empty())
            .and_then(|dir| Ok(accounts::shared(&dir, &fs::fstat(&dir)?)))
            .unwrap_or(false)
    };
    let mut dirs: Vec<_> = path
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(first))
        .filter(shared)
        .map(
            |dir| match dir.strip_prefix(&home).ok().and_then(Path::to_str) {
                Some("") => Some("~".to_owned()),
                Some(rest)
                    if rest
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"/._-".contains(&b)) =>
                {
                    Some(format!("~/{rest}"))
                }
                _ => None,
            },
        )
        .collect::<Option<_>>()
        .unwrap_or_default();
    dirs.reverse();
    let target = if dirs.is_empty() {
        "each shared parent of LYOT_HOME".into()
    } else {
        dirs.join(" ")
    };
    format!(
        "Other accounts can write to a parent of the Lyot data directory. Run chmod go-w {target} and try again."
    )
}

fn check_files(dir: &OwnedFd, name: &str) -> Result<()> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let file = format!("{name}{suffix}");
        check_file(!suffix.is_empty(), || {
            fs::statat(dir, file.as_str(), AtFlags::SYMLINK_NOFOLLOW)
        })?;
    }
    Ok(())
}

fn check_file(
    sidecar: bool,
    mut lookup: impl FnMut() -> rustix::io::Result<fs::Stat>,
) -> Result<()> {
    // Keep the total requested sleep below 64 ms even on an unstable path.
    let mut delays = [1, 2, 4, 8, 16, 32].into_iter();
    loop {
        let meta = match lookup() {
            Ok(meta) => meta,
            Err(Errno::NOENT) if sidecar => return Ok(()),
            _ => return Err(BAD_FILE.into()),
        };
        if FileType::from_raw_mode(meta.st_mode) != FileType::RegularFile
            || meta.st_uid != geteuid().as_raw()
            || meta.st_mode & 0o7777 != 0o600
        {
            return Err(BAD_FILE.into());
        }
        match meta.st_nlink {
            1 => return Ok(()),
            // The last SQLite connection may unlink a sidecar during statat.
            // Consecutive lookups can see the same unlinked inode until the
            // directory update finishes. Always validate the fresh lookup.
            0 if sidecar => {
                let delay = delays.next().ok_or(BAD_FILE)?;
                std::thread::sleep(Duration::from_millis(delay));
            }
            _ => return Err(BAD_FILE.into()),
        }
    }
}

// Concurrent first opens can race SQLite's transition to WAL, which can
// return SQLITE_BUSY without calling its busy handler. Serialize just the
// startup path on the pinned directory; dropping the fd releases the lock.
// The deadline bounds waits even when another local tool holds the lock.
fn lock_setup(dir: &OwnedFd) -> Result<()> {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let mut delay = Duration::from_millis(1);
    loop {
        match fs::flock(dir, fs::FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => return Ok(()),
            Err(Errno::WOULDBLOCK) => {
                let remaining = deadline.saturating_duration_since(std::time::Instant::now());
                if remaining.is_zero() {
                    return Err(
                        "Storage setup is busy. Retry when the other process is ready.".into(),
                    );
                }
                std::thread::sleep(delay.min(remaining));
                delay = (delay * 2).min(Duration::from_millis(32));
            }
            Err(_) => return Err("Use a local data directory supporting file locks.".into()),
        }
    }
}

pub(super) fn open(home: &Path, workspace: &str) -> Result<Connection> {
    let dir = private_dir(home)?;
    lock_setup(&dir)?;
    let name = format!("{workspace}.sqlite3");
    // Opening and closing an existing DB outside SQLite can accidentally
    // release another connection's POSIX locks. Only precreate with O_EXCL.
    match fs::openat(
        &dir,
        name.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC | OFlags::NOFOLLOW,
        Mode::RUSR | Mode::WUSR,
    ) {
        Ok(f) => {
            drop(f);
            fs::fsync(&dir).map_err(|_| BAD_FILE)?;
        }
        Err(Errno::EXIST) => (),
        Err(_) => return Err(BAD_FILE.into()),
    }
    check_files(&dir, &name)?;
    let mut db = Connection::open_with_flags(
        home.join(&name),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .checked()?;
    db.busy_timeout(Duration::from_secs(5)).checked()?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .checked()?;
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=FULL;
        PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON;",
    )
    .checked()?;
    // Refuse unknown files before changing any durable setting.
    let version = check_version(&db)?;
    let journal: String = db
        .query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0))
        .checked()?;
    if journal != "wal" {
        return Err("Use a local disk supporting SQLite WAL.".into());
    }
    db.execute_batch("PRAGMA journal_size_limit=8388608; PRAGMA max_page_count=131072;")
        .checked()?;
    if version == 0 {
        let tx = db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .checked()?;
        if check_version(&tx)? == 0 {
            tx.execute_batch(include_str!("schema.sql")).checked()?;
        }
        tx.commit().checked()?;
    }
    check_files(&dir, &name)?;
    Ok(db)
}

fn check_version(db: &Connection) -> Result<i64> {
    let (version, app, objects): (i64, i64, i64) = db
        .query_row(
            "SELECT user_version, application_id, EXISTS (SELECT 1 FROM sqlite_schema)
         FROM pragma_user_version, pragma_application_id",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .checked()?;
    match (version, app, objects) {
        (1, 1179332657, 1) | (0, 0, 0) => Ok(version),
        (2, 1179332657, 1) if db.table_exists(None, c"schema_guards").checked()? => Ok(version),
        _ => Err("Unknown workspace database. Check the schema and Lyot version.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    #[test]
    fn hidden_owner_suggests_stateless() {
        assert!(foreign(65534).contains("--stateless"));
        assert!(!foreign(1001).contains("--stateless"));
    }

    #[test]
    fn disappearing_sidecar_requires_a_fresh_safe_lookup() {
        // An open, unlinked file has the exact metadata observed when statat
        // races the last SQLite handle removing its WAL or shared memory.
        let gone = tempfile::tempfile().unwrap();
        gone.set_permissions(Permissions::from_mode(0o600)).unwrap();
        let stale = || fs::fstat(&gone);
        assert_eq!(stale().unwrap().st_nlink, 0);
        let check = |sidecar, next| {
            let mut results = [stale(), stale(), next].into_iter();
            check_file(sidecar, || results.next().expect("unexpected extra lookup"))
        };
        let safe = tempfile::NamedTempFile::new().unwrap();
        safe.as_file()
            .set_permissions(Permissions::from_mode(0o600))
            .unwrap();
        let live = || fs::fstat(safe.as_file());
        assert!(check(true, Err(Errno::NOENT)).is_ok());
        assert!(check(true, live()).is_ok());
        assert!(check(false, live()).is_err());
        let mut probes = 0;
        assert!(
            check_file(true, || {
                probes += 1;
                assert!(probes <= 7);
                stale()
            })
            .is_err()
        );
        assert_eq!(probes, 7);
        assert!(check(true, Err(Errno::ACCESS)).is_err());
        let mut wrong_owner = live().unwrap();
        wrong_owner.st_uid ^= 1;
        assert!(check(true, Ok(wrong_owner)).is_err());
        let mut public = live().unwrap();
        public.st_mode |= 0o044;
        assert!(check(true, Ok(public)).is_err());
        let mut linked = live().unwrap();
        linked.st_nlink = 2;
        assert!(check(true, Ok(linked)).is_err());
        let dir = tempfile::tempdir().unwrap();
        let link = dir.path().join("sidecar");
        std::os::unix::fs::symlink(safe.path(), &link).unwrap();
        assert!(check(true, fs::lstat(link)).is_err());
    }
}
