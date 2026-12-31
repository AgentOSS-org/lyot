//! Explicit local simulation. No tool execution, file references from records,
//! workspace mutations, or transcript-derived strings in the report.
use crate::{
    engine,
    harnesses::{
        card::{self, Kept},
        guard,
    },
    store, terminal, usage,
};
use rusqlite::Connection;
use serde_json::{Value, json};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashSet},
    env,
    fmt::Write,
    fs,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_LINE: u32 = 8 * 1024 * 1024;
const RUN_ID: &str = "1a2b3c4d5e6f7890";

#[derive(Debug, clap::Args)]
pub struct Options {
    /// Choose a local transcript store.
    #[arg(long,default_value="all",value_parser=["all","claude","codex","opencode","cursor"])]
    agent: String,
    /// Include today and preceding UTC days.
    #[arg(long,default_value_t=7,value_parser=clap::value_parser!(u32).range(1..))]
    days: u32,
    /// Include projects outside the current working directory.
    #[arg(long)]
    all: bool,
}

#[derive(Default)]
struct Totals {
    payloads: usize,
    input: i64,
    card: i64,
}

impl Totals {
    fn add(&mut self, input: i64, card: i64) {
        self.payloads += 1;
        self.input += input;
        self.card += card;
    }

    fn report(&self) -> Value {
        json!({"payloads":self.payloads,"input_tokens":self.input,"card_tokens":self.card,
            "recoverable_tokens":self.input-self.card,"reduction":usage::reduction(self.input,self.card)})
    }
}

struct Scan {
    project: Option<PathBuf>,
    since: i64,
    now: i64,
    dates: Connection,
    sessions: HashSet<(String, String)>,
    calls: HashSet<(String, String)>,
    outputs: usize,
    skipped: usize,
    unreadable: usize,
    formats: BTreeMap<&'static str, Totals>,
    total: Totals,
}

fn location(key: &str, fallback: PathBuf) -> PathBuf {
    env::var_os(key)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or(fallback)
}

impl Options {
    /// Whether somebody typed only `lyot discover`, which older versions read as a saved filter.
    pub fn bare(&self) -> bool {
        self.agent == "all" && self.days == 7 && !self.all
    }

    pub fn run(&self, machine: bool) -> Result<String, String> {
        let home = env::home_dir()
            .filter(|p| p.is_absolute())
            .ok_or("Set an absolute home directory for local discovery.")?;
        let cwd = env::current_dir().map_err(|_| "Cannot determine the current project.")?;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .ok_or("Check the system clock.")?;
        let mut scan = Scan {
            project: (!self.all).then_some(cwd),
            since: (now / 86400 + 1 - i64::from(self.days)) * 86400,
            now,
            dates: Connection::open_in_memory()
                .map_err(|_| "Unable to interpret session timestamps.")?,
            sessions: HashSet::new(),
            calls: HashSet::new(),
            outputs: 0,
            skipped: 0,
            unreadable: 0,
            formats: BTreeMap::new(),
            total: Totals::default(),
        };
        let wants = |agent: &str| self.agent == "all" || self.agent == agent;
        if wants("claude") {
            scan.files(
                "claude",
                &location("CLAUDE_CONFIG_DIR", home.join(".claude")).join("projects"),
                7,
            );
        }
        if wants("codex") {
            scan.files(
                "codex",
                &location("CODEX_HOME", home.join(".codex")).join("sessions"),
                6,
            );
        }
        if wants("cursor") {
            let config = if cfg!(target_os = "macos") {
                home.join("Library/Application Support")
            } else if cfg!(windows) {
                location("APPDATA", home.join("AppData/Roaming"))
            } else {
                location("XDG_CONFIG_HOME", home.join(".config"))
            };
            scan.database(
                "cursor",
                &config.join("Cursor/User/globalStorage/state.vscdb"),
            );
            scan.files("cursor", &home.join(".cursor/projects"), 6);
        }
        if wants("opencode") {
            let dir = location("XDG_DATA_HOME", home.join(".local/share")).join("opencode");
            scan.database("opencode", &dir.join("opencode.db"));
        }
        scan.report(self, machine)
    }
}

fn seconds(n: i64) -> i64 {
    if n >= 1_000_000_000_000 { n / 1000 } else { n }
}

impl Scan {
    fn report(&self, opts: &Options, machine: bool) -> Result<String, String> {
        let scope = if opts.all {
            "all projects"
        } else {
            "current project"
        };
        let agent = if opts.agent == "all" {
            ["claude", "codex", "opencode", "cursor"]
                .into_iter()
                .find(|candidate| self.sessions.iter().any(|(a, _)| a == candidate))
                .unwrap_or("claude")
        } else {
            &opts.agent
        };
        let next = format!("lyot init -g --agent {agent}");
        let sessions = self.sessions.len();
        let total = &self.total;
        let basis =
            "Simulated first view with o200k_base and a sample run ID. Follow-ups cost extra.";
        if machine {
            let mut result = total.report();
            let formats: BTreeMap<_, _> =
                self.formats.iter().map(|(k, v)| (*k, v.report())).collect();
            result["by_format"] = json!(formats);
            result["sessions"] = json!(sessions);
            result["tool_calls"] = json!(self.outputs);
            result["skipped"] = json!(self.skipped);
            result["unreadable"] = json!(self.unreadable);
            result["agent"] = json!(opts.agent);
            result["scope"] = json!(scope);
            result["days"] = json!(opts.days);
            result["min_tokens"] = json!(guard::MIN_TOKENS);
            result["basis"] = json!(basis);
            result["sqlite_scope"] = json!("Checkpointed data only");
            result["next"] = json!(next);
            return crate::encoded(&result, true);
        }
        let mut out = format!(
            "{} · {scope} · {} days UTC · local read-only scan\n{sessions} sessions · {} tool calls · {} large results · {} skipped · {} unreadable\n",
            opts.agent, opts.days, self.outputs, total.payloads, self.skipped, self.unreadable
        );
        if total.payloads == 0 {
            out.push_str("\nNo complete eligible results found. Try lyot demo.\n");
        } else {
            let rows = self
                .formats
                .iter()
                .map(|(&k, t)| (k, t))
                .chain([("Total", total)])
                .map(|(k, t)| {
                    vec![
                        k.into(),
                        t.payloads.to_string(),
                        terminal::commas(t.input),
                        terminal::commas(t.card),
                        usage::reduction(t.input, t.card),
                    ]
                })
                .collect::<Vec<_>>();
            let _ = writeln!(
                out,
                "\n{}\n\nUp to {} fewer first-view tokens.",
                terminal::table(["FORMAT", "RESULTS", "RAW", "CARD", "REDUCTION"], &rows),
                terminal::commas(total.input - total.card)
            );
        }
        let _ = write!(
            out,
            "{basis}\nSQLite scans cover checkpointed data. Usage unchanged. Nothing sent.\n\nNext  {next}"
        );
        Ok(out)
    }

    fn recent(&self, time: &Value, fallback: i64) -> bool {
        // SQLite handles fractional seconds and UTC offsets without another
        // dependency. No transcript is sent to an on-disk database.
        let at = match time {
            Value::Null => fallback,
            Value::String(s) => self
                .dates
                .prepare_cached("SELECT unixepoch(?1)")
                .ok()
                .and_then(|mut stmt| stmt.query_row([s], |r| r.get(0)).ok())
                .unwrap_or(-1),
            _ => time.as_i64().map(seconds).unwrap_or(-1),
        };
        (self.since..=self.now).contains(&at)
    }

    fn matches(&self, cwd: Option<&str>) -> bool {
        self.project.as_ref().is_none_or(|project| {
            cwd.is_some_and(|path| {
                Path::new(path) == project
                    || cfg!(windows) && project.to_str().is_some_and(|p| folder(p) == folder(path))
            })
        })
    }

    fn result(&mut self, agent: &str, id: &Value, output: &Value, valid: bool) {
        if let Some(id) = id.as_str().filter(|v| !v.is_empty())
            && !self.calls.insert((agent.into(), id.into()))
        {
            self.skipped += 1;
            return;
        }
        self.outputs += 1;
        if !valid || !content(output).is_some_and(|s| self.measure(agent, &s)) {
            self.skipped += 1;
        }
    }

    fn measure(&mut self, agent: &str, text: &str) -> bool {
        let text = if agent == "codex" {
            if text.starts_with("Chunk ID:")
                || text.starts_with("Exit code:")
                || text.starts_with("Wall time:")
            {
                let Some((head, body)) = text.split_once("\nOutput:\n") else {
                    return false;
                };
                if head.contains("Exit code:") && !head.lines().any(|l| l == "Exit code: 0") {
                    return false;
                }
                body
            } else {
                text
            }
        } else {
            text
        };
        let min = guard::MIN_TOKENS as usize;
        if !(min..=store::KEPT_IN_HOOK).contains(&text.len())
            || !engine::looks_structured_for_hook(text)
            || text.contains(card::FIRST)
            || text.contains("tokens truncated")
            || text.contains("<persisted-output>")
        {
            return false;
        }
        let Ok(costs) = engine::costs_at(text, None) else {
            return false;
        };
        if costs.input_tokens < min {
            return false;
        }
        let card = card::draw(&costs, text, Kept::Run(RUN_ID, guard::CACHE_HOURS, None));
        let Ok(tokens) = engine::tokens(&card, "o200k_base") else {
            return false;
        };
        if tokens >= costs.input_tokens {
            return false;
        }
        let (Ok(input), Ok(card)) = (i64::try_from(costs.input_tokens), i64::try_from(tokens))
        else {
            return false;
        };
        self.formats
            .entry(costs.input_format.unwrap_or("JSON"))
            .or_default()
            .add(input, card);
        self.total.add(input, card);
        true
    }

    fn files(&mut self, agent: &str, dir: &Path, depth: u8) {
        if depth == 0 || !plain(dir) {
            return;
        }
        let Ok(entries) = fs::read_dir(dir) else {
            self.unreadable += 1;
            return;
        };
        for entry in entries {
            let Ok(entry) = entry else {
                self.unreadable += 1;
                continue;
            };
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                self.unreadable += 1;
                continue;
            };
            if kind.is_dir() {
                self.files(agent, &path, depth - 1);
            } else if kind.is_file()
                && path.extension().is_some_and(|e| e == "jsonl")
                && (agent != "cursor"
                    || path
                        .components()
                        .any(|c| c.as_os_str() == "agent-transcripts"))
                && self.jsonl(agent, &path).is_err()
            {
                self.unreadable += 1;
            }
        }
    }

    fn jsonl(&mut self, agent: &str, path: &Path) -> std::io::Result<()> {
        let file = fs::File::open(path)?;
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Ok(());
        }
        let modified = meta
            .modified()?
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(0);
        if modified < self.since {
            return Ok(());
        }
        let mut input = BufReader::new(file);
        let mut session = path.to_string_lossy().into_owned();
        let mut cwd = None;
        let mut line = Vec::new();
        loop {
            line.clear();
            let size = input
                .by_ref()
                .take(u64::from(MAX_LINE) + 1)
                .read_until(b'\n', &mut line)?;
            if size == 0 {
                break;
            }
            if size > MAX_LINE as usize {
                if !line.ends_with(b"\n") {
                    input.skip_until(b'\n')?;
                }
                self.unreadable += 1;
                continue;
            }
            let Ok(v) = serde_json::from_slice::<Value>(&line) else {
                self.unreadable += 1;
                continue;
            };
            let p = &v["payload"];
            let record_id = if agent == "codex" && v["type"] == "session_meta" {
                p["id"].as_str()
            } else {
                v["sessionId"].as_str()
            };
            if let Some(id) = record_id
                && id != session
            {
                session = id.into();
                cwd = None;
            }
            if let Some(dir) = v["cwd"].as_str().or_else(|| p["cwd"].as_str()) {
                cwd = Some(dir.to_owned());
            }
            if !self.matches(cwd.as_deref()) || !self.recent(&v["timestamp"], modified) {
                continue;
            }
            self.sessions.insert((agent.to_owned(), session.clone()));
            if agent == "codex"
                && v["type"] == "response_item"
                && matches!(
                    p["type"].as_str(),
                    Some("function_call_output" | "custom_tool_call_output")
                )
            {
                self.result(
                    agent,
                    &p["call_id"],
                    &p["output"],
                    p["truncated"] != true && p["is_error"] != true,
                );
            } else if agent != "codex" {
                for block in v["message"]["content"].as_array().into_iter().flatten() {
                    if block["type"] == "tool_result" {
                        self.result(
                            agent,
                            &block["tool_use_id"],
                            &block["content"],
                            block["is_error"] != true
                                && block["truncated"] != true
                                && v["toolUseResult"]["interrupted"] != true,
                        );
                    }
                }
                if v["role"] == "tool" || v["message"]["role"] == "tool" {
                    let result = if v["role"] == "tool" {
                        &v
                    } else {
                        &v["message"]
                    };
                    self.result(
                        agent,
                        &result["tool_call_id"],
                        &result["content"],
                        result["truncated"] != true,
                    );
                }
            }
        }
        Ok(())
    }

    fn database(&mut self, agent: &str, path: &Path) {
        if !plain(path) || !path.is_file() {
            return;
        }
        let Ok(db) = store::readonly_snapshot(path) else {
            self.unreadable += 1;
            return;
        };
        let modified = path
            .metadata()
            .ok()
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or(0);
        let result = if agent == "opencode" {
            self.opencode(&db)
        } else {
            self.cursor(&db, modified)
        };
        if result.is_err() {
            self.unreadable += 1;
        }
    }

    fn opencode(&mut self, db: &Connection) -> rusqlite::Result<()> {
        // OpenCode 1.x and 2.x use distinct session and part tables.
        let mut known = false;
        for (sessions, parts) in [("session", "part"), ("session_v2", "session_part")] {
            if !db.table_exists(None, parts)? {
                continue;
            }
            known = true;
            let mut stmt = db.prepare(&format!(
                "SELECT p.session_id,s.directory,p.time_created,CAST(p.data AS TEXT)
                 FROM {parts} p JOIN {sessions} s ON s.id=p.session_id
                 WHERE length(CAST(p.data AS BLOB))<=?1 AND (?2 IS NULL OR s.directory=?2)"
            ))?;
            let mut rows = stmt.query(rusqlite::params![
                MAX_LINE,
                // On Windows one folder has many spellings, which only the check below knows.
                self.project
                    .as_ref()
                    .filter(|_| !cfg!(windows))
                    .and_then(|p| p.to_str())
            ])?;
            while let Some(row) = rows.next()? {
                let cwd: String = row.get(1)?;
                let created = seconds(row.get(2)?);
                if !self.matches(Some(&cwd)) || !(self.since..=self.now).contains(&created) {
                    continue;
                }
                self.sessions.insert(("opencode".into(), row.get(0)?));
                let Ok(part) =
                    serde_json::from_str::<Value>(row.get_ref(3)?.as_str().unwrap_or_default())
                else {
                    self.unreadable += 1;
                    continue;
                };
                if part["type"] != "tool" {
                    continue;
                }
                let state = &part["state"];
                let output = state.get("output").unwrap_or(&state["content"]);
                let valid = state["status"] == "completed"
                    && state["metadata"]["truncated"] != true
                    && state["truncated"] != true
                    && state["metadata"]["exit"].as_i64().is_none_or(|n| n == 0);
                self.result(
                    "opencode",
                    part.get("callID").unwrap_or(&part["id"]),
                    output,
                    valid,
                );
            }
        }
        if !known {
            return Err(rusqlite::Error::InvalidQuery);
        }
        Ok(())
    }

    fn cursor(&mut self, db: &Connection, modified: i64) -> rusqlite::Result<()> {
        let mut projects = HashSet::new();
        let mut stmt=db.prepare(
            "SELECT key,CAST(value AS TEXT) FROM cursorDiskKV WHERE key GLOB ?1 AND length(CAST(value AS BLOB))<=?2"
        )?;
        // Read headers first so tool bubbles without their own cwd stay scoped.
        for pattern in ["composerData:*", "bubbleId:*"] {
            let mut rows = stmt.query(rusqlite::params![pattern, MAX_LINE])?;
            while let Some(row) = rows.next()? {
                let key: String = row.get(0)?;
                let Some(id) = key.split(':').nth(1) else {
                    continue;
                };
                if key.starts_with("bubbleId:") && self.project.is_some() && !projects.contains(id)
                {
                    continue;
                }
                let Ok(data) =
                    serde_json::from_str::<Value>(row.get_ref(1)?.as_str().unwrap_or_default())
                else {
                    self.unreadable += 1;
                    continue;
                };
                if key.starts_with("composerData:") {
                    let uri = &data["workspaceIdentifier"]["uri"];
                    let cwd = uri["fsPath"]
                        .as_str()
                        .or_else(|| uri["path"].as_str())
                        .or_else(|| uri.as_str().and_then(|s| s.strip_prefix("file://")))
                        .or_else(|| data["trackedGitRepos"][0]["repoPath"].as_str());
                    if !self.matches(cwd) {
                        continue;
                    }
                    projects.insert(id.to_owned());
                    for bubble in data["conversation"].as_array().into_iter().flatten() {
                        self.bubble(id, bubble, modified);
                    }
                } else {
                    self.bubble(id, &data, modified);
                }
            }
        }
        Ok(())
    }

    fn bubble(&mut self, id: &str, bubble: &Value, modified: i64) {
        let time = bubble
            .get("createdAt")
            .unwrap_or(&bubble["timingInfo"]["clientStartTime"]);
        if !self.recent(time, modified) {
            return;
        }
        self.sessions.insert(("cursor".into(), id.into()));
        let tool = &bubble["toolFormerData"];
        if !tool.is_object() {
            return;
        }
        let result = &tool["result"];
        // Cursor may JSON-encode the terminal envelope inside the bubble.
        let decoded = result
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok());
        let envelope = decoded.as_ref().unwrap_or(result);
        let valid = tool["status"] == "completed"
            && envelope["truncated"] != true
            && envelope["rejected"] != true
            && envelope
                .get("exitCodeV2")
                .or_else(|| envelope.get("exitCode"))
                .and_then(Value::as_i64)
                .is_none_or(|n| n == 0);
        self.result(
            "cursor",
            &tool["toolCallId"],
            envelope.get("output").unwrap_or(result),
            valid,
        );
    }
}

/// One spelling for a folder on Windows. Agents write `C:\x`, `c:/x` and `/c:/x` for the same one.
fn folder(path: &str) -> String {
    let path = path.replace("%3A", ":").replace('/', "\\");
    let path = lyot::os::usual(&path);
    let path = match path.strip_prefix('\\') {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest,
        _ => &path,
    };
    path.trim_end_matches('\\').to_lowercase()
}

// Do not follow links in transcript trees. In particular a link to a named
// pipe must never cause discovery to block on an unrelated writer.
fn plain(path: &Path) -> bool {
    path.ancestors()
        .all(|p| p.symlink_metadata().is_ok_and(|m| !m.is_symlink()))
}

fn content(value: &Value) -> Option<Cow<'_, str>> {
    if let Some(s) = value.as_str() {
        return Some(Cow::Borrowed(s));
    }
    let blocks = value.as_array()?;
    let mut text = String::new();
    for block in blocks {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(block.as_str().or_else(|| block["text"].as_str())?);
    }
    Some(Cow::Owned(text))
}

#[cfg(test)]
mod tests {
    use super::folder;

    #[test]
    fn a_folder_on_windows_has_one_spelling() {
        for path in [
            r"C:\Code\App",
            r"c:\code\app\",
            r"\\?\C:\Code\App",
            "C:/Code/App",
            "/c:/Code/App",
            "/c%3A/Code/App",
        ] {
            assert_eq!(folder(path), r"c:\code\app", "{path}");
        }
        assert_eq!(folder(r"\\?\UNC\host\share\x"), folder("//host/share/x"));
        assert_ne!(folder(r"C:\Code\App"), folder(r"C:\Code\App2"));
    }
}
