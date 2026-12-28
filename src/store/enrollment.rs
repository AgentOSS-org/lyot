//! Per-workspace connection metadata. Only the token file path is persisted.
use super::{Checked, Result, Store};
use rusqlite::{Connection, OptionalExtension, params};
use serde_json::{Value, json};

#[derive(Debug)]
pub struct Enrollment {
    pub project: String,
    pub project_id: String,
    pub port: u16,
    pub token_file: String,
    pub user: String,
    pub role: String,
}

fn schema(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS enrollment(
        id INTEGER PRIMARY KEY CHECK(id=1),project TEXT NOT NULL,project_id TEXT NOT NULL,
        port INTEGER NOT NULL,token_file TEXT NOT NULL,user TEXT NOT NULL,role TEXT NOT NULL) STRICT;
        CREATE TABLE IF NOT EXISTS team_links(source TEXT PRIMARY KEY,project TEXT,remote INTEGER,
            local INTEGER,pinned INTEGER,project_id TEXT,synced INTEGER) STRICT;").checked()?;
    if !db
        .column_exists(None, c"team_links", c"project_id")
        .checked()?
    {
        db.execute_batch(
            "ALTER TABLE team_links ADD COLUMN project_id TEXT;
            ALTER TABLE team_links ADD COLUMN synced INTEGER;",
        )
        .checked()?;
    }
    Ok(())
}

// Check under the same write lock as adoption, even for --expected and --base.
pub(super) fn verify(db: &Connection, project: &str, id: &str) -> Result<()> {
    schema(db)?;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Invalid team project identity.".into());
    }
    let (legacy, mismatch):(bool,bool)=db.query_row(
        "SELECT EXISTS(SELECT 1 FROM team_links WHERE project_id IS NULL),
         EXISTS(SELECT 1 FROM (SELECT project,project_id FROM team_links UNION ALL
         SELECT project,project_id FROM enrollment) WHERE project IS NOT ?1 OR project_id IS NOT ?2)",
        params![project,id],|r|Ok((r.get(0)?,r.get(1)?))).checked()?;
    if legacy {
        return Err("Legacy team links lack a project identity. Keep this workspace offline and sync in a new workspace.".into());
    }
    if mismatch {
        return Err(
            "Team project identity mismatch. Check your tunnel or select a separate workspace."
                .into(),
        );
    }
    Ok(())
}

impl Store {
    pub fn enrollment(&self) -> Result<Option<Enrollment>> {
        self.write(|tx| {
            schema(tx)?;
            tx.query_row(
                "SELECT project,project_id,port,token_file,user,role FROM enrollment WHERE id=1",
                [],
                |r| {
                    Ok(Enrollment {
                        project: r.get(0)?,
                        project_id: r.get(1)?,
                        port: r.get(2)?,
                        token_file: r.get(3)?,
                        user: r.get(4)?,
                        role: r.get(5)?,
                    })
                },
            )
            .optional()
            .checked()
        })
    }

    pub fn check_team(&self, project: &str, id: &str) -> Result<()> {
        self.write(|tx| verify(tx, project, id))
    }

    pub fn join(&self, e: &Enrollment) -> Result<()> {
        self.write(|tx| {
            verify(tx, &e.project, &e.project_id)?;
            if tx
                .execute(
                    "INSERT OR IGNORE INTO enrollment VALUES(1,?1,?2,?3,?4,?5,?6)",
                    params![
                        e.project,
                        e.project_id,
                        e.port,
                        e.token_file,
                        e.user,
                        e.role
                    ],
                )
                .checked()?
                == 0
            {
                return Err("Already joined. Use team leave before joining again.".into());
            }
            Ok(())
        })
    }

    pub fn leave(&self) -> Result<bool> {
        self.write(|tx| {
            schema(tx)?;
            Ok(tx.execute("DELETE FROM enrollment", []).checked()? != 0)
        })
    }

    pub fn team_profiles(&self) -> Result<Vec<Value>> {
        self.write(|tx|{
            schema(tx)?;
            let mut stmt=tx.prepare("SELECT source,version,project,project_id,remote,local,pinned,synced,
                (SELECT profile FROM revisions WHERE source=latest.source AND version=local)
                IS NOT (SELECT profile FROM revisions WHERE source=latest.source AND version=latest.version)
                FROM (SELECT source,max(version) AS version FROM revisions GROUP BY source) AS latest
                LEFT JOIN team_links USING(source) ORDER BY source").checked()?;
            let rows=stmt.query_map([],|r|{
                let version:i64=r.get(1)?;
                Ok(json!({"source":r.get::<_,String>(0)?,"local":version,
                    "project":r.get::<_,Option<String>>(2)?,"project_id":r.get::<_,Option<String>>(3)?,
                    "team":r.get::<_,Option<i64>>(4)?,"personal":r.get::<_,bool>(8)?,
                    "pinned":r.get::<_,Option<bool>>(6)?.unwrap_or(false),
                    "installed_at":r.get::<_,Option<i64>>(7)?}))
            }).checked()?;
            rows.collect::<rusqlite::Result<Vec<_>>>().checked()
        })
    }
}
