//! Local lifetime token-savings counters that survive history rotation.
use super::{Checked, Result, Store};
use rusqlite::{Connection, params};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn ready(db: &Connection) -> Result<bool> {
    Ok(db.table_exists(None, c"usage_local").checked()?
        && db.table_exists(None, c"usage_recovery").checked()?)
}

pub(super) fn ensure(db: &Connection) -> Result<()> {
    if ready(db)? {
        return Ok(());
    }
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS usage_recovery(
          source TEXT NOT NULL, day INTEGER NOT NULL,
          reads INTEGER NOT NULL, tokens INTEGER NOT NULL, PRIMARY KEY(source,day)
         ) STRICT, WITHOUT ROWID;
         CREATE TABLE IF NOT EXISTS usage_local(
          source TEXT PRIMARY KEY,calls INTEGER NOT NULL,input INTEGER NOT NULL,
          output INTEGER NOT NULL,updated INTEGER NOT NULL) STRICT, WITHOUT ROWID;",
    )
    .checked()
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Query {
    q: String,
    offset: u32,
    limit: Option<u32>,
    sort: String,
}

impl Store {
    pub fn usage(&self, workspace: &str, bytes: &[u8]) -> Result<Value> {
        let tx = self.db.unchecked_transaction().checked()?;
        let result = page(&tx, workspace, bytes)?;
        tx.commit().checked()?;
        Ok(result)
    }

    pub fn reset_usage(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute_batch(
                "DELETE FROM usage_local; DELETE FROM usage_days; DELETE FROM usage_formats; DELETE FROM usage_recovery;",
            )
            .checked()
        })
    }
}

fn page(db: &Connection, workspace: &str, bytes: &[u8]) -> Result<Value> {
    let query: Query = serde_json::from_slice(bytes).map_err(|_| "Invalid usage query.")?;
    let limit = query.limit.unwrap_or(25);
    if !(1..=100).contains(&limit) || query.q.len() > 96 || query.q.chars().any(char::is_control) {
        return Err("Choose a query up to 96 bytes and a page of 1 to 100 rows.".into());
    }
    let order = match query.sort.as_str() {
        "" | "calls" => "n DESC",
        "input" => "i DESC",
        "output" => "o DESC",
        "saved" => "(i-o) DESC",
        "name" => "name COLLATE NOCASE",
        _ => return Err("Sort by calls, input, output, saved or name.".into()),
    };
    let (totals, updated): (Value, Option<i64>) = db
        .query_row(
            "SELECT coalesce(sum(calls),0), coalesce(sum(input),0), coalesce(sum(output),0),
             count(DISTINCT source), max(updated) FROM usage_local",
            [],
            |r| {
                Ok((
                    json!({
                        "calls": r.get::<_, i64>(0)?,
                        "input": r.get::<_, i64>(1)?,
                        "output": r.get::<_, i64>(2)?,
                        "commands": r.get::<_, i64>(3)?,
                    }),
                    r.get(4)?,
                ))
            },
        )
        .checked()?;
    let total: i64 = db
        .query_row(
            "SELECT count(DISTINCT source) FROM usage_local WHERE instr(lower(source),lower(?1))>0",
            params![query.q],
            |r| r.get(0),
        )
        .checked()?;
    let sql = format!(
        "SELECT source name,calls n,input i,output o,updated
         FROM usage_local WHERE instr(lower(source),lower(?1))>0
         ORDER BY {order},name LIMIT ?2 OFFSET ?3"
    );
    let mut stmt = db.prepare(&sql).checked()?;
    let rows = stmt
        .query_map(params![query.q, limit, query.offset], |r| {
            Ok(json!({
                "name": r.get::<_, String>(0)?,
                "calls": r.get::<_, i64>(1)?,
                "input": r.get::<_, i64>(2)?,
                "output": r.get::<_, i64>(3)?,
                "updated": r.get::<_, i64>(4)?,
            }))
        })
        .checked()?
        .collect::<rusqlite::Result<Vec<Value>>>()
        .checked()?;
    Ok(json!({
        "local": true,
        "workspace": workspace,
        "totals": totals,
        "offset": query.offset,
        "limit": limit,
        "rows": rows,
        "total": total,
        "updated": updated,
    }))
}
