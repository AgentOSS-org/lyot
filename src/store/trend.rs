//! Daily counts survive history rotation. A timeline contains no per-run data.
use super::{Checked, Result, Store, label};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};

const DAY: i64 = 86_400;
const WINDOW: i64 = 90;
fn midnight(now: i64) -> i64 {
    now / DAY * DAY
}

fn cutoff(now: i64) -> i64 {
    midnight(now) - (WINDOW - 1) * DAY
}

/// Whether the tables exist and hold no day that `ensure` would remove.
pub(super) fn ready(db: &Connection, now: i64) -> Result<bool> {
    if !db.table_exists(None, c"usage_days").checked()? {
        return Ok(false);
    }
    db.query_row(
        "SELECT NOT (EXISTS(SELECT 1 FROM usage_days WHERE day<?1)
         OR EXISTS(SELECT 1 FROM pending_days WHERE day<?1)
         OR EXISTS(SELECT 1 FROM remote_days WHERE day<?1))",
        [cutoff(now)],
        |r| r.get(0),
    )
    .checked()
}

pub(super) fn ensure(db: &Connection, now: i64) -> Result<()> {
    if !db.table_exists(None, c"usage_days").checked()? {
        db.execute_batch(include_str!("trend.sql")).checked()?;
    }
    // Each delete is indexed. No scan of the command catalog on a filter.
    let cutoff = cutoff(now);
    db.execute("DELETE FROM usage_days WHERE day<?1", [cutoff])
        .checked()?;
    db.execute("DELETE FROM pending_days WHERE day<?1", [cutoff])
        .checked()?;
    db.execute("DELETE FROM remote_days WHERE day<?1", [cutoff])
        .checked()?;
    Ok(())
}

// Each tuple is [UTC day, calls, original tokens, filtered tokens]. A row
// normally carries only changed days alongside its lifetime watermark.
pub(super) fn pending(
    db: &Connection,
    client: &str,
    source: &str,
    reconcile: bool,
) -> Result<Vec<[i64; 4]>> {
    db.prepare(
        "SELECT day,calls,input,output FROM pending_days WHERE client=?1 AND source=?2
             AND (dirty=1 OR ?3) ORDER BY day",
    )
    .checked()?
    .query_map(params![client, source, reconcile], |r| {
        Ok([r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?])
    })
    .checked()?
    .collect::<rusqlite::Result<_>>()
    .checked()
}

// A normal report after a restore can advance the lifetime watermark but
// omit previously acknowledged days. Permit explicit backfill even at an
// equal watermark, reserving every stored day (also those absent here).
pub(super) fn remaining(
    db: &Connection,
    user: &str,
    client: &str,
    source: &str,
    mut totals: [i64; 3],
) -> Result<[i64; 3]> {
    let used: [i64; 3] = db
        .query_row(
            "SELECT coalesce(sum(calls),0),coalesce(sum(input),0),coalesce(sum(output),0)
         FROM remote_days WHERE source=?1 AND developer=?2 AND client=?3",
            params![source, user, client],
            |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?]),
        )
        .checked()?;
    for (total, n) in totals.iter_mut().zip(used) {
        if !(0..=*total).contains(&n) {
            return Err("Daily usage conflicts with the cumulative report.".into());
        }
        *total -= n;
    }
    Ok(totals)
}

pub(super) fn receive(
    db: &Connection,
    user: &str,
    client: &str,
    source: &str,
    now: i64,
    mut budget: [i64; 3],
    days: &[[i64; 4]],
) -> Result<i64> {
    let initial_calls = budget[0];
    let today = midnight(now);
    let mut previous = -1;
    for &[day, calls, input, output] in days {
        if day <= previous || day % DAY != 0 || day > today || calls <= 0 || input < 0 || output < 0
        {
            return Err("Invalid daily usage. Check the UTC date and counts.".into());
        }
        previous = day;
        // Delayed reports still advance lifetime totals beyond the chart window.
        if day < today - (WINDOW - 1) * DAY {
            continue;
        }
        let old: [i64; 3] = db
            .query_row(
                "SELECT calls,input,output FROM remote_days WHERE
            source=?1 AND day=?2 AND developer=?3 AND client=?4",
                params![source, day, user, client],
                |r| Ok([r.get(0)?, r.get(1)?, r.get(2)?]),
            )
            .optional()
            .checked()?
            .unwrap_or_default();
        for (i, v) in [calls, input, output].into_iter().enumerate() {
            if v < old[i] || v - old[i] > budget[i] {
                return Err("Daily usage conflicts with the cumulative report.".into());
            }
            budget[i] -= v - old[i];
        }
        if old[0] == calls {
            if old != [calls, input, output] {
                return Err("Daily token counts conflict at the same call count.".into());
            }
            continue;
        }
        db.execute(
            "INSERT INTO remote_days VALUES(?1,?2,?3,?4,?5,?6,?7)
          ON CONFLICT(source,day,developer,client) DO UPDATE SET
          calls=excluded.calls,input=excluded.input,output=excluded.output",
            params![user, client, source, day, calls, input, output],
        )
        .checked()?;
    }
    Ok(initial_calls - budget[0])
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    source: String,
    #[serde(default)]
    developer: String,
    days: Option<i64>,
}
impl Store {
    pub fn trend(&self, bytes: &[u8]) -> Result<Value> {
        let tx = self.db.unchecked_transaction().checked()?;
        let result = read(&tx, self.now()?, bytes, true)?;
        tx.commit().checked()?;
        Ok(result)
    }
}
pub(super) fn read(db: &Connection, now: i64, bytes: &[u8], local: bool) -> Result<Value> {
    let q: Request = serde_json::from_slice(bytes)
        .map_err(|_| "Provide one exact command source for a trend.")?;
    label(&q.source)?;
    if !q.developer.is_empty() {
        label(&q.developer)?;
    }
    let days = q.days.unwrap_or(30);
    if !matches!(days, 7 | 30 | 90) {
        return Err("Choose a 7, 30 or 90 day window.".into());
    }
    let today = midnight(now);
    let start = today - (days - 1) * DAY;
    let sql = if local {
        "SELECT day,calls,input,output FROM usage_days WHERE source=?1 AND day BETWEEN ?2 AND ?3 AND ?4 IN ('','local')"
    } else {
        "SELECT day,sum(calls),sum(input),sum(output) FROM remote_days WHERE source=?1 AND day BETWEEN ?2 AND ?3
        AND (?4='' OR developer=?4) GROUP BY day"
    };
    let mut points: Vec<_> = (0..days)
        .map(|i| json!({"day":start+i*DAY,"calls":0,"input":0,"output":0}))
        .collect();
    let mut statement = db.prepare(sql).checked()?;
    let mut rows = statement
        .query(params![q.source, start, today, q.developer])
        .checked()?;
    while let Some(r) = rows.next().checked()? {
        let day: i64 = r.get(0).checked()?;
        points[usize::try_from((day - start) / DAY).map_err(|_| "Invalid day.")?] = json!({"day":day,"calls":r.get::<_,i64>(1).checked()?,
            "input":r.get::<_,i64>(2).checked()?,"output":r.get::<_,i64>(3).checked()?});
    }
    // Project publications apply across the project. A selected developer
    // filters activity, not the identity of the person who published a rule.
    let changes_sql = if local {
        "SELECT version,created,coalesce(note,'{}') FROM revision_times LEFT JOIN revision_notes
        USING(source,version) WHERE source=?1 AND created BETWEEN ?2 AND ?3 ORDER BY created,version"
    } else {
        "SELECT version,json_extract(body,'$.created') AS created,body FROM published WHERE source=?1
        AND json_extract(body,'$.created') BETWEEN ?2 AND ?3 ORDER BY created,version"
    };
    let mut stmt = db.prepare(changes_sql).checked()?;
    let mut revisions = stmt.query(params![q.source, start, now]).checked()?;
    let mut changes = Vec::new();
    while let Some(r) = revisions.next().checked()? {
        let note: Value = serde_json::from_str(&r.get::<_, String>(2).checked()?)
            .map_err(|_| "Invalid revision data.")?;
        let kind = match (local, note.get("team_version"), note.get("restored_from")) {
            (true, Some(_), _) => "sync",
            (true, None, _) => "edit",
            (false, _, Some(_)) => "rollback",
            _ => "publish",
        };
        changes.push(
            json!({"created":r.get::<_,i64>(1).checked()?,"version":r.get::<_,i64>(0).checked()?,
            "kind":kind,"author":note["author"],"agent":note["agent"],"reason":note["reason"]}),
        );
    }
    Ok(
        json!({"source":q.source,"developer":q.developer,"days":days,"points":points,"changes":changes}),
    )
}
