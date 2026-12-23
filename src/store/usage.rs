//! Counters survive log rotation. Only enrolled calls enter the local outbox.
//! Publish cumulative snapshots so retries, including out-of-order retries,
//! cannot duplicate a developer's usage.
use super::{Checked, Result, Store, label};
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const BATCH: usize = 48;
const MAX_TOTAL: i64 = 9_007_199_254_740_991;
pub(super) fn ensure(db: &Connection) -> Result<()> {
    if db.table_exists(None, c"usage_local").checked()? {
        return Ok(());
    }
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS enrollment(
         id INTEGER PRIMARY KEY CHECK(id=1),project TEXT NOT NULL,project_id TEXT NOT NULL,
         port INTEGER NOT NULL,token_file TEXT NOT NULL,user TEXT NOT NULL,role TEXT NOT NULL) STRICT;
        CREATE TABLE usage_local(
         source TEXT PRIMARY KEY,calls INTEGER NOT NULL,input INTEGER NOT NULL,
         output INTEGER NOT NULL,updated INTEGER NOT NULL) STRICT, WITHOUT ROWID;
        CREATE TABLE usage_clients(project_id TEXT NOT NULL,user TEXT NOT NULL,
         client TEXT NOT NULL,PRIMARY KEY(project_id,user)) STRICT, WITHOUT ROWID;
        CREATE TABLE usage_pending(client TEXT NOT NULL,source TEXT NOT NULL,
         calls INTEGER NOT NULL,input INTEGER NOT NULL,output INTEGER NOT NULL,dirty INTEGER NOT NULL,
         PRIMARY KEY(client,source)) STRICT, WITHOUT ROWID;
        CREATE INDEX pending_reports ON usage_pending(client,source) WHERE dirty=1;
        CREATE TABLE usage_remote(developer TEXT NOT NULL,client TEXT NOT NULL,source TEXT NOT NULL,
          calls INTEGER NOT NULL,input INTEGER NOT NULL,output INTEGER NOT NULL,updated INTEGER NOT NULL,
          PRIMARY KEY(developer,client,source)) STRICT, WITHOUT ROWID;
        CREATE INDEX usage_commands ON usage_remote(source,developer);
        CREATE TABLE usage_limit(id INTEGER PRIMARY KEY,calls INTEGER NOT NULL,input INTEGER NOT NULL,output INTEGER NOT NULL) STRICT;
        INSERT INTO usage_limit VALUES(1,0,0,0);
    ").checked()
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Counter {
    pub source: String,
    calls: i64,
    input: i64,
    output: i64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    days: Vec<[i64; 4]>,
}
#[derive(Deserialize, Serialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct Batch {
    client: String,
    // Omit on routine reports for compatibility. Older servers reject a
    // reconciliation instead of silently skipping the daily backfill.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reconcile: bool,
    pub rows: Vec<Counter>,
}
impl Store {
    pub fn usage(&self, workspace: &str, bytes: &[u8]) -> Result<Value> {
        let tx = self.db.unchecked_transaction().checked()?;
        let result = page(&tx, workspace, "local", "local", bytes, true)?;
        tx.commit().checked()?;
        Ok(result)
    }
    pub fn reset_usage(&self) -> Result<()> {
        self.write(|tx| {
            tx.execute_batch(
                "DELETE FROM usage_local; DELETE FROM usage_clients; DELETE FROM usage_pending; DELETE FROM usage_days; DELETE FROM pending_days;",
            )
            .checked()
        })
    }
    /// Read a bounded page from the active enrollment only. Reconciliation
    /// never marks clean rows dirty, even when a later page fails.
    pub fn pending_usage(
        &self,
        project_id: &str,
        user: &str,
        after: &str,
        source: Option<&str>,
        reconcile: bool,
    ) -> Result<Batch> {
        if let Some(name) = source {
            label(name)?;
        }
        // Read lifetime totals and day counters from the same snapshot.
        let tx = self.db.unchecked_transaction().checked()?;
        // Preserve the partial index for ordinary reports.
        let filter = if reconcile { "" } else { "AND dirty=1" };
        let mut stmt = tx
            .prepare(&format!(
                "SELECT client,source,calls,input,output FROM usage_pending
            JOIN usage_clients USING(client) JOIN enrollment USING(project_id,user)
            WHERE project_id=?1 AND user=?2 AND source>?3 {filter}
              AND (?5 IS NULL OR source=?5) ORDER BY source LIMIT ?4",
            ))
            .checked()?;
        let mut rows = stmt
            .query(params![project_id, user, after, BATCH as i64, source])
            .checked()?;
        let mut batch = Batch {
            client: String::new(),
            reconcile,
            rows: Vec::new(),
        };
        let mut bytes = 128;
        while let Some(row) = rows.next().checked()? {
            batch.client = row.get(0).checked()?;
            let source: String = row.get(1).checked()?;
            let counter = Counter {
                days: super::trend::pending(&tx, &batch.client, &source, reconcile)?,
                source,
                calls: row.get(2).checked()?,
                input: row.get(3).checked()?,
                output: row.get(4).checked()?,
            };
            bytes += serde_json::to_vec(&counter)
                .map_err(|_| "Cannot prepare usage.")?
                .len()
                + 1;
            if bytes > 16_384 {
                if batch.rows.is_empty() {
                    return Err("Usage exceeds the request limit. Check the system clock.".into());
                }
                break;
            }
            batch.rows.push(counter);
        }
        drop(rows);
        drop(stmt);
        tx.commit().checked()?;
        Ok(batch)
    }
    pub fn acknowledge_usage(&self, batch: &Batch) -> Result<()> {
        self.write(|tx| {
            let mut stmt = tx
                .prepare(
                    "UPDATE usage_pending SET dirty=0 WHERE client=?1 AND source=?2 AND calls=?3",
                )
                .checked()?;
            for r in &batch.rows {
                stmt.execute(params![batch.client, r.source, r.calls])
                    .checked()?;
                for [day,calls,_,_] in &r.days {
                    tx.execute("UPDATE pending_days SET dirty=0 WHERE client=?1 AND source=?2 AND day=?3 AND calls=?4",
                        params![batch.client,r.source,day,calls]).checked()?;
                }
            }
            Ok(())
        })
    }
}

pub(super) fn receive(db: &Connection, user: &str, now: i64, bytes: &[u8]) -> Result<Value> {
    let batch: Batch = serde_json::from_slice(bytes).map_err(|_| "Invalid usage report.")?;
    if batch.client.len() != 32
        || !batch.client.bytes().all(|c| c.is_ascii_hexdigit())
        || batch.rows.is_empty()
        || batch.rows.len() > BATCH
    {
        return Err("Invalid usage batch.".into());
    }
    let mut delta = [0_i64; 3];
    let mut daily_calls = 0;
    let mut read=db.prepare("SELECT calls,input,output FROM usage_remote WHERE developer=?1 AND client=?2 AND source=?3").checked()?;
    let mut upsert = db
        .prepare(
            "INSERT INTO usage_remote VALUES(?1,?2,?3,?4,?5,?6,?7)
      ON CONFLICT(developer,client,source) DO UPDATE SET calls=excluded.calls,input=excluded.input,
      output=excluded.output,updated=excluded.updated",
        )
        .checked()?;
    for row in &batch.rows {
        label(&row.source)?;
        let new = [row.calls, row.input, row.output];
        if new.iter().any(|n| !(0..=MAX_TOTAL).contains(n)) || row.calls == 0 {
            return Err("Invalid usage counts.".into());
        }
        let old: [i64; 3] = read
            .query_row(params![user, batch.client, row.source], |r| {
                Ok([r.get(0)?, r.get(1)?, r.get(2)?])
            })
            .optional()
            .checked()?
            .unwrap_or_default();
        if !batch.reconcile && (old[0] > new[0] || old == new) {
            continue;
        }
        if old[0] > new[0] || (old[0] == new[0] && old != new) || old[1] > new[1] || old[2] > new[2]
        {
            if batch.reconcile {
                return Err("Usage conflict. The server has newer or different counts.".into());
            }
            return Err("Conflicting usage snapshot.".into());
        }
        let diff = std::array::from_fn(|i| new[i] - old[i]);
        let budget = if batch.reconcile {
            super::trend::remaining(db, user, &batch.client, &row.source, new)?
        } else {
            diff
        };
        daily_calls +=
            super::trend::receive(db, user, &batch.client, &row.source, now, budget, &row.days)?;
        if old == new {
            continue;
        }
        for i in 0..3 {
            delta[i] += diff[i];
        }
        upsert
            .execute(params![
                user,
                batch.client,
                row.source,
                row.calls,
                row.input,
                row.output,
                now
            ])
            .checked()?;
    }
    if db
        .execute(
            "UPDATE usage_limit SET calls=calls+?1,input=input+?2,output=output+?3
        WHERE id=1 AND calls+?1<=?4 AND input+?2<=?4 AND output+?3<=?4",
            params![delta[0], delta[1], delta[2], MAX_TOTAL],
        )
        .checked()?
        != 1
    {
        return Err("Project usage exceeds the supported numeric range.".into());
    }
    let mut reply = json!({"ok":true,"accepted":batch.rows.len(),"added":delta[0]});
    if batch.reconcile {
        reply["added_daily_calls"] = json!(daily_calls);
    }
    Ok(reply)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Query {
    group: String,
    q: String,
    developer: String,
    offset: u32,
    limit: Option<u32>,
    sort: String,
}
pub(super) fn overview(
    db: &Connection,
    project: &str,
    user: &str,
    role: &str,
    bytes: &[u8],
) -> Result<Value> {
    page(db, project, user, role, bytes, false)
}
fn page(
    db: &Connection,
    project: &str,
    user: &str,
    role: &str,
    bytes: &[u8],
    local: bool,
) -> Result<Value> {
    let query: Query = serde_json::from_slice(bytes).map_err(|_| "Invalid usage query.")?;
    let limit = query.limit.unwrap_or(25);
    if !(1..=100).contains(&limit) || query.q.len() > 96 || query.q.chars().any(char::is_control) {
        return Err("Choose a query up to 96 bytes and a page of 1 to 100 rows.".into());
    }
    if !query.developer.is_empty() {
        label(&query.developer)?;
    }
    let group = match query.group.as_str() {
        "" | "source" => "source",
        "developer" => "developer",
        _ => return Err("Group by source or developer.".into()),
    };
    let order = match query.sort.as_str() {
        "" | "calls" => "n DESC",
        "input" => "i DESC",
        "output" => "o DESC",
        "saved" => "(i-o) DESC",
        "name" => "name COLLATE NOCASE",
        _ => return Err("Sort by calls, input, output, saved or name.".into()),
    };
    // Interpolate only fixed fragments. Every value supplied by a caller is bound.
    let table = if local {
        "(SELECT 'local' developer,* FROM usage_local)"
    } else {
        "usage_remote"
    };
    let scope = if query.developer.is_empty() {
        "?1=''"
    } else {
        "developer=?1"
    };
    let (totals,updated):(Value,Option<i64>)=db.query_row(&format!("SELECT coalesce(sum(calls),0),
         coalesce(sum(input),0),coalesce(sum(output),0),count(DISTINCT source),count(DISTINCT developer),max(updated)
         FROM {table} WHERE {scope}"),[&query.developer],|r| Ok((json!({
         "calls":r.get::<_,i64>(0)?,"input":r.get::<_,i64>(1)?,"output":r.get::<_,i64>(2)?,
         "commands":r.get::<_,i64>(3)?,"developers":r.get::<_,i64>(4)?}),r.get(5)?))).checked()?;
    let filter = format!("FROM {table} WHERE {scope} AND instr(lower({group}),lower(?2))>0");
    let total: i64 = db
        .query_row(
            &format!("SELECT count(DISTINCT {group}) {filter}"),
            params![query.developer, query.q],
            |r| r.get(0),
        )
        .checked()?;
    let sql = format!(
        "SELECT {group} name,sum(calls) n,sum(input) i,sum(output) o,max(updated)
          {filter} GROUP BY {group} ORDER BY {order},name LIMIT ?3 OFFSET ?4"
    );
    let mut stmt = db.prepare(&sql).checked()?;
    let rows = stmt
        .query_map(
            params![query.developer, query.q, limit, query.offset],
            |r| {
                Ok(json!({
        "name":r.get::<_,String>(0)?,"calls":r.get::<_,i64>(1)?,"input":r.get::<_,i64>(2)?,
        "output":r.get::<_,i64>(3)?,"updated":r.get::<_,i64>(4)?}))
            },
        )
        .checked()?
        .collect::<rusqlite::Result<Vec<Value>>>()
        .checked()?;
    Ok(
        json!({"local":local,"project":project,"user":user,"role":role,"totals":totals,
        "offset":query.offset,"limit":limit,"rows":rows,"total":total,"updated":updated}),
    )
}

#[cfg(test)]
mod tests {
    use super::Store;
    use crate::store::Enrollment;
    use std::{fs::Permissions, os::unix::fs::PermissionsExt};

    #[test]
    fn delayed_ack_cannot_clean_an_intervening_write_or_reset() {
        let dir = tempfile::Builder::new()
            .permissions(Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let home = dir.path().join("usage");
        let sender = Store::open_at(&home, "demo").unwrap();
        let writer = Store::open_at(&home, "demo").unwrap();
        let id = "a".repeat(32);
        sender
            .join(&Enrollment {
                project: "builds".into(),
                project_id: id.clone(),
                port: 17731,
                token_file: "/unused".into(),
                user: "bob".into(),
                role: "reader".into(),
            })
            .unwrap();
        let report = |recover| sender.pending_usage(&id, "bob", "", None, recover).unwrap();
        let write = |key| {
            writer
                .db
                .execute(
                    "INSERT INTO events(id,source,created,format,input_tokens,output_tokens)
                VALUES(?1,'build',172800,'compact',137,23)",
                    [key],
                )
                .unwrap();
        };
        write("one");
        sender.acknowledge_usage(&report(false)).unwrap();
        assert!(report(false).rows.is_empty());
        let delayed = report(true);
        write("two");
        sender.acknowledge_usage(&delayed).unwrap();
        let fresh = report(false);
        assert_eq!(fresh.rows[0].calls, 2);
        assert_eq!(fresh.rows[0].days, [[172800, 2, 274, 46]]);

        writer.reset_usage().unwrap();
        write("three");
        sender.acknowledge_usage(&delayed).unwrap();
        let after = report(false);
        assert_ne!(after.client, delayed.client);
        assert_eq!(after.rows[0].days, [[172800, 1, 137, 23]]);
    }
}
