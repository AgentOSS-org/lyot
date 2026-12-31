//! Workspace-local contracts. No paths, snapshots or fingerprints are
//! carried by a profile export, proposal or usage report.
use super::{Checked, Named, Result, Store, label, profiles};
use crate::engine::{Profile, contract::Shape};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const CONFLICT: &str =
    "Schema or profile conflict. Inspect schema show and profile show before retrying.";
const BROKEN: &str = "Invalid schema storage. Restore the workspace from a trusted backup.";
const MISSING: &str =
    "Schema not found. Learn from a trusted sample with lyot schema learn SOURCE.";

pub(super) fn ready(db: &Connection) -> Result<bool> {
    db.table_exists(None, c"schema_guards").checked()
}

pub(super) fn ensure(db: &Connection) -> Result<()> {
    if !ready(db)? {
        // Never reuse a deleted guard number. This prevents a stale editor
        // from matching a forgotten and subsequently re-created baseline.
        db.execute_batch(
            "CREATE TABLE schema_guards(
            id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL,
            profile_version INTEGER NOT NULL, created INTEGER NOT NULL,
            fingerprint TEXT NOT NULL, shape TEXT NOT NULL, note TEXT NOT NULL
        ) STRICT;
        CREATE INDEX guards_by_source ON schema_guards(source,id);",
        )
        .checked()?;
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
pub struct Stamp {
    pub profile: i64,
    pub guard: i64,
}

#[derive(Serialize, Deserialize)]
pub struct Guard {
    pub id: i64,
    pub profile_version: i64,
    pub created: i64,
    pub fingerprint: String,
    pub note: Value,
    pub shape: Shape,
}

pub struct Snapshot {
    pub profile: Option<Named>,
    pub guard: Option<Guard>,
}
impl std::fmt::Debug for Guard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Guard")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}
impl std::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Snapshot")
            .field("stamp", &self.stamp())
            .finish()
    }
}
impl Snapshot {
    pub fn stamp(&self) -> Stamp {
        Stamp {
            profile: self.profile.as_ref().map_or(0, |v| v.version),
            guard: self.guard.as_ref().map_or(0, |g| g.id),
        }
    }
}

fn load(db: &Connection, source: &str, id: Option<i64>) -> Result<Option<Guard>> {
    let mut stmt = db
        .prepare(
            "SELECT id, profile_version, created, fingerprint, shape, note
        FROM schema_guards WHERE source=?1 AND (?2 IS NULL OR id=?2) ORDER BY id DESC LIMIT 1",
        )
        .checked()?;
    let mut rows = stmt.query(params![source, id]).checked()?;
    let Some(r) = rows.next().checked()? else {
        return Ok(None);
    };
    let text: String = r.get(4).checked()?;
    let shape: Shape = serde_json::from_str(&text).map_err(|_| BROKEN)?;
    let fingerprint: String = r.get(3).checked()?;
    if fingerprint != shape.fingerprint().map_err(|_| BROKEN)? {
        return Err(BROKEN.into());
    }
    Ok(Some(Guard {
        id: r.get(0).checked()?,
        profile_version: r.get(1).checked()?,
        created: r.get(2).checked()?,
        fingerprint,
        shape,
        note: serde_json::from_str(&r.get::<_, String>(5).checked()?).map_err(|_| BROKEN)?,
    }))
}

pub(super) fn compare(db: &Connection, source: &str, stamp: Stamp) -> Result<()> {
    let current = db
        .query_row(
            "SELECT coalesce((SELECT max(version) FROM revisions WHERE source=?1),0),
        coalesce((SELECT max(id) FROM schema_guards WHERE source=?1),0)",
            [source],
            |r| {
                Ok(Stamp {
                    profile: r.get(0)?,
                    guard: r.get(1)?,
                })
            },
        )
        .checked()?;
    if stamp != current {
        return Err(CONFLICT.into());
    }
    Ok(())
}

fn append(
    db: &Connection,
    source: &str,
    expected: Stamp,
    shape: &Shape,
    profile: Option<&Profile>,
    mut note: Value,
) -> Result<Value> {
    compare(db, source, expected)?;
    if expected.profile <= 0 {
        return Err("Save a named profile before learning its schema.".into());
    }
    let version = expected
        .profile
        .checked_add(i64::from(profile.is_some()))
        .ok_or("Version limit reached.")?;
    let fingerprint = shape.fingerprint()?;
    note["previous_guard"] = json!(expected.guard);
    db.execute(
        "INSERT INTO schema_guards(source,profile_version,created,fingerprint,shape,note)
                VALUES(?1,?2,unixepoch(),?3,?4,?5)",
        params![
            source,
            version,
            fingerprint,
            shape.canonical()?,
            note.to_string()
        ],
    )
    .checked()?;
    let guard = db.last_insert_rowid();
    // A pre-guard client must not silently bypass this constraint. Upgrade
    // only on explicit enrollment, atomically with the first accepted guard.
    if expected.guard == 0 {
        db.pragma_update(None, "user_version", 2).checked()?;
    }
    if let Some(profile) = profile {
        let before = load(db, source, Some(expected.guard))?.ok_or(MISSING)?;
        note["guard"] = json!(guard);
        note["input_schema"] = json!({"before":before.fingerprint,"after":fingerprint});
        profiles::append(
            db,
            source,
            profile,
            expected.profile,
            Some(expected.profile),
            Some(note),
        )?;
    }
    db.execute(
        "DELETE FROM schema_guards WHERE source=?1 AND id IN (
        SELECT id FROM schema_guards WHERE source=?1 ORDER BY id DESC LIMIT -1 OFFSET 8)",
        [source],
    )
    .checked()?;
    Ok(json!({"source":source,"guard":guard,"profile_version":version,"fingerprint":fingerprint}))
}

impl Store {
    pub fn snapshot(&self, source: &str) -> Result<Snapshot> {
        label(source)?;
        let tx = self.db.unchecked_transaction().checked()?;
        let result = Snapshot {
            profile: profiles::current(&tx, source)?,
            guard: load(&tx, source, None)?,
        };
        tx.commit().checked()?;
        Ok(result)
    }

    pub fn guard_history(&self, source: &str) -> Result<Value> {
        label(source)?;
        let mut stmt = self
            .db
            .prepare(
                "SELECT id,profile_version,created,fingerprint,note FROM schema_guards
             WHERE source=?1 ORDER BY id DESC LIMIT 8",
            )
            .checked()?;
        let mut rows = stmt.query([source]).checked()?;
        let mut entries = vec![];
        while let Some(r) = rows.next().checked()? {
            let note: Value =
                serde_json::from_str(&r.get::<_, String>(4).checked()?).map_err(|_| BROKEN)?;
            entries.push(json!({"guard":r.get::<_,i64>(0).checked()?,"profile_version":r.get::<_,i64>(1).checked()?,
                "created":r.get::<_,i64>(2).checked()?,"fingerprint":r.get::<_,String>(3).checked()?,"note":note}));
        }
        Ok(json!(entries))
    }

    pub fn install_guard(
        &self,
        source: &str,
        stamp: Stamp,
        shape: &Shape,
        profile: Option<&Profile>,
        note: Value,
    ) -> Result<Value> {
        label(source)?;
        self.durable()?;
        self.write(|tx| append(tx, source, stamp, shape, profile, note))
    }
    pub fn restore_guard(
        &self,
        source: &str,
        stamp: Stamp,
        to: i64,
        mut note: Value,
    ) -> Result<Value> {
        label(source)?;
        self.durable()?;
        self.write(|tx| {
            compare(tx, source, stamp)?;
            if to >= stamp.guard {
                return Err("Choose an earlier guard from schema history.".into());
            }
            let target = load(tx, source, Some(to))?.ok_or(MISSING)?;
            let p = self
                .versions(source)?
                .into_iter()
                .find(|v| v.version == target.profile_version)
                .ok_or("Paired profile version not found. Check profile versions.")?;
            note["restored_guard"] = json!(to);
            append(tx, source, stamp, &target.shape, Some(&p.profile), note)
        })
    }

    pub fn forget_guards(&self, source: &str, expected: i64) -> Result<()> {
        label(source)?;
        self.durable()?;
        self.write(|tx| {
            if expected <= 0
                || tx
                    .execute(
                        "DELETE FROM schema_guards WHERE source=?1 AND
                (SELECT max(id) FROM schema_guards WHERE source=?1)=?2",
                        params![source, expected],
                    )
                    .checked()?
                    == 0
            {
                return Err(CONFLICT.into());
            }
            Ok(())
        })
    }
}
