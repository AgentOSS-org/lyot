//! Append versions with optimistic checks and a cursor into the undo stack.
//! Reverting writes a new version, so an old editor cannot accidentally match
//! the current version after someone else undid a change.
use super::{Checked, Named, Profile, Result, Store, label};
use crate::engine;
use rusqlite::{Connection, OptionalExtension, Row, params};
use serde_json::{Value, json};

// Only compare the profile schema. Never put raw input, output or argv in a diff.
pub(super) fn changes(before: &Profile, after: &Profile) -> Value {
    let old = json!(before);
    let new = json!(after);
    let mut diff = json!({});
    if let Some(fields) = new.as_object() {
        for (key, value) in fields.iter().filter(|(key, _)| *key != "where") {
            if old[key] != *value {
                diff[key] = json!({"before":old[key],"after":value});
            }
        }
    }
    // Profiles without conditions leave the key out, so show both sides here.
    if before.wheres != after.wheres {
        diff["where"] = json!({"before":before.wheres,"after":after.wheres});
    }
    diff
}

pub fn agent_note(agent: Option<&str>, reason: Option<&str>) -> Result<Option<Value>> {
    match (agent, reason) {
        (None, None) => Ok(None),
        (Some(name), Some(why))
            if !why.trim().is_empty()
                && why.len() <= 400
                && !why.chars().any(engine::unsafe_char) =>
        {
            label(name)?;
            Ok(Some(json!({"agent":name,"reason":why})))
        }
        _ => Err("Supply --agent and a one-line --reason of up to 400 bytes.".into()),
    }
}

const MAX_VERSIONS: i64 = 32;
const MAX_PROFILE_BYTES: usize = 16 * 1024;

fn named(row: &Row<'_>) -> rusqlite::Result<Named> {
    let text: String = row.get(2)?;
    let profile = serde_json::from_str(&text).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(2, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(Named {
        provenance: None,
        source: row.get(0)?,
        version: row.get(1)?,
        profile,
    })
}

pub(super) fn current(db: &Connection, source: &str) -> Result<Option<Named>> {
    db.query_row("SELECT source,version,profile FROM revisions WHERE source=?1 ORDER BY version DESC LIMIT 1",
        [source],named).optional().checked()
}

pub(super) fn append(
    db: &Connection,
    source: &str,
    p: &Profile,
    previous: i64,
    undo_to: Option<i64>,
    origin: Option<Value>,
) -> Result<Named> {
    engine::validate(p)?;
    let payload = serde_json::to_string(p).map_err(|_| "Could not encode profile.")?;
    if payload.len() > MAX_PROFILE_BYTES {
        return Err("Profile exceeds 16 KiB. Use a smaller selection.".into());
    }
    let version = previous
        .checked_add(1)
        .ok_or("Profile version limit reached.")?;
    db.execute(
        "INSERT INTO revisions(source,version,undo_to,profile) VALUES(?1,?2,?3,?4)",
        params![source, version, undo_to, payload],
    )
    .checked()?;
    db.execute(
        "DELETE FROM revisions WHERE source=?1 AND version<=?2",
        params![source, version - MAX_VERSIONS],
    )
    .checked()?;
    // This additive table also works with existing v1 workspaces. Pruning a
    // revision deletes its attribution in the same transaction.
    let provenance = if let Some(mut note) = origin {
        let old = if previous == 0 {
            Profile::default()
        } else {
            db.query_row(
                "SELECT source,version,profile FROM revisions WHERE source=?1 AND version=?2",
                params![source, previous],
                named,
            )
            .checked()?
            .profile
        };
        if note.get("created").is_none() {
            note["created"] = json!(
                db.query_row("SELECT unixepoch()", [], |r| r.get::<_, i64>(0))
                    .checked()?
            );
        }
        note["base"] = json!(previous);
        note["changes"] = changes(&old, p);
        db.execute_batch("CREATE TABLE IF NOT EXISTS revision_notes(
            source TEXT NOT NULL, version INTEGER NOT NULL, note TEXT NOT NULL,
            PRIMARY KEY(source,version), FOREIGN KEY(source,version) REFERENCES revisions(source,version) ON DELETE CASCADE
        ) STRICT;").checked()?;
        db.execute(
            "INSERT INTO revision_notes VALUES(?1,?2,?3)",
            params![source, version, note.to_string()],
        )
        .checked()?;
        Some(note)
    } else {
        None
    };
    Ok(Named {
        provenance,
        source: source.to_owned(),
        version,
        profile: p.clone(),
    })
}

impl Store {
    /// The source's current profile or None if no version has been saved.
    pub fn profile(&self, source: &str) -> Result<Option<Named>> {
        label(source)?;
        current(&self.db, source)
    }

    /// Current versions, sorted by source.
    #[cfg(test)]
    pub fn profiles(&self) -> Result<Vec<Named>> {
        self.profile_page("", 0, 100)
    }

    pub fn profile_page(&self, query: &str, offset: u32, limit: u32) -> Result<Vec<Named>> {
        if query.len() > 96 || query.chars().any(char::is_control) || !(1..=100).contains(&limit) {
            return Err("Use a search up to 96 bytes and between 1 and 100 results.".into());
        }
        self.db
            .prepare(
                "SELECT source,version,profile FROM revisions JOIN
            (SELECT source, MAX(version) AS version FROM revisions
             WHERE instr(lower(source),lower(?1))>0 GROUP BY source ORDER BY source LIMIT ?2 OFFSET ?3)
            USING(source,version) ORDER BY source",
            )
            .checked()?
            .query_map(params![query,limit,offset], named)
            .checked()?
            .collect::<rusqlite::Result<_>>()
            .checked()
    }

    /// Names of saved filters, for suggesting one.
    pub fn names(&self) -> Result<Vec<String>> {
        self.db
            .prepare("SELECT DISTINCT source FROM revisions ORDER BY source LIMIT 1000")
            .checked()?
            .query_map([], |row| row.get(0))
            .checked()?
            .collect::<rusqlite::Result<_>>()
            .checked()
    }

    /// Save unconditionally with None, create only with Some(0), or update
    /// only if the editor has observed the supplied version.
    pub fn save(&self, source: &str, p: &Profile, expected: Option<i64>) -> Result<Named> {
        self.save_with(source, p, expected, None)
    }

    pub fn save_with(
        &self,
        source: &str,
        p: &Profile,
        expected: Option<i64>,
        note: Option<Value>,
    ) -> Result<Named> {
        label(source)?;
        self.durable()?;
        self.write(|tx| {
            let previous = current(tx, source)?.map_or(0, |n| n.version);
            if expected.is_some_and(|v| v != previous) {
                return Err(
                    "Profile conflict. Reload the latest version and reapply your changes.".into(),
                );
            }
            append(tx, source, p, previous, Some(previous), note)
        })
    }

    /// Undo one logical edit. The predecessor of a first edit is the default.
    pub fn undo(&self, source: &str) -> Result<Named> {
        self.undo_with(source, None)
    }

    pub fn undo_with(&self, source: &str, note: Option<Value>) -> Result<Named> {
        label(source)?;
        self.durable()?;
        self.write(|tx| {
            let no_history = "Previous profile version not found. Select a version or reset.";
            let (latest, cursor): (i64, Option<i64>) = tx
                .query_row(
                    "SELECT version, undo_to FROM revisions
                 WHERE source=?1 ORDER BY version DESC LIMIT 1",
                    [source],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .checked()?
                .ok_or(no_history)?;
            let (p, target) = match cursor.ok_or(no_history)? {
                0 => (Profile::default(), None),
                v => tx
                    .query_row(
                        "SELECT source, version, profile, undo_to FROM revisions
                     WHERE source=?1 AND version=?2",
                        params![source, v],
                        |r| Ok((named(r)?.profile, r.get(3)?)),
                    )
                    .optional()
                    .checked()?
                    .ok_or(no_history)?,
            };
            append(tx, source, &p, latest, target, note)
        })
    }

    /// Reset restores the engine's defaults and keeps the prior profile undoable.
    pub fn reset(&self, source: &str) -> Result<Named> {
        self.save(source, &Profile::default(), None)
    }

    pub fn latest_changes(&self, source: &str) -> Result<Value> {
        let rows = self.recent(source, 2)?;
        let row = rows.first().ok_or("Profile not found.")?;
        let mut result = match &row.provenance {
            Some(note) => note.clone(),
            None => {
                let before = rows.get(1).map(|r| &r.profile);
                json!({"base":row.version-1,"agent":null,"changes":changes(before.unwrap_or(&Profile::default()),&row.profile)})
            }
        };
        result["version"] = json!(row.version);
        result["source"] = json!(source);
        Ok(result)
    }

    pub fn versions(&self, source: &str) -> Result<Vec<Named>> {
        self.recent(source, MAX_VERSIONS)
    }

    pub(super) fn recent(&self, source: &str, limit: i64) -> Result<Vec<Named>> {
        label(source)?;
        let exists:bool=self.db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='revision_notes')",[],|r|r.get(0)).checked()?;
        let sql = if exists {
            "SELECT source,version,profile,note FROM revisions LEFT JOIN revision_notes USING(source,version) WHERE source=?1 ORDER BY version DESC LIMIT ?2"
        } else {
            "SELECT source,version,profile,NULL FROM revisions WHERE source=?1 ORDER BY version DESC LIMIT ?2"
        };
        self.db
            .prepare(sql)
            .checked()?
            .query_map(params![source, limit], |r| {
                let mut n = named(r)?;
                if let Some(text) = r.get::<_, Option<String>>(3)? {
                    n.provenance = Some(serde_json::from_str(&text).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            3,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })?);
                }
                Ok(n)
            })
            .checked()?
            .collect::<rusqlite::Result<_>>()
            .checked()
    }
}
