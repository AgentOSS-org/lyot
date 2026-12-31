//! One local SQLite file per workspace. Every history operation first expires
//! payloads in the same transaction as its read, write or search.
use crate::engine::{Output, Profile};
use rusqlite::{Connection, ErrorCode, Transaction, TransactionBehavior};
use serde::Serialize;
use std::{
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

mod blobs;
pub use blobs::KEPT_IN_HOOK;
mod files;
mod guards;
pub use guards::{Guard, Snapshot, Stamp};
mod history;
pub use history::run_id;
mod profiles;
pub use profiles::agent_note;
mod recap;
pub use recap::{FormatTally, Recap, Tally};
#[cfg(test)]
mod tests;
mod trend;
mod usage;

type Result<T> = std::result::Result<T, String>;

/// Do not relay a driver diagnostic. SQLite errors can include values and paths.
trait Checked<T> {
    fn checked(self) -> Result<T>;
}
impl<T> Checked<T> for rusqlite::Result<T> {
    fn checked(self) -> Result<T> {
        self.map_err(|e| {
            let reason = match e.sqlite_error_code() {
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                    "Storage is busy. Retry after the other write finishes."
                }
                Some(ErrorCode::DiskFull | ErrorCode::TooBig) => {
                    "Storage is full. Free disk space or reduce history and retry."
                }
                Some(ErrorCode::NotADatabase | ErrorCode::DatabaseCorrupt) => {
                    "Invalid workspace database. Stop Lyot and recover from a trusted backup."
                }
                Some(ErrorCode::ReadOnly | ErrorCode::CannotOpen | ErrorCode::PermissionDenied) => {
                    "Cannot open local storage. Check its directory and permissions."
                }
                _ => "Local storage failed. Check available space and the workspace database.",
            };
            reason.to_owned()
        })
    }
}

fn label(value: &str) -> Result<()> {
    if value.len() > 96
        || !value
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphanumeric)
        || !value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        return Err("Use 1 to 96 ASCII letters, digits, dots, hyphens or underscores, starting with a letter or digit.".into());
    }
    Ok(())
}

#[derive(Clone, Debug, Serialize)]
pub struct Entry {
    pub id: String,
    pub source: String,
    pub created: i64,
    pub format: String,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub cached: bool,
    pub reads: usize,
}

#[derive(Clone, Serialize)]
pub struct Saved {
    pub entry: Entry,
    pub input: String,
    pub output: Output,
    pub profile: Profile,
}
impl Saved {
    /// The cached payload includes the parser that produced its output.
    /// Older payloads fall back to the parser in the profile or detection.
    pub fn parser(&self) -> crate::engine::InputFormat {
        if self.profile.input_format == crate::engine::InputFormat::YamlStream
            && self.output.input_format == "YAML"
        {
            return self.profile.input_format;
        }
        crate::engine::InputFormat::from_label(self.output.input_format)
            .filter(|f| *f != crate::engine::InputFormat::Auto)
            .unwrap_or(self.profile.input_format)
    }
}

impl std::fmt::Debug for Saved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Saved")
            .field("entry", &self.entry)
            .finish_non_exhaustive()
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct Named {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provenance: Option<serde_json::Value>,
    pub source: String,
    pub profile: Profile,
    pub version: i64,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Settings {
    pub retention_hours: u32,
    pub max_entries: usize,
}

/// Successful, explicit field retrievals from currently retained payloads.
#[derive(Clone, Debug, Serialize)]
pub struct Recommendation {
    pub source: String,
    pub path: String,
    pub reads: usize,
}

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Stats {
    pub runs: usize,
    pub input_tokens: usize,
    pub output_tokens: usize,
    pub cached: usize,
}

pub struct Store {
    db: Connection,
    #[cfg(test)]
    clock: Option<i64>,
}

impl std::fmt::Debug for Store {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Store").finish_non_exhaustive()
    }
}

impl Store {
    /// Only open this workspace's database. An invalid name never touches disk.
    pub fn open(workspace: &str) -> Result<Self> {
        Self::open_at(&files::home()?, workspace)
    }

    /// The same for a hook, which another program waits for. It gives up sooner on a busy
    /// workspace and leaves the slow tidying of the log to the next command.
    pub fn open_in_hook(workspace: &str) -> Result<Self> {
        Self::open_as(&files::home()?, workspace, files::Caller::Hook)
    }

    /// Whether a view of this source would run on its options alone: its data
    /// can be opened, and holds neither a filter nor a guard for it. A
    /// workspace that does not exist yet is not made.
    pub fn untouched(workspace: &str, source: &str) -> bool {
        let found = files::home().and_then(|home| files::probe(&home, workspace));
        match found {
            Ok(true) => Self::open(workspace)
                .and_then(|db| db.snapshot(source))
                .is_ok_and(|s| s.profile.is_none() && s.guard.is_none()),
            Ok(false) => true,
            Err(_) => false,
        }
    }

    fn open_at(home: &Path, workspace: &str) -> Result<Self> {
        Self::open_as(home, workspace, files::Caller::Command)
    }

    fn open_as(home: &Path, workspace: &str, caller: files::Caller) -> Result<Self> {
        label(workspace)?;
        let db = files::open(home, workspace, caller)?;
        let store = Self {
            db,
            #[cfg(test)]
            clock: None,
        };
        // A command that only reads must not wait for a writer. Take the write
        // lock only when a table is missing or something has expired.
        if !store.settled()? {
            store.history(|tx, now| {
                usage::ensure(tx)?;
                trend::ensure(tx, now)?;
                guards::ensure(tx)?;
                blobs::ensure(tx)
            })?;
        }
        Ok(store)
    }

    /// Whether opening has nothing to create and nothing to sweep, read from one snapshot.
    fn settled(&self) -> Result<bool> {
        let now = self.now()?;
        let tx = self.db.unchecked_transaction().checked()?;
        let settled = usage::ready(&tx)?
            && guards::ready(&tx)?
            && blobs::ready(&tx)?
            && trend::ready(&tx, now)?
            && !history::expired(&tx, now)?;
        tx.commit().checked()?;
        Ok(settled)
    }

    fn now(&self) -> Result<i64> {
        #[cfg(test)]
        if let Some(seconds) = self.clock {
            return Ok(seconds);
        }
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .ok_or_else(|| "Check the system clock before opening history.".into())
    }

    /// Wait for the disk from here on. A rule that somebody saved must survive a power cut,
    /// unlike a run, which can only be a counter or a copy of what a command printed.
    fn durable(&self) -> Result<()> {
        self.db.pragma_update(None, "synchronous", "FULL").checked()
    }

    // The transaction is a stack-local guard. The public methods never expose
    // a transaction or let callers reenter this connection.
    fn write<T>(&self, f: impl FnOnce(&Transaction<'_>) -> Result<T>) -> Result<T> {
        let tx = Transaction::new_unchecked(&self.db, TransactionBehavior::Immediate).checked()?;
        let result = f(&tx)?;
        tx.commit().checked()?;
        Ok(result)
    }
}

/// Read an existing SQLite snapshot without locks, journals or sidecar creation.
pub fn readonly_snapshot(path: &Path) -> Result<Connection> {
    open_readonly(path, "immutable=1")
}

/// SQLite URI punctuation is data in the supplied path, never additional options.
fn open_readonly(path: &Path, option: &str) -> Result<Connection> {
    use rusqlite::{OpenFlags as F, config::DbConfig};
    let path = path.to_str().ok_or("Invalid snapshot path.")?;
    let path = if cfg!(windows) {
        crate::os::usual(path)
    } else {
        path.to_owned()
    };
    let escaped = path
        .replace('%', "%25")
        .replace('?', "%3f")
        .replace('#', "%23");
    #[cfg(windows)]
    let escaped = format!("/{}", escaped.replace('\\', "/"));
    let db = Connection::open_with_flags(
        format!("file:{escaped}?{option}"),
        F::SQLITE_OPEN_READ_ONLY | F::SQLITE_OPEN_URI | F::SQLITE_OPEN_NOFOLLOW,
    )
    .checked()?;
    db.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)
        .checked()?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; PRAGMA query_only=ON;")
        .checked()?;
    Ok(db)
}

impl Store {
    /// Check for a legacy command-name collision without opening a writable
    /// workspace, migrating a schema, expiring records or creating sidecars.
    pub fn has_profile_readonly(workspace: &str, name: &str) -> Result<bool> {
        let Some(db) = Self::peek(workspace)? else {
            return Ok(false);
        };
        db.query_row(
            "SELECT EXISTS(SELECT 1 FROM revisions WHERE source=?1)",
            [name],
            |r| r.get(0),
        )
        .checked()
    }

    /// Setup must distinguish a new workspace from an inaccessible or corrupt one, without creating it.
    pub fn workspace_runs(workspace: &str) -> Result<Option<usize>> {
        let Some(db) = Self::peek(workspace)? else {
            return Ok(None);
        };
        db.query_row("SELECT COUNT(*) FROM events", [], |r| r.get::<_, i64>(0))
            .checked()?
            .try_into()
            .map(Some)
            .map_err(|_| "Invalid workspace count.".into())
    }

    fn peek(workspace: &str) -> Result<Option<Connection>> {
        label(workspace)?;
        let home = files::home()?;
        if !files::probe(&home, workspace)? {
            return Ok(None);
        }
        // A hook can leave committed revisions in the WAL. Use a real
        // read-only connection in that case, without the Store startup
        // migrations or expiration sweep, and leave its index alone. When no
        // log exists, the immutable reader also avoids creating SQLite's WAL
        // and shared-memory files.
        let home = crate::os::real(&home);
        let path = home.join(format!("{workspace}.sqlite3"));
        let sidecar = |suffix: &str| match home
            .join(format!("{workspace}.sqlite3-{suffix}"))
            .symlink_metadata()
        {
            Ok(meta) if meta.is_file() => Ok(Some(meta.len())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            _ => Err("Cannot check the workspace sidecars. Check permissions and links."),
        };
        let db = if sidecar("wal")?.is_some_and(|len| len > 0) {
            if sidecar("shm")?.is_none() {
                return Err("Workspace needs recovery. Run lyot profile list first.".into());
            }
            open_readonly(&path, "readonly_shm=1")?
        } else {
            readonly_snapshot(&path)?
        };
        Ok(Some(db))
    }
}
