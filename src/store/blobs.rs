//! Responses that a hook or `lyot wrap` kept. They skip the search index, because writing it takes
//! longer than everything else and every other agent on the computer waits for that lock.
//!
//! The rows go with their run: the foreign key follows a deleted run, and the trigger follows an
//! expired one. Both are in the database, so an older Lyot that opens it keeps the promise too.
use super::{Checked, Result};
use rusqlite::{Connection, OptionalExtension, params};

/// The most that one of these keeps. Ordinary history stops at 2 MiB, but the largest results are
/// the ones an agent needs a card for.
pub const KEPT_IN_HOOK: usize = 8 * 1024 * 1024;

pub(super) fn ready(db: &Connection) -> Result<bool> {
    db.table_exists(None, c"hook_payload").checked()
}

pub(super) fn ensure(db: &Connection) -> Result<()> {
    if ready(db)? {
        return Ok(());
    }
    db.execute_batch(
        "CREATE TABLE hook_payload(
          seq INTEGER PRIMARY KEY REFERENCES events(seq) ON DELETE CASCADE,
          input TEXT NOT NULL, output TEXT NOT NULL, profile TEXT NOT NULL) STRICT;
        CREATE TRIGGER forget_hook_payload AFTER UPDATE OF expires ON events
        WHEN NEW.expires IS NULL
        BEGIN
          DELETE FROM hook_payload WHERE seq=OLD.seq;
        END;",
    )
    .checked()
}

pub(super) fn insert(
    db: &Connection,
    seq: i64,
    input: &str,
    output: &str,
    profile: &str,
) -> Result<()> {
    db.prepare_cached("INSERT INTO hook_payload(seq,input,output,profile) VALUES(?1,?2,?3,?4)")
        .checked()?
        .execute(params![seq, input, output, profile])
        .checked()?;
    Ok(())
}

/// The input, the view and the filter of a run.
pub(super) fn read(db: &Connection, id: &str) -> Result<Option<(String, String, String)>> {
    db.query_row(
        "SELECT input,output,profile FROM hook_payload JOIN events USING(seq) WHERE id=?1",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .checked()
}
