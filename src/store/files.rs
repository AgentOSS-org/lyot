use super::{Checked, Result};
use rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior, config::DbConfig};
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
// Whoever waits looks again each time, as the holder may have set it all up.
fn lock_setup<T>(
    dir: &Folder,
    deadline: Instant,
    mut ready: impl FnMut() -> Option<T>,
) -> Result<Option<T>> {
    let mut delay = Duration::from_millis(1);
    loop {
        if let Some(found) = ready() {
            return Ok(Some(found));
        }
        if dir
            .try_lock()
            .map_err(|_| "Use a local data directory supporting file locks.")?
        {
            return Ok(None);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("Storage setup is busy. Retry when the other process is ready.".into());
        }
        std::thread::sleep(delay.min(remaining));
        delay = (delay * 2).min(Duration::from_millis(32));
    }
}

/// Switches the file to WAL. SQLite does not wait here for somebody who is only looking whether
/// the database is ready, so this does.
fn use_wal(db: &Connection, deadline: Instant) -> Result<()> {
    let journal: rusqlite::Result<String> = loop {
        let answer = db.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0));
        let busy = answer.as_ref().is_err_and(|e| {
            matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
            )
        });
        if !busy || Instant::now() >= deadline {
            break answer;
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    if journal.checked()? != "wal" {
        return Err("Use a local disk supporting SQLite WAL.".into());
    }
    Ok(())
}

impl Caller {
    fn patience(self) -> Duration {
        match self {
            Self::Command => Duration::from_secs(5),
            Self::Hook => Duration::from_secs(2),
        }
    }
}

fn wait(before: i32) -> bool {
    wait_for(before, Caller::Command.patience())
}

fn wait_briefly(before: i32) -> bool {
    wait_for(before, Caller::Hook.patience())
}

/// Waits for another writer. SQLite's own limit adds up the pauses it asked for, and a Mac can
/// stretch each of them, so this one reads the clock.
fn wait_for(before: i32, limit: Duration) -> bool {
    thread_local!(static START: Cell<Instant> = Cell::new(Instant::now()));
    if before == 0 {
        START.set(Instant::now());
    }
    let left = limit.saturating_sub(START.get().elapsed());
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

/// Who opens the database, which decides how long it may take.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Caller {
    /// A command that somebody waits for.
    Command,
    /// A hook inside another program. It never waits long, and leaves tidying the log to the
    /// next command, because that waits for the disk.
    Hook,
}

/// Pages of log that a hook lets grow before it tidies up itself, 16 MiB in all.
const HOOK_LOG_PAGES: i64 = 4096;

pub(super) fn open(home: &Path, workspace: &str, caller: Caller) -> Result<Connection> {
    let home = &crate::os::real(home);
    let dir = Folder::open(home)?;
    let name = format!("{workspace}.sqlite3");
    let deadline = Instant::now() + caller.patience();
    if let Some(db) = lock_setup(&dir, deadline, || existing(&dir, home, &name, caller))? {
        return Ok(db);
    }
    dir.create(&name)?;
    check_files(&dir, &name)?;
    let mut db = connect(home, &name, caller)?;
    // Refuse unknown files before changing any durable setting.
    let version = check_version(&db)?;
    use_wal(&db, deadline)?;
    limit(&db)?;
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

/// A database that is already set up needs no lock, so one busy workspace cannot hold up the
/// others in the same folder. Anything out of the ordinary takes the careful way above, which
/// also has the words for it.
fn existing(dir: &Folder, home: &Path, name: &str, caller: Caller) -> Option<Connection> {
    check_files(dir, name).ok()?;
    let db = connect(home, name, caller).ok()?;
    let journal: String = db
        .query_row("PRAGMA journal_mode", [], |row| row.get(0))
        .ok()?;
    if journal != "wal" || check_version(&db).ok()? == 0 {
        return None;
    }
    limit(&db).ok()?;
    check_files(dir, name).ok()?;
    Some(db)
}

fn connect(home: &Path, name: &str, caller: Caller) -> Result<Connection> {
    let mut db = Connection::open_with_flags(
        home.join(name),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .checked()?;
    db.busy_handler(Some(match caller {
        Caller::Command => wait,
        Caller::Hook => wait_briefly,
    }))
    .checked()?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, true)
        .checked()?;
    // NORMAL still survives a crash of Lyot. A power cut can lose the last runs, never the
    // database. Rules that people save ask for more, see `Store::durable`.
    db.execute_batch(
        "PRAGMA trusted_schema=OFF; PRAGMA foreign_keys=ON; PRAGMA synchronous=NORMAL;
        PRAGMA temp_store=MEMORY; PRAGMA secure_delete=ON;",
    )
    .checked()?;
    if caller == Caller::Hook {
        db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
            .checked()?;
        db.pragma_update(None, "wal_autocheckpoint", HOOK_LOG_PAGES)
            .checked()?;
    }
    Ok(db)
}

fn limit(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_size_limit=8388608; PRAGMA max_page_count=131072;")
        .checked()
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
