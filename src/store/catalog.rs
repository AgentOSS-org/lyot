//! Authenticated reads, including the legacy unpaged API for small projects.
use super::{Checked, Result, label, parse, project_id};
use rusqlite::{Connection, Params, params};
use serde::Deserialize;
use serde_json::{Value, json};

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Page {
    #[serde(default)]
    q: String,
    #[serde(default)]
    offset: i64,
    limit: Option<u32>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Fetch {
    Proposal {
        proposal: i64,
    },
    Revision {
        source: String,
        version: Option<i64>,
    },
    Latest {
        after: String,
        #[serde(default)]
        summary: bool,
    },
}

fn proposals(db: &Connection, id: Option<i64>) -> Result<Vec<Value>> {
    let mut stmt = db.prepare(
        "SELECT id,body,status,reviewer FROM proposals WHERE ?1 IS NULL OR id=?1 ORDER BY id DESC"
    ).checked()?;
    let mut rows = stmt.query([id]).checked()?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().checked()? {
        let mut item: Value = serde_json::from_str(&row.get::<_, String>(1).checked()?)
            .map_err(|_| "Invalid proposal.")?;
        item["id"] = json!(row.get::<_, i64>(0).checked()?);
        item["status"] = json!(row.get::<_, String>(2).checked()?);
        item["reviewer"] = json!(row.get::<_, String>(3).checked()?);
        items.push(item);
    }
    Ok(items)
}

fn revisions(db: &Connection, sql: &str, args: impl Params) -> Result<Value> {
    let mut stmt = db.prepare(sql).checked()?;
    let mut rows = stmt.query(args).checked()?;
    let mut items = Vec::new();
    while let Some(row) = rows.next().checked()? {
        items.push(
            serde_json::from_str(&row.get::<_, String>(0).checked()?)
                .map_err(|_| "Invalid revision.")?,
        );
    }
    Ok(Value::Array(items))
}

fn catalog(db: &Connection, result: &mut Value, page: &Page) -> Result<()> {
    let limit = page.limit.unwrap_or(25);
    if !(1..=100).contains(&limit) || page.offset < 0 || page.q.len() > 96 {
        return Err("Use a limit of 1 to 100, a valid offset and up to 96 query bytes.".into());
    }
    // Source labels are ASCII. instr treats underscores and percent signs literally.
    let count: i64 = db
        .query_row(
            "SELECT count(DISTINCT source) FROM published WHERE instr(lower(source),lower(?1))>0",
            [&page.q],
            |r| r.get(0),
        )
        .checked()?;
    result["total"] = json!(count);
    result["limit"] = json!(limit);
    result["offset"] = json!(page.offset);
    result["revisions"] = revisions(
        db,
        "WITH page AS (SELECT DISTINCT source FROM published
            WHERE instr(lower(source),lower(?1))>0 ORDER BY source LIMIT ?2 OFFSET ?3)
         SELECT body FROM page JOIN published USING(source) ORDER BY source,version DESC",
        params![page.q, limit, page.offset],
    )?;
    result["proposals"] = Value::Array(proposals(db, None)?);
    result["heads"] = revisions(db,
        "WITH referenced AS (SELECT DISTINCT json_extract(body,'$.source') AS source FROM proposals)
         SELECT body FROM referenced AS ref JOIN published AS p ON p.source=ref.source
         WHERE p.version=(SELECT max(version) FROM published WHERE source=ref.source)
         ORDER BY p.source", [])?;
    Ok(())
}

fn fetch(db: &Connection, result: &mut Value, query: Fetch) -> Result<()> {
    match query {
        Fetch::Proposal { proposal } => {
            result["proposals"] = Value::Array(proposals(db, Some(proposal))?);
        }
        Fetch::Revision { source, version } => {
            label(&source)?;
            result["revisions"] = revisions(
                db,
                "SELECT json_remove(body,'$.changes') FROM published
                 WHERE source=?1 AND (?2 IS NULL OR version=?2) ORDER BY version DESC LIMIT 1",
                params![source, version],
            )?;
        }
        Fetch::Latest { after, summary } => {
            if !after.is_empty() {
                label(&after)?;
            }
            // Seek past the previous source, then read only the latest version
            // from each group. Status and join need no profiles or diffs.
            let sql = if summary {
                "SELECT json_object('source',source,'version',max(version)) FROM published
                 WHERE source>?1 GROUP BY source ORDER BY source LIMIT 256"
            } else {
                "WITH page AS (SELECT source,max(version) AS version FROM published
                    WHERE source>?1 GROUP BY source ORDER BY source LIMIT 256)
                 SELECT json_remove(body,'$.changes') FROM page JOIN published USING(source,version)
                 ORDER BY source"
            };
            result["revisions"] = revisions(db, sql, [after])?;
        }
    }
    Ok(())
}

pub(super) fn read(
    db: &Connection,
    project: &str,
    user: &str,
    role: &str,
    route: &str,
    bytes: &[u8],
) -> Result<Value> {
    let mut result =
        json!({"project":project,"project_id":project_id(db)?,"user":user,"role":role});
    match route {
        "catalog" => catalog(db, &mut result, &parse(bytes)?)?,
        "fetch" => fetch(db, &mut result, parse(bytes)?)?,
        _ => {
            // Preserve the full snapshot and ordering for legacy projects.
            // For larger projects state exposes the first catalog page. Older
            // sync clients cannot detect truncation, so fail that read clearly.
            let large: bool = db
                .query_row(
                    "SELECT EXISTS(SELECT source FROM published GROUP BY source LIMIT 1 OFFSET 64)",
                    [],
                    |r| r.get(0),
                )
                .checked()?;
            if large {
                if route == "published" {
                    return Err("Upgrade the team client for paginated sync.".into());
                }
                catalog(db, &mut result, &Page::default())?;
                return Ok(result);
            }
            result["proposals"] = if route == "state" {
                Value::Array(proposals(db, None)?)
            } else {
                json!([])
            };
            result["revisions"] = revisions(
                db,
                if route == "state" {
                    "SELECT body FROM published ORDER BY rowid DESC"
                } else {
                    "SELECT json_remove(body,'$.changes') FROM published ORDER BY rowid DESC"
                },
                [],
            )?;
        }
    }
    Ok(result)
}
