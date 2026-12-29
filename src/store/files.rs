use super::{Checked, Result};
use rusqlite::{
    Connection, OpenFlags, TransactionBehavior,
    backup::{Backup, StepResult},
    config::DbConfig,
};
use std::{
    cell::Cell,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

#[cfg(unix)]
mod accounts;
#[cfg(unix)]
mod unix;
#[cfg(unix)]
use unix::{Folder, base};
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows::{Folder, base};

const BAD_HOME: &str = "Set HOME or LYOT_HOME to an absolute path without .. in it.";
const NO_ACCESS: &str = "Unable to open or create the Lyot data directory. Check that you own HOME or LYOT_HOME. Or add --stateless to run without saving.";

pub(super) fn home() -> Result<PathBuf> {
    if let Some(path) = crate::compat::local("HOME") {
        return Ok(path.into());
    }
    let data = base()?;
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
    // The Windows installer keeps the programs in lyot\\bin.
    let current = data.join(if cfg!(windows) { r"lyot\data" } else { "lyot" });
    let old = data.join("fieldkeep");
    Ok(if !exists(&current)? && exists(&old)? {
        old
    } else {
        current
    })
}

/// The private folder for what a service in the background keeps beside the
/// data. Without `make` it is only opened if it is there.
pub(super) fn run_folder(make: bool) -> Result<Option<PathBuf>> {
    let path = crate::os::real(&home()?.join("run")).into_owned();
    if !make
        && std::fs::symlink_metadata(&path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return Ok(None);
    }
    Folder::open(&path)?;
    Ok(Some(path))
}

// Another process can be halfway through removing a file. Wait a little longer
// each time, for less than 64 ms in total even when it never finishes.
fn pause(tries: &mut u32) -> bool {
    let again = *tries < 6;
    if again {
        std::thread::sleep(Duration::from_millis(1 << *tries));
        *tries += 1;
    }
    again
}

fn check_files(dir: &Folder, name: &str) -> Result<()> {
    dir.check(name, false)?;
    for suffix in ["-journal", "-wal", "-shm"] {
        dir.check(&format!("{name}{suffix}"), true)?;
    }
    Ok(())
}

// Concurrent first opens can race SQLite's transition to WAL, which can
// return SQLITE_BUSY without calling its busy handler. Serialize just the
// startup path on the pinned directory; dropping it releases the lock.
// The deadline bounds waits even when another local tool holds the lock.
fn lock_setup(dir: &Folder) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut delay = Duration::from_millis(1);
    while !dir
        .try_lock()
        .map_err(|_| "Use a local data directory supporting file locks.")?
    {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Storage setup is busy. Retry when the other process is ready.".into());
        }
        std::thread::sleep(delay.min(remaining));
        delay = (delay * 2).min(Duration::from_millis(32));
    }
    Ok(())
}

/// Waits up to five seconds for another writer. SQLite's own limit adds up the pauses it asked
/// for, and a Mac can stretch each of them, so this one reads the clock.
fn wait(before: i32) -> bool {
    const LIMIT: Duration = Duration::from_secs(5);
    thread_local!(static START: Cell<Instant> = Cell::new(Instant::now()));
    if before == 0 {
        START.set(Instant::now());
    }
    let left = LIMIT.saturating_sub(START.get().elapsed());
    let pause = [1, 2, 5, 10, 15, 20, 25, 25, 25, 50, 50];
    let pause = usize::try_from(before).ok().and_then(|n| pause.get(n));
    std::thread::sleep(left.min(Duration::from_millis(*pause.unwrap_or(&100))));
    !left.is_zero()
}

/// Whether this workspace has a database. Fails where `open` could not make
/// one, and makes nothing itself.
pub(super) fn probe(home: &Path, workspace: &str) -> Result<bool> {
    let home = &crate::os::real(home);
    Folder::probe(home)?;
    Ok(std::fs::symlink_metadata(home.join(format!("{workspace}.sqlite3"))).is_ok())
}

pub(super) fn open(home: &Path, workspace: &str) -> Result<Connection> {
    let home = &crate::os::real(home);
    let dir = Folder::open(home)?;
    lock_setup(&dir)?;
    let name = format!("{workspace}.sqlite3");
    dir.create(&name)?;
    check_files(&dir, &name)?;
    let mut db = Connection::open_with_flags(
        home.join(&name),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .checked()?;
    db.busy_handler(Some(wait)).checked()?;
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

/// Copies a database to a new private file beside it and returns the name of
/// that file. The caller holds the write lock, so nothing can change between
/// this copy and what the caller does next. An `@` cannot be in the name of a
/// workspace, so no workspace can open the copy.
pub(super) fn copy(home: &Path, workspace: &str, label: &str) -> Result<String> {
    const FAILED: &str =
        "Cannot save a copy of the team database before updating it. Nothing changed.";
    let home = &crate::os::real(home);
    let dir = Folder::open(home)?;
    let from = Connection::open_with_flags(
        home.join(format!("{workspace}.sqlite3")),
        OpenFlags::SQLITE_OPEN_READ_ONLY
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .checked()?;
    // The copy gets its own name once it is complete. Only a program that was
    // stopped here leaves an unfinished one behind.
    let part = format!("{workspace}@{label}.partial");
    let remove = || match std::fs::remove_file(home.join(&part)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(FAILED),
        _ => Ok(()),
    };
    remove()?;
    let write = || -> Result<String> {
        dir.create(&part)?;
        dir.check(&part, false)?;
        let mut to = Connection::open_with_flags(
            home.join(&part),
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_NO_MUTEX
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .checked()?;
        to.execute_batch("PRAGMA journal_mode=MEMORY; PRAGMA synchronous=FULL;")
            .checked()?;
        if Backup::new(&from, &mut to)
            .and_then(|b| b.step(-1))
            .checked()?
            != StepResult::Done
        {
            return Err(FAILED.into());
        }
        to.close().map_err(|_| FAILED)?;
        // An earlier copy stays. There is one if somebody went back to it.
        let mut name = format!("{workspace}@{label}.sqlite3");
        let mut number = 1;
        while std::fs::symlink_metadata(home.join(&name)).is_ok() {
            number += 1;
            name = format!("{workspace}@{label}-{number}.sqlite3");
        }
        std::fs::rename(home.join(&part), home.join(&name)).map_err(|_| FAILED)?;
        #[cfg(unix)]
        std::fs::File::open(home)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| FAILED)?;
        Ok(name)
    };
    let done = write();
    if done.is_err() {
        let _ = remove();
    }
    done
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
