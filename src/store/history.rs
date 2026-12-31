use super::{
    Checked, Entry, KEPT_IN_HOOK, Output, Profile, Recommendation, Result, Saved, Settings, Stats,
    Store, blobs, label,
};
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

// These limits bound cached plaintext, independent of the metadata count.
// SQLite also uses pages for its search index, revisions and journal.
const KEPT_INPUT: usize = 2 * 1024 * 1024;
const MAX_ITEM: usize = 16 * 1024 * 1024;
const MAX_CACHE: i64 = 64 * 1024 * 1024;
const MAX_HOURS: u32 = 720;
const MAX_ENTRIES: usize = 10_000;
const MISSING: &str = "History entry not found. Check the workspace and history ID.";
const NO_CACHE: &str =
    "Response not cached or expired. Use a saved input or opt into caching for future runs.";

fn number(row: &Row<'_>, field: impl rusqlite::RowIndex) -> rusqlite::Result<usize> {
    let idx = field.idx(row.as_ref())?;
    let value: i64 = row.get(idx)?;
    usize::try_from(value).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(idx, value))
}

fn sql_int(n: usize) -> Result<i64> {
    i64::try_from(n).map_err(|_| "Stored count exceeds the supported range.".to_owned())
}

fn entry(row: &Row<'_>) -> rusqlite::Result<Entry> {
    Ok(Entry {
        id: row.get("id")?,
        source: row.get("source")?,
        created: row.get("created")?,
        format: row.get("format")?,
        input_tokens: number(row, "input_tokens")?,
        output_tokens: number(row, "output_tokens")?,
        cached: row.get::<_, Option<i64>>("expires")?.is_some(),
        reads: number(row, "reads")?,
    })
}

fn settings(db: &Connection) -> Result<Settings> {
    db.query_row(
        "SELECT retention_hours,max_entries FROM settings WHERE id=1",
        [],
        |r| {
            Ok(Settings {
                retention_hours: r.get(0)?,
                max_entries: number(r, 1)?,
            })
        },
    )
    .checked()
}

/// Whether `expire` would remove anything.
pub(super) fn expired(db: &Connection, now: i64) -> Result<bool> {
    db.query_row(
        "SELECT EXISTS(SELECT 1 FROM events WHERE expires<=?1)",
        [now],
        |r| r.get(0),
    )
    .checked()
}

fn expire(db: &Connection, now: i64) -> Result<()> {
    db.execute(
        "DELETE FROM payload WHERE rowid IN (SELECT seq FROM events WHERE expires<=?1)",
        [now],
    )
    .checked()?;
    db.execute(
        "UPDATE events SET expires=NULL,bytes=0 WHERE expires<=?1",
        [now],
    )
    .checked()?;
    Ok(())
}

fn trim(db: &Connection, limit: usize) -> Result<()> {
    let cutoff: Option<i64> = db
        .query_row(
            "SELECT seq FROM events ORDER BY seq DESC LIMIT 1 OFFSET ?1",
            [sql_int(limit)?],
            |row| row.get(0),
        )
        .optional()
        .checked()?;
    if let Some(seq) = cutoff {
        db.execute("DELETE FROM payload WHERE rowid IN (SELECT seq FROM events WHERE seq<=?1 AND expires IS NOT NULL)",[seq]).checked()?;
        db.execute("DELETE FROM events WHERE seq<=?1", [seq])
            .checked()?;
    }
    Ok(())
}

fn deadline(created: i64, hours: u32) -> Result<i64> {
    if hours > MAX_HOURS {
        return Err("Choose a retention time between 0 and 720 hours.".into());
    }
    created
        .checked_add(3600 * i64::from(hours))
        .ok_or_else(|| "Check the system clock.".into())
}

fn check_id(id: &str) -> Result<()> {
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(MISSING.into());
    }
    Ok(())
}

/// Where a kept response goes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shelf {
    /// With a search index, for runs that somebody asked to keep.
    Search,
    /// Without one, for the many that a hook keeps for an hour.
    Hook,
}

/// A new public ID. Whoever shows the ID inside the text that is saved under it needs to know it
/// before saving, so this is apart from `Store::record_as`.
pub fn run_id() -> Result<String> {
    let mut random = [0u8; 8];
    OsRng
        .try_fill_bytes(&mut random)
        .map_err(|_| "No randomness available for the history ID.")?;
    Ok(format!("{:016x}", u64::from_be_bytes(random)))
}

impl Store {
    pub(super) fn history<T>(
        &self,
        f: impl FnOnce(&Transaction<'_>, i64) -> Result<T>,
    ) -> Result<T> {
        self.write(|tx| {
            let now = self.now()?;
            expire(tx, now)?;
            f(tx, now)
        })
    }

    pub fn settings(&self) -> Result<Settings> {
        settings(&self.db)
    }

    /// Apply stricter settings immediately. Raising the TTL never extends
    /// the lifetime of already cached items or recovers deleted data.
    pub fn configure(&self, retention_hours: u32, max_entries: usize) -> Result<Settings> {
        self.set_limits(Some(retention_hours), max_entries)
    }

    /// Trim oldest runs only. Preserve each surviving run's explicit deadline,
    /// including one-off cached runs in a metadata-only workspace.
    pub fn resize_history(&self, max_entries: usize) -> Result<Settings> {
        self.set_limits(None, max_entries)
    }

    /// Whether these limits can be set at all, before asking anybody to confirm them.
    pub fn check_limits(retention_hours: Option<u32>, max_entries: usize) -> Result<()> {
        if !(1..=MAX_ENTRIES).contains(&max_entries) {
            return Err("Choose a history limit between 1 and 10000 entries.".into());
        }
        deadline(0, retention_hours.unwrap_or(0)).map(drop)
    }

    fn set_limits(&self, retention_hours: Option<u32>, max_entries: usize) -> Result<Settings> {
        Self::check_limits(retention_hours, max_entries)?;
        self.history(|tx, now| {
            let ttl = retention_hours.map(|hours| deadline(0, hours)).transpose()?;
            tx.execute(
                "UPDATE settings SET retention_hours=COALESCE(?1,retention_hours),max_entries=?2 WHERE id=1",
                params![retention_hours, sql_int(max_entries)?],
            )
            .checked()?;
            trim(tx, max_entries)?;
            let Some(ttl) = ttl else {return settings(tx);};
            if ttl == 0 {
                tx.execute("DELETE FROM payload", []).checked()?;
                tx.execute(
                    "UPDATE events SET expires=NULL,bytes=0 WHERE expires IS NOT NULL",
                    [],
                )
                .checked()?;
            } else {
                tx.execute(
                    "UPDATE events SET expires=created+?1 WHERE expires>created+?1",
                    [ttl],
                )
                .checked()?;
                expire(tx, now)?;
            }
            settings(tx)
        })
    }

    /// Store only metadata unless a nonzero TTL is explicitly configured.
    /// The override changes one record and never changes workspace defaults.
    pub fn record(
        &self,
        source: &str,
        input: &str,
        out: &Output,
        p: &Profile,
        hours: Option<u32>,
    ) -> Result<Entry> {
        self.record_checked(source, input, out, p, hours, self.snapshot(source)?.stamp())
    }

    /// The same under an ID from `run_id`, which `out` may already show.
    pub fn record_as(
        &self,
        id: String,
        source: &str,
        input: &str,
        out: &Output,
        hours: u32,
    ) -> Result<Entry> {
        check_id(&id)?;
        let stamp = self.snapshot(source)?.stamp();
        let p = Profile::default();
        self.insert(id, source, input, out, &p, Some(hours), stamp, Shelf::Hook)
    }

    pub fn record_checked(
        &self,
        source: &str,
        input: &str,
        out: &Output,
        p: &Profile,
        hours: Option<u32>,
        stamp: super::Stamp,
    ) -> Result<Entry> {
        self.insert(
            run_id()?,
            source,
            input,
            out,
            p,
            hours,
            stamp,
            Shelf::Search,
        )
    }

    #[expect(clippy::too_many_arguments, reason = "one row, written in one place")]
    fn insert(
        &self,
        id: String,
        source: &str,
        input: &str,
        out: &Output,
        p: &Profile,
        hours: Option<u32>,
        stamp: super::Stamp,
        shelf: Shelf,
    ) -> Result<Entry> {
        label(source)?;
        label(&out.format)?;
        self.history(|tx, now| {
            super::guards::compare(tx,source,stamp)?;
            let config = settings(tx)?;
            let hours = hours.unwrap_or(config.retention_hours);
            let expires = if hours > 0 {Some(deadline(now, hours)?)} else {None};
            if shelf == Shelf::Hook && expires.is_some() && input.len() > KEPT_IN_HOOK {
                return Err("Response exceeds 8 MiB, the most that a hook keeps.".into());
            }
            if shelf == Shelf::Search && expires.is_some() && input.len() > KEPT_INPUT {
                return Err("Input exceeds 2 MiB, the most that history keeps. Use --cache-hours 0 to filter it without keeping it.".into());
            }
            let input_tokens = sql_int(out.input_tokens)?;
            let output_tokens = sql_int(out.output_tokens)?;
            tx.execute(
                "INSERT INTO events(id, source, created, format, input_tokens, output_tokens, expires)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![id, source, now, out.format, input_tokens, output_tokens, expires],
            ).checked()?;
            let seq = tx.last_insert_rowid();
            let input_fmt = match out.input_format {
                "JSON" | "JSONL" | "YAML" | "XML" | "TOML" | "CSV" | "TSV" => out.input_format,
                _ => "JSON",
            };
            tx.execute(
                "INSERT INTO usage_formats(format, calls, input, output) VALUES (?1, 1, ?2, ?3)
                 ON CONFLICT(format) DO UPDATE SET calls=calls+1, input=input+excluded.input,
                   output=output+excluded.output",
                params![input_fmt, input_tokens, output_tokens],
            )
            .checked()?;
            trim(tx, config.max_entries)?;
            if expires.is_some() {
                cache(tx, now, seq, input, out, p, shelf)?;
            }
            Ok(Entry {
                id,
                source: source.to_owned(),
                created: now,
                format: out.format.clone(),
                input_tokens: out.input_tokens,
                output_tokens: out.output_tokens,
                cached: expires.is_some(),
                reads: 0,
            })
        })
    }

    /// A plain-text phrase, never a caller-provided FTS expression. Source
    /// labels remain searchable even if content caching was disabled.
    pub fn list(
        &self,
        query: Option<&str>,
        source: Option<&str>,
        limit: usize,
    ) -> Result<Vec<Entry>> {
        if let Some(s) = source {
            label(s)?;
        }
        if !(1..=MAX_ENTRIES).contains(&limit) {
            return Err("Choose a result limit between 1 and 10000.".into());
        }
        let query = query.unwrap_or_default().trim();
        if query.len() > 512 || query.contains('\0') {
            return Err("Use a search phrase up to 512 bytes without NUL characters.".into());
        }
        let phrase = format!("\"{}\"", query.replace('"', "\"\""));
        self.history(|tx, _| {
            tx.prepare(
                "SELECT * FROM events WHERE (?1 IS NULL OR source=?1)
                AND (?2='' OR instr(lower(source),lower(?2))>0
                OR seq IN (SELECT rowid FROM payload WHERE payload MATCH ?3)
                OR seq IN (SELECT seq FROM hook_payload WHERE instr(lower(input),lower(?2))>0))
                ORDER BY seq DESC LIMIT ?4",
            )
            .checked()?
            .query_map(params![source, query, phrase, sql_int(limit)?], entry)
            .checked()?
            .collect::<rusqlite::Result<_>>()
            .checked()
        })
    }

    /// Count only successful accesses when requested. Missing responses still
    /// commit the expiration sweep so stale content cannot reappear on rollback.
    pub fn get(&self, id: &str, mark_read: bool) -> Result<Saved> {
        check_id(id)?;
        self.history(|tx, _| {
            let meta = tx
                .query_row("SELECT * FROM events WHERE id=?1", [id], entry)
                .optional()
                .checked()?;
            let Some(mut meta) = meta else {
                return Ok(Err(MISSING.into()));
            };
            if !meta.cached {
                return Ok(Err(NO_CACHE.into()));
            }
            let (input, output, profile): (String, String, String) = match blobs::read(tx, id)? {
                Some(found) => found,
                None => tx
                    .query_row(
                        "SELECT input, output, profile FROM payload JOIN events
                     ON events.seq=payload.rowid WHERE events.id=?1",
                        [id],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .checked()?,
            };
            let output =
                serde_json::from_str(&output).map_err(|_| "Cannot decode the cached response.")?;
            let profile =
                serde_json::from_str(&profile).map_err(|_| "Cannot decode the cached profile.")?;
            if mark_read {
                tx.execute("UPDATE events SET reads=reads+1 WHERE id=?1", [id])
                    .checked()?;
                meta.reads = meta
                    .reads
                    .checked_add(1)
                    .ok_or("Read count exceeds the supported range.")?;
            }
            Ok(Ok(Saved {
                entry: meta,
                input,
                output,
                profile,
            }))
        })?
    }

    /// Increment a confirmed field lookup. Recheck cache presence inside this
    /// write transaction in case the original response expired mid-request.
    pub fn lookup(&self, id: &str, path: &str) -> Result<()> {
        check_id(id)?;
        if !path.starts_with('/') || path.len() > 2048
            || path.split('~').skip(1).any(|part| !part.starts_with(['0','1']))
            || path.chars().any(|c| c.is_control() ||
                matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        {
            return Err("Use a nonempty JSON Pointer of up to 2048 bytes without control characters.".into());
        }
        let changed = self.history(|tx, _| {
            let count = tx
                .execute(
                    "INSERT INTO lookups(seq,path,reads)
                 SELECT seq,?2,1 FROM events WHERE id=?1 AND expires IS NOT NULL
                 ON CONFLICT(seq,path) DO UPDATE SET reads=reads+1",
                    params![id, path],
                )
                .checked()?;
            if count == 0 {
                return Ok(0);
            }
            tx.execute("UPDATE events SET reads=reads+1 WHERE id=?1", [id])
                .checked()?;
            // Bound retained path data independently of the cached responses.
            tx.execute(
                "DELETE FROM lookups WHERE (seq,path) IN (
                   SELECT seq,path FROM lookups ORDER BY seq DESC, reads DESC, path
                   LIMIT -1 OFFSET 4096)",
                [],
            )
            .checked()?;
            Ok(count)
        })?;
        if changed == 0 {
            return Err(NO_CACHE.into());
        }
        Ok(())
    }

    pub fn recommendations(&self) -> Result<Vec<Recommendation>> {
        self.history(|tx, _| {
            tx.prepare(
                "SELECT source, path, SUM(l.reads) AS hits
                 FROM lookups AS l JOIN events USING(seq)
                 WHERE expires IS NOT NULL
                 GROUP BY source, path ORDER BY hits DESC, source, path LIMIT 500",
            )
            .checked()?
            .query_map([], |r| {
                Ok(Recommendation {
                    source: r.get(0)?,
                    path: r.get(1)?,
                    reads: number(r, 2)?,
                })
            })
            .checked()?
            .collect::<rusqlite::Result<_>>()
            .checked()
        })
    }

    pub fn delete(&self, id: &str) -> Result<()> {
        check_id(id)?;
        self.history(|tx, _| {
            tx.execute(
                "DELETE FROM payload WHERE rowid=(SELECT seq FROM events WHERE id=?1)",
                [id],
            )
            .checked()?;
            if tx
                .execute("DELETE FROM events WHERE id=?1", [id])
                .checked()?
                == 0
            {
                return Err(MISSING.into());
            }
            Ok(())
        })
    }

    /// Clear this workspace's history without changing settings or profiles.
    pub fn clear(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute("DELETE FROM payload", []).checked()?;
            tx.execute("DELETE FROM events", []).checked()?;
            Ok(())
        })
    }

    pub fn stats(&self) -> Result<Stats> {
        self.history(|tx, _| {
            tx.query_row(
                "SELECT COUNT(*), COALESCE(SUM(input_tokens),0),
                 COALESCE(SUM(output_tokens),0), COUNT(expires) FROM events",
                [],
                |r| {
                    Ok(Stats {
                        runs: number(r, 0)?,
                        input_tokens: number(r, 1)?,
                        output_tokens: number(r, 2)?,
                        cached: number(r, 3)?,
                    })
                },
            )
            .checked()
        })
    }
}

fn cache(
    db: &Connection,
    now: i64,
    seq: i64,
    input: &str,
    out: &Output,
    p: &Profile,
    shelf: Shelf,
) -> Result<()> {
    let output = serde_json::to_string(out).map_err(|_| "Cannot serialize response.")?;
    let profile = serde_json::to_string(p).map_err(|_| "Cannot serialize profile.")?;
    let size = input
        .len()
        .saturating_add(output.len())
        .saturating_add(profile.len());
    if size > MAX_ITEM {
        return Err("Cache entry exceeds 16 MiB. Disable caching or reduce the selection.".into());
    }
    db.execute(
        "UPDATE events SET bytes=?1 WHERE seq=?2",
        params![sql_int(size)?, seq],
    )
    .checked()?;
    // Expire the oldest payloads on overflow but retain their counts.
    db.execute(
        "UPDATE events SET expires=?1 WHERE seq IN (
           SELECT seq FROM (SELECT seq, SUM(bytes) OVER (ORDER BY seq DESC) AS total
           FROM events WHERE expires IS NOT NULL) WHERE total>?2)",
        params![now, MAX_CACHE],
    )
    .checked()?;
    expire(db, now)?;
    if shelf == Shelf::Hook {
        return blobs::insert(db, seq, input, &output, &profile);
    }
    db.execute(
        "INSERT INTO payload(rowid,input,output,profile) VALUES(?1,?2,?3,?4)",
        params![seq, input, output, profile],
    )
    .checked()?;
    Ok(())
}
