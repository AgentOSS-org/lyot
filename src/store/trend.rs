//! Local daily token counters survive history rotation.
use super::{Checked, Result, Store, label};
use rusqlite::{Connection, params};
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
    if !db.table_exists(None, c"usage_days").checked()?
        || !db.table_exists(None, c"usage_formats").checked()?
    {
        return Ok(false);
    }
    db.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM usage_days WHERE day<?1)",
        [cutoff(now)],
        |r| r.get(0),
    )
    .checked()
}

pub(super) fn ensure(db: &Connection, now: i64) -> Result<()> {
    if !db.table_exists(None, c"usage_days").checked()?
        || !db.table_exists(None, c"usage_formats").checked()?
    {
        db.execute_batch(include_str!("trend.sql")).checked()?;
    }
    let cutoff = cutoff(now);
    db.execute("DELETE FROM usage_days WHERE day<?1", [cutoff])
        .checked()?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    source: String,
    days: Option<i64>,
}

impl Store {
    pub fn trend(&self, bytes: &[u8]) -> Result<Value> {
        let tx = self.db.unchecked_transaction().checked()?;
        let result = read(&tx, self.now()?, bytes)?;
        tx.commit().checked()?;
        Ok(result)
    }
}

fn read(db: &Connection, now: i64, bytes: &[u8]) -> Result<Value> {
    let q: Request = serde_json::from_slice(bytes)
        .map_err(|_| "Provide one exact command source for a trend.")?;
    label(&q.source)?;
    let days = q.days.unwrap_or(30);
    if !matches!(days, 7 | 30 | 90) {
        return Err("Choose a 7, 30 or 90 day window.".into());
    }
    let today = midnight(now);
    let start = today - (days - 1) * DAY;
    let mut points: Vec<_> = (0..days)
        .map(|i| json!({"day":start+i*DAY,"calls":0,"input":0,"output":0}))
        .collect();
    let mut statement = db
        .prepare("SELECT day,calls,input,output FROM usage_days WHERE source=?1 AND day BETWEEN ?2 AND ?3")
        .checked()?;
    let mut rows = statement.query(params![q.source, start, today]).checked()?;
    while let Some(r) = rows.next().checked()? {
        let day: i64 = r.get(0).checked()?;
        points[usize::try_from((day - start) / DAY).map_err(|_| "Invalid day.")?] = json!({
            "day": day,
            "calls": r.get::<_, i64>(1).checked()?,
            "input": r.get::<_, i64>(2).checked()?,
            "output": r.get::<_, i64>(3).checked()?,
        });
    }
    let mut stmt = db
        .prepare(
            "SELECT version,created,coalesce(note,'{}') FROM revision_times LEFT JOIN revision_notes
             USING(source,version) WHERE source=?1 AND created BETWEEN ?2 AND ?3 ORDER BY created,version",
        )
        .checked()?;
    let mut revisions = stmt.query(params![q.source, start, now]).checked()?;
    let mut changes = Vec::new();
    while let Some(r) = revisions.next().checked()? {
        let note: Value = serde_json::from_str(&r.get::<_, String>(2).checked()?)
            .map_err(|_| "Invalid revision data.")?;
        changes.push(json!({
            "created": r.get::<_, i64>(1).checked()?,
            "version": r.get::<_, i64>(0).checked()?,
            "kind": "edit",
            "author": note["author"],
            "agent": note["agent"],
            "reason": note["reason"],
        }));
    }
    Ok(json!({
        "source": q.source,
        "days": days,
        "points": points,
        "changes": changes,
    }))
}
