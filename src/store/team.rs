//! Team data lives in a separate project database. All rights and version
//! checks happen inside the same transaction as the change they authorize.
use super::{Checked, Profile, Result, Store, files, label, profiles};
use crate::engine;
use rand::{RngCore, rngs::OsRng};
use rusqlite::{Connection, OptionalExtension, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

const DENIED: &str = "Permission denied.";
const CONFLICT: &str = "Version conflict. Refresh the team state before retrying.";
/// The service answers these two with 404 and 409.
const NO_PROPOSAL: &str = "Proposal not found.";
const DECIDED: &str = "Version conflict. This proposal was already decided.";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    source: String,
    base: i64,
    profile: Profile,
    reason: String,
    agent: Option<String>,
    base_tokens: Option<u32>,
    input_tokens: Option<u32>,
    output_tokens: Option<u32>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    id: i64,
    approve: bool,
    /// Why a proposal was turned down. An approval publishes the author's reason.
    reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Rollback {
    source: String,
    version: i64,
    expected: i64,
}

fn parse<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> Result<T> {
    if bytes.iter().find(|b| !b.is_ascii_whitespace()) != Some(&b'{') {
        return Err("Expected a JSON object.".into());
    }
    serde_json::from_slice(bytes)
        .map_err(|_| "Invalid request. Check the fields and values.".into())
}
fn latest(db: &Connection, source: &str) -> Result<i64> {
    db.query_row(
        "SELECT coalesce(max(version),0) FROM published WHERE source=?1",
        [source],
        |r| r.get(0),
    )
    .checked()
}
fn publish(db: &Connection, reviewer: &str, version: i64, now: i64, mut item: Value) -> Result<()> {
    let source = item["source"].as_str().ok_or("Missing source.")?.to_owned();
    item["version"] = json!(version);
    item["reviewer"] = json!(reviewer);
    item["created"] = json!(now);
    db.execute(
        "INSERT INTO published(source,version,body) VALUES(?1,?2,?3)",
        params![source, version, item.to_string()],
    )
    .checked()?;
    db.execute(
        "DELETE FROM published WHERE source=?1 AND version<=?2",
        params![source, version - 12],
    )
    .checked()?;
    Ok(())
}
fn schema_diff(db: &Connection, source: &str, base: i64, profile: &Profile) -> Result<Value> {
    let prior = if base == 0 {
        Profile::default()
    } else {
        let body: String = db
            .query_row(
                "SELECT body FROM published WHERE source=?1 AND version=?2",
                params![source, base],
                |r| r.get(0),
            )
            .checked()?;
        let mut item: Value =
            serde_json::from_str(&body).map_err(|_| "Invalid stored revision.")?;
        serde_json::from_value(item["profile"].take()).map_err(|_| "Invalid stored profile.")?
    };
    Ok(profiles::changes(&prior, profile))
}

/// One line that every member can read.
fn rationale(text: &str) -> bool {
    !text.trim().is_empty() && text.len() <= 400 && !text.chars().any(engine::unsafe_char)
}

fn propose(db: &Connection, user: &str, now: i64, p: &Proposal) -> Result<Value> {
    label(&p.source)?;
    engine::validate(&p.profile)?;
    if let Some(agent) = &p.agent {
        label(agent)?;
    }
    if !rationale(&p.reason)
        || p.input_tokens.is_some() != p.output_tokens.is_some()
        || (p.base_tokens.is_some() && (p.input_tokens.is_none() || p.base <= 0))
    {
        return Err("Use a short one-line rationale and supply both counts or neither.".into());
    }
    if latest(db, &p.source)? != p.base {
        return Err(CONFLICT.into());
    }
    if db
        .query_row(
            "SELECT count(*) FROM proposals WHERE status='pending'",
            [],
            |r| r.get::<_, i64>(0),
        )
        .checked()?
        >= 128
    {
        return Err("Review pending proposals before adding more.".into());
    }
    let mut body = json!({"source":p.source,"author":user,"agent":p.agent,"base_tokens":p.base_tokens,"reason":p.reason,"profile":p.profile,"created":now,
        "base":p.base,"input_tokens":p.input_tokens,"output_tokens":p.output_tokens});
    if body.to_string().len() > 8192 {
        return Err("Team proposals must fit within 8 KiB.".into());
    }
    // Compare against the locked, authenticated base. A caller cannot submit
    // its own diff or author. Keep the delta when old versions age out.
    body["changes"] = schema_diff(db, &p.source, p.base, &p.profile)?;
    db.execute(
        "INSERT INTO proposals(body, status, reviewer) VALUES(?1,'pending','')",
        [body.to_string()],
    )
    .checked()?;
    Ok(json!({"ok":true,"id":db.last_insert_rowid()}))
}
fn review(db: &Connection, user: &str, now: i64, r: &Review) -> Result<Value> {
    if r.reason
        .as_ref()
        .is_some_and(|text| r.approve || !rationale(text))
    {
        return Err("Use a short one-line reason, and only to reject.".into());
    }
    let (body, pending): (String, bool) = db
        .query_row(
            "SELECT body,status='pending' FROM proposals WHERE id=?1",
            [r.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .checked()?
        .ok_or(NO_PROPOSAL)?;
    if !pending {
        return Err(DECIDED.into());
    }
    let mut item: Value = serde_json::from_str(&body).map_err(|_| "Invalid stored proposal.")?;
    if item["author"] == user {
        return Err("Separate reviewer required.".into());
    }
    // What a reviewer needs to preview or roll back what they just decided.
    let mut reply = json!({"ok":true,"proposal_id":r.id,"source":item["source"]});
    if r.approve {
        let current = latest(db, item["source"].as_str().ok_or("Missing source.")?)?;
        if item["base"] != current {
            return Err(CONFLICT.into());
        }
        item["proposal_id"] = json!(r.id);
        item["submitted"] = item["created"].take();
        publish(db, user, current + 1, now, item)?;
        reply["version"] = json!(current + 1);
    } else if let Some(reason) = &r.reason {
        // Beside the proposal, so databases and older servers need no change.
        item["decision_reason"] = json!(reason);
        db.execute(
            "UPDATE proposals SET body=?1 WHERE id=?2",
            params![item.to_string(), r.id],
        )
        .checked()?;
    }
    db.execute(
        "UPDATE proposals SET status=?1,reviewer=?2 WHERE id=?3",
        params![if r.approve { "approved" } else { "rejected" }, user, r.id],
    )
    .checked()?;
    db.execute("DELETE FROM proposals WHERE status!='pending' AND id NOT IN (SELECT id FROM proposals WHERE status!='pending' ORDER BY id DESC LIMIT 128)",[]).checked()?;
    Ok(reply)
}
fn rollback(db: &Connection, user: &str, now: i64, r: &Rollback) -> Result<Value> {
    label(&r.source)?;
    let current = latest(db, &r.source)?;
    if current != r.expected || r.version >= current {
        return Err(CONFLICT.into());
    }
    let body: String = db
        .query_row(
            "SELECT body FROM published WHERE source=?1 AND version=?2",
            params![r.source, r.version],
            |r| r.get(0),
        )
        .optional()
        .checked()?
        .ok_or("Revision not found.")?;
    let mut item: Value = serde_json::from_str(&body).map_err(|_| "Invalid stored revision.")?;
    // A restore is a new decision. The old author and sample measurements
    // do not describe this change.
    let profile: Profile =
        serde_json::from_value(item["profile"].take()).map_err(|_| "Invalid stored profile.")?;
    let item = json!({"author":user,"base":current,"source":r.source,
        "reason":format!("Restore version {}",r.version),"restored_from":r.version,
        "profile":profile,"changes":schema_diff(db,&r.source,current,&profile)?});
    publish(db, user, current + 1, now, item)?;
    Ok(json!({"ok":true,"version":current+1}))
}
fn project_id(db: &Connection) -> Result<String> {
    db.query_row("SELECT project_id FROM team_identity WHERE id=1", [], |r| {
        r.get(0)
    })
    .checked()
}

#[path = "catalog.rs"]
mod catalog;

impl Store {
    pub fn team(project: &str) -> Result<Self> {
        label(project)?;
        let s = Self::open_at(&files::home()?.join("teams"), project)?;
        s.db.execute_batch("CREATE TABLE IF NOT EXISTS members(name TEXT PRIMARY KEY, role TEXT NOT NULL, digest BLOB UNIQUE NOT NULL) STRICT;
          CREATE TABLE IF NOT EXISTS proposals(id INTEGER PRIMARY KEY AUTOINCREMENT, body TEXT NOT NULL,status TEXT NOT NULL,reviewer TEXT NOT NULL) STRICT;
          CREATE TABLE IF NOT EXISTS published(source TEXT NOT NULL,version INTEGER NOT NULL,body TEXT NOT NULL, PRIMARY KEY(source,version)) STRICT;").checked()?;
        // Serialize first open, including upgrades from databases without an identity.
        // Once it exists the identity never changes, so later opens need no lock.
        if !s.db.table_exists(None, c"team_identity").checked()? {
            s.write(|tx| {
                if !tx.table_exists(None, c"team_identity").checked()? {
                    tx.execute_batch("CREATE TABLE team_identity(id INTEGER PRIMARY KEY CHECK(id=1), project_id TEXT UNIQUE NOT NULL) STRICT;
                    INSERT INTO team_identity VALUES(1,lower(hex(randomblob(16))));
                    CREATE TRIGGER immutable_identity BEFORE UPDATE ON team_identity BEGIN SELECT raise(ABORT,'immutable identity'); END;
                    CREATE TRIGGER retain_identity BEFORE DELETE ON team_identity BEGIN SELECT raise(ABORT,'immutable identity'); END;").checked()?;
                }
                project_id(tx)
            })?;
        }
        Ok(s)
    }
    pub fn project_id(&self) -> Result<String> {
        project_id(&self.db)
    }
    pub fn grant(&self, name: &str, role: &str) -> Result<String> {
        label(name)?;
        if !matches!(role, "reader" | "writer" | "reviewer" | "admin") {
            return Err("Unknown team role.".into());
        }
        let mut bytes = [0u8; 32];
        OsRng
            .try_fill_bytes(&mut bytes)
            .map_err(|_| "Cannot generate a token.")?;
        let token: String = bytes.iter().map(|n| format!("{n:02x}")).collect();
        self.db.execute("INSERT INTO members VALUES(?1,?2,?3) ON CONFLICT(name) DO UPDATE SET role=excluded.role,digest=excluded.digest",
             params![name, role, Sha256::digest(token.as_bytes()).to_vec()]).checked()?;
        Ok(token)
    }
    pub fn revoke(&self, name: &str) -> Result<()> {
        label(name)?;
        if self
            .db
            .execute("DELETE FROM members WHERE name=?1", [name])
            .checked()?
            == 0
        {
            return Err("Unknown member.".into());
        }
        Ok(())
    }
    pub fn team_request(
        &self,
        project: &str,
        token: &str,
        expected_user: Option<&str>,
        route: &str,
        bytes: &[u8],
    ) -> Result<Value> {
        let now = self.now()?;
        let serve = |tx: &Connection| {
            let (user, role): (String, String) = tx
                .query_row(
                    "SELECT name,role FROM members WHERE digest=?1",
                    [Sha256::digest(token.as_bytes()).to_vec()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()
                .checked()?
                .ok_or("Invalid team token.")?;
            if expected_user.is_some_and(|expected| expected != user) {
                return Err("Invalid team token.".into());
            }
            let reviewer = matches!(role.as_str(), "admin" | "reviewer");
            match route {
                "state" | "published" | "catalog" | "fetch" => {
                    catalog::read(tx, project, &user, &role, route, bytes)
                }
                "trend" => super::trend::read(tx, now, bytes, false),
                "usage" => super::usage::overview(tx, project, &user, &role, bytes),
                "report" => super::usage::receive(tx, &user, now, bytes),
                "propose" if matches!(role.as_str(), "admin" | "writer") => {
                    propose(tx, &user, now, &parse(bytes)?)
                }
                "review" if reviewer => review(tx, &user, now, &parse(bytes)?),
                "rollback" if reviewer => rollback(tx, &user, now, &parse(bytes)?),
                _ => Err(DENIED.into()),
            }
        };
        // A read checks the token and reads the data in one snapshot. It takes no
        // write lock, so it neither waits for a writer nor makes other readers wait.
        if matches!(
            route,
            "state" | "published" | "catalog" | "fetch" | "trend" | "usage"
        ) {
            let tx = self.db.unchecked_transaction().checked()?;
            let result = serve(&tx)?;
            tx.commit().checked()?;
            return Ok(result);
        }
        let result = self.write(|tx| serve(tx))?;
        self.restart_log();
        Ok(result)
    }

    /// SQLite starts its log file again only at a moment when nobody reads from it. With
    /// readers that always overlap there is no such moment, and every write makes the file
    /// longer. Past the size it is kept at anyway, wait for the readers and empty it.
    fn restart_log(&self) {
        const KEPT: u64 = 8 * 1024 * 1024;
        let long = self
            .db
            .path()
            .and_then(|path| std::fs::metadata(format!("{path}-wal")).ok())
            .is_some_and(|log| log.len() > KEPT);
        if long {
            // The write is already saved. A busy database only puts this off until the next one.
            let _ = self
                .db
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        }
    }
    /// Read the author's edit and its starting team revision together. A newer
    /// publication must not silently turn stale local work into a fresh proposal.
    pub fn proposal_profile(
        &self,
        project: &str,
        project_id: &str,
        source: &str,
    ) -> Result<(Profile, Option<i64>, bool)> {
        label(source)?;
        self.write(|tx| {
            let local = self
                .recent(source, 1)?
                .pop()
                .ok_or("Create the local source profile first.")?;
            super::enrollment::verify(tx, project, project_id)?;
            let base = tx
                .query_row(
                    "SELECT remote FROM team_links WHERE source=?1",
                    [source],
                    |r| r.get(0),
                )
                .optional()
                .checked()?;
            let note = local.provenance;
            let authored =
                note.is_some_and(|value| value["agent"].is_string() && value["project"].is_null());
            Ok((local.profile, base, authored))
        })
    }
    pub fn adopt(
        &self,
        project: &str,
        project_id: &str,
        revision: &crate::Revision,
        expected: Option<i64>,
        pin: bool,
    ) -> Result<Value> {
        self.write(|tx| {
            super::enrollment::verify(tx, project, project_id)?;
            install(self, tx, project, project_id, revision, expected, pin)
        })
    }

    // Validate the identity under the same lock as all installations on
    // this page. Never hold the write lock while fetching another page.
    pub fn adopt_page(
        &self,
        project: &str,
        project_id: &str,
        revisions: &[crate::Revision],
    ) -> Result<Vec<Value>> {
        label(project)?;
        self.write(|tx| {
            super::enrollment::verify(tx, project, project_id)?;
            revisions
                .iter()
                .map(|revision| install(self, tx, project, project_id, revision, None, false))
                .collect()
        })
    }
}

fn install(
    store: &Store,
    tx: &Connection,
    project: &str,
    project_id: &str,
    revision: &crate::Revision,
    expected: Option<i64>,
    pin: bool,
) -> Result<Value> {
    label(project)?;
    let source = &revision.source;
    let remote = revision.version;
    label(source)?;
    if remote <= 0 {
        return Err("Invalid remote version.".into());
    }
    let current: i64 = tx
        .query_row(
            "SELECT coalesce(max(version),0) FROM revisions WHERE source=?1",
            [source],
            |r| r.get(0),
        )
        .checked()?;
    let link: Option<(String, i64, i64, bool)> = tx
        .query_row(
            "SELECT project,remote,local,pinned FROM team_links WHERE source=?1",
            [source],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()
        .checked()?;
    let mut origin = revision.origin(project);
    origin["project_id"] = json!(project_id);
    let result = |status: &str, version: i64| json!({"source":source,"status":status,"local":version,"team":remote});
    // A skipped rule stays personal until its owner says otherwise.
    let personal = || {
        let mut row = result("personal", current);
        row["replace_with"] = json!(format!("lyot team sync {source} --expected {current}"));
        row
    };
    // The team approved exactly the rule that is here, often because its author
    // proposed it. Following it changes no view, and later versions arrive.
    let agreed = link
        .as_ref()
        .is_none_or(|(team, v, _, pinned)| team == project && *v < remote && !pinned)
        && store.recent(source, 1)?.first().map(|n| &n.profile) == Some(&revision.profile);
    if let Some(n) = expected {
        if n != current {
            return Err(CONFLICT.into());
        }
    } else if current != 0 && !agreed {
        let Some((team, v, local, pinned)) = link else {
            return Ok(personal());
        };
        // Undoing an edit brings back the rule that sync installed. Compare
        // with that one, so the source follows the team again.
        let versions = if local == current {
            store.recent(source, 1)?
        } else {
            store.versions(source)?
        };
        let installed = versions.iter().find(|n| n.version == local);
        let edited = installed.map(|n| &n.profile) != versions.first().map(|n| &n.profile);
        if team != project || edited {
            return Ok(personal());
        }
        if pinned {
            return Ok(result("pinned", current));
        }
        if v >= remote && !pin {
            // A backup can rewind the same project and reuse a revision number.
            // Read the rule and its attribution under this adoption transaction.
            if v == remote
                && installed.is_some_and(|saved| {
                    saved.profile == revision.profile
                        && saved.provenance.clone().is_some_and(|mut note| {
                            if let Some(fields) = note.as_object_mut() {
                                fields.remove("base");
                                fields.remove("changes");
                            }
                            note == origin
                        })
                })
            {
                return Ok(result("unchanged", current));
            }
            return Err(format!(
                "Team revision conflict for {source}. Linked version {v}, server version {remote}. Local rule preserved. Verify the server and review both rules before using lyot team sync {source} --expected {current}."
            ));
        }
    }
    let saved = profiles::append(
        tx,
        source,
        &revision.profile,
        current,
        Some(current),
        Some(origin),
    )?;
    tx.execute("INSERT OR REPLACE INTO team_links(source,project,remote,local,pinned,project_id,synced) VALUES(?1,?2,?3,?4,?5,?6,unixepoch())",params![source,project,remote,saved.version,pin,project_id]).checked()?;
    Ok(result(
        if pin {
            "installed and pinned"
        } else {
            "installed"
        },
        saved.version,
    ))
}
