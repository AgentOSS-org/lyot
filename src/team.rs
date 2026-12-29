//! The client only connects to loopback. Remote teams forward a port over SSH.
//! No network I/O on normal filters or replays.
use crate::{
    engine::{self, Profile},
    store::Store,
};
use clap::Subcommand;
use lyot::Revision;
use serde_json::{Value, json};
use std::{env, time::Duration};
mod connection;
pub(crate) use connection::Session;
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Verify a loopback service or SSH forward. Save the connection without syncing.
    #[command(
        after_help = "Options you leave out come from the environment, so this is enough if both are set:
  LYOT_PROJECT=builds LYOT_TEAM_TOKEN_FILE=/home/you/.lyot-token lyot team join"
    )]
    Join {
        /// Project to join. Defaults to LYOT_PROJECT, then to default.
        #[arg(long)]
        project: Option<String>,
        /// Defaults to LYOT_TEAM_PORT, then to 17731.
        #[arg(long,value_parser=clap::value_parser!(u16).range(1..))]
        port: Option<u16>,
        /// Absolute path to your private token file. Only the path is saved.
        /// Defaults to LYOT_TEAM_TOKEN_FILE.
        #[arg(long)]
        token_file: Option<String>,
        /// Require this operator-supplied project ID before sending credentials.
        #[arg(long)]
        project_id: Option<String>,
    },
    /// Show account, project identity, workspace, personal edits and pins.
    Status {
        /// Skip this many profiles in source order.
        #[arg(long, default_value_t = 0)]
        offset: u32,
        /// Maximum profiles to display.
        #[arg(long,default_value_t=25,value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Forget this workspace's connection. Keep profiles, history and the external token file.
    Leave,
    /// List team members' proposals and approved versions.
    #[command(
        after_help = "Check project, user and role first. Use proposals[].id for preview and approval.
Use revisions[].version for --base, published previews and rollback."
    )]
    State {
        /// Match a substring of the published source name.
        #[arg(long, default_value = "")]
        query: String,
        /// Skip this many matching sources.
        #[arg(long, default_value_t = 0)]
        offset: u32,
        /// Include all retained versions for this many matching sources.
        #[arg(long,default_value_t=25,value_parser=clap::value_parser!(u32).range(1..=100))]
        limit: u32,
    },
    /// Inspect aggregate team usage.
    Usage(crate::usage::Options),
    /// Share changed usage counts for one enrolled source or all changed sources.
    #[command(
        after_help = "All members can see source labels, calls and original and filtered token counts.
After a server restore, verify membership and consent first. To resend one source:
  lyot team report ci.checks --reconcile
Only retained counters for this joined account and workspace can be recovered.
Daily detail expires after 90 UTC days. Retry the same command after interruption."
    )]
    Report {
        /// Restrict the report to this exact source.
        source: Option<String>,
        /// Resend retained totals and days for SOURCE, including acknowledged counts.
        #[arg(long, requires = "source")]
        reconcile: bool,
        /// Resend retained totals and days for every enrolled source, even if never sent.
        #[arg(long, conflicts_with_all = ["source", "reconcile"])]
        reconcile_all: bool,
    },
    /// Propose a local profile. --measure reads stdin locally for token counts.
    #[command(
        after_help = "Start with lyot profile show SOURCE in the author's workspace.
  lyot team propose ci.checks --agent triage --reason 'Include run IDs' --measure < examples/checks.json
Give the returned id to a different reviewer for lyot team preview."
    )]
    Propose {
        source: String,
        /// Self-reported label (or LYOT_AGENT). The service records your account separately.
        #[arg(long)]
        agent: Option<String>,
        /// A short explanation shared with all project members.
        #[arg(long)]
        reason: String,
        /// Add input and output token counts measured from local stdin.
        #[arg(long)]
        measure: bool,
        /// Use this remote base after reconciling changes.
        #[arg(long)]
        base: Option<i64>,
    },
    /// Inspect one proposal's rule changes, account, agent, reason and counts.
    Diff { id: i64 },
    /// Publish someone else's pending proposal.
    #[command(
        after_help = "Preview the pending ID with lyot team preview SOURCE --proposal ID < sample.json.
Members receive the new revision through lyot team sync or watch."
    )]
    Approve { id: i64 },
    /// Reject someone else's pending proposal.
    Reject {
        id: i64,
        /// A short explanation shared with all project members.
        #[arg(long)]
        reason: Option<String>,
    },
    /// Restore an earlier published version as a new revision.
    #[command(
        after_help = "As a reviewer, check lyot team state and preview the older revision first.
  lyot team preview ci.checks --version 1 < examples/checks.json
  lyot team rollback ci.checks 1 --expected 2
This publishes revision 3. Members follow it on their next sync."
    )]
    Rollback {
        source: String,
        /// Older published revision to restore.
        version: i64,
        /// Current published revision from team state.
        #[arg(long)]
        expected: i64,
    },
    /// Install the latest approved rules, skipping private edits and pins.
    #[command(
        after_help = "If sync reports personal or pinned, inspect lyot profile show SOURCE.
Only to replace that local version, pass SOURCE --expected LOCAL_VERSION.
Use --version to pin. Omit it to resume following the latest approval."
    )]
    Sync {
        /// Sync one source. Omit for all published sources.
        source: Option<String>,
        /// Replace a personal view or unpin only at this exact local revision.
        #[arg(long, requires = "source")]
        expected: Option<i64>,
        /// Install and pin this remote revision instead of following the latest.
        #[arg(long, requires = "source")]
        version: Option<i64>,
    },
    /// Keep approved rules current in the foreground. Ctrl+C to stop.
    Watch {
        source: Option<String>,
        /// Polling interval in seconds, 10 to 86400.
        #[arg(long,default_value_t=300,value_parser=clap::value_parser!(u64).range(10..=86400))]
        seconds: u64,
        /// Report all enrolled source labels and usage counts for this workspace
        /// after each successful sync, even when watching one rule.
        #[arg(long)]
        report: bool,
    },
    /// Test a pending proposal or approved view locally without installing it.
    #[command(
        after_help = "Read one local JSON value from stdin. By default preview the latest approval.
  lyot team preview ci.checks --proposal 1 < examples/checks.json
Check lyot team state for pending IDs and published versions."
    )]
    Preview {
        source: String,
        /// Preview a published revision.
        #[arg(long, conflicts_with = "proposal")]
        version: Option<i64>,
        /// Preview a pending proposal by ID.
        #[arg(long)]
        proposal: Option<i64>,
    },
}
type Result<T> = std::result::Result<T, String>;

/// Explain the next safe read before retrying a rejected or uncertain write.
pub fn recovery(cmd: &Command, error: &str) -> Option<&'static str> {
    match error {
        "Create the local source profile first." => Some(
            "Check lyot profile list in this workspace. Start with lyot profile update --help.",
        ),
        "Pending proposal not found." => Some(
            "Check lyot team state for a pending ID matching this source. For an approval use --version.",
        ),
        "Published revision not found." => Some(
            "Check lyot team state for published versions. Preview pending work with lyot team preview SOURCE --proposal ID < sample.json.",
        ),
        _ if error.starts_with("Team (401)")
            || error.contains("team token")
            || error.contains("token file") =>
        {
            Some(
                "Use one current token. Set LYOT_TEAM_TOKEN_FILE to an absolute private file (0600) without symlinks.",
            )
        }
        _ if error.starts_with("Team (403)") => Some(
            "Check LYOT_PROJECT and your role in lyot team state. A different reviewer must decide proposals.",
        ),
        _ if error.ends_with("Proposal not found.") => {
            Some("Check lyot team state. Use an id from proposals with status pending.")
        }
        _ if error.starts_with("Team (400) Invalid request") => Some(
            "The service may be older than this client. Saved --where conditions and reject --reason need lyot-server 0.1.5 or newer.",
        ),
        _ if error.contains("conflict") => Some(match cmd {
            Command::Report { .. } => {
                "Stop reporting. Check for cloned or restored workspaces with the same reporting ID. Compare team usage before retrying."
            }
            Command::Sync { .. } | Command::Watch { .. } => {
                "Inspect lyot profile show SOURCE. Sync --expected requires the local version and replaces personal edits or pins."
            }
            Command::Propose { .. } => {
                "Read lyot team state and reconcile with the latest published profile before proposing with --base VERSION."
            }
            Command::Rollback { .. } => {
                "Check lyot team state. Restore an older published version with --expected set to the current published version."
            }
            _ => {
                "Check lyot team state for a pending proposal based on the latest published version."
            }
        }),
        _ if error.starts_with("Cannot reach")
            || error.starts_with("Failed to read a bounded response")
            || error.starts_with("Invalid team response")
            || error.starts_with("Team (5") =>
        {
            Some(
                "Check the listener or tunnel and LYOT_TEAM_PORT. Run lyot team state before repeating a write.",
            )
        }
        _ => None,
    }
}

// A new team configuration must never borrow a secret or a different
// endpoint from the previous namespace. Read just one family per command.
fn current_team() -> bool {
    [
        "LYOT_TEAM_PORT",
        "LYOT_PROJECT",
        "LYOT_TEAM_TOKEN",
        "LYOT_TEAM_TOKEN_FILE",
    ]
    .iter()
    .any(|key| env::var_os(key).is_some())
}
fn team_var(key: &str) -> Option<std::ffi::OsString> {
    let prefix = if current_team() { "LYOT" } else { "FIELDKEEP" };
    env::var_os(format!("{prefix}_{key}"))
}

fn credentials(file: Option<&str>) -> Result<String> {
    use lyot::os;
    use std::{io::Read, path::Path};
    if let Some(path) = file
        .map(std::ffi::OsString::from)
        .or_else(|| team_var("TEAM_TOKEN_FILE"))
    {
        if file.is_none() && team_var("TEAM_TOKEN").is_some() {
            return Err("Configure one team token source at a time.".into());
        }
        let err = "Use an absolute, owner-only token file without symlinks.";
        let path = Path::new(&path);
        if !path.is_absolute() {
            return Err(err.into());
        }
        let file = os::open_plain(path).map_err(|_| err)?;
        if !os::owner_only(&file) {
            return Err(err.into());
        }
        // 64 characters and a line ending, or twice that and a mark when
        // Windows PowerShell wrote the file.
        let mut data = Vec::new();
        file.take(135).read_to_end(&mut data).map_err(|_| err)?;
        let text = engine::text(data).filter(|t| t.len() <= 66).ok_or(err)?;
        return Ok(text.trim_end_matches(['\r', '\n']).to_string());
    }
    team_var("TEAM_TOKEN")
        .and_then(|s| s.into_string().ok())
        .ok_or_else(|| {
            "Set LYOT_TEAM_TOKEN_FILE to a private file containing your team token.".into()
        })
}
fn configured_port() -> Result<u16> {
    team_var("TEAM_PORT")
        .unwrap_or_else(|| "17731".into())
        .into_string()
        .map_err(|_| "Invalid LYOT_TEAM_PORT.")?
        .parse::<u16>()
        .ok()
        .filter(|n| *n != 0)
        .ok_or_else(|| "Invalid LYOT_TEAM_PORT.".into())
}
fn approved(rows: serde_json::Value) -> Result<Vec<Revision>> {
    let revisions: Vec<Revision> =
        serde_json::from_value(rows).map_err(|_| "Malformed team profiles.")?;
    for r in &revisions {
        if !crate::valid_name(&r.source) || r.version < 1 {
            return Err("Invalid remote profile.".into());
        }
        if !crate::valid_name(&r.author)
            || !crate::valid_name(&r.reviewer)
            || r.agent.as_deref().is_some_and(|v| !crate::valid_name(v))
            || r.reason.len() > 400
            || r.reason.chars().any(engine::unsafe_char)
        {
            return Err("Invalid team attribution.".into());
        }
        engine::validate(&r.profile)?;
    }
    Ok(revisions)
}
fn revision(session: &Session, source: &str, version: Option<i64>) -> Result<Option<Revision>> {
    let mut page = session.request("fetch", Some(json!({"source":source,"version":version})))?;
    let mut revisions = approved(page["revisions"].take())?;
    if revisions.len() > 1
        || revisions
            .first()
            .is_some_and(|r| r.source != source || version.is_some_and(|v| v != r.version))
    {
        return Err("Unexpected team revision.".into());
    }
    Ok(revisions.pop())
}
pub fn execute(cmd: &Command, workspace: &str, machine: bool) -> Result<String> {
    if let Command::Watch {
        source,
        seconds,
        report,
    } = cmd
    {
        use std::io::Write;
        let sync = Command::Sync {
            source: source.clone(),
            version: None,
            expected: None,
        };
        loop {
            match once(&sync, workspace, machine, *report) {
                Ok(line) => {
                    writeln!(std::io::stdout().lock(), "{line}").map_err(|_| "Output closed.")?;
                }
                Err(e) if e.starts_with("Cannot reach") || e.starts_with("Team (429)") => {
                    eprintln!("Team unavailable. Keeping local views until the next sync.");
                }
                Err(e) => return Err(e),
            }
            std::thread::sleep(Duration::from_secs(*seconds));
        }
    }
    once(cmd, workspace, machine, false)
}

// Sync visits every source but only retains the displayed rows.
#[derive(Default)]
struct ProfilePage {
    rows: Vec<Value>,
    counts: std::collections::BTreeMap<String, usize>,
    total: usize,
    offset: usize,
    limit: usize,
}
impl ProfilePage {
    fn new(cmd: &Command) -> Self {
        let (offset, limit) = match cmd {
            Command::Status { offset, limit } => (*offset as usize, *limit as usize),
            _ => (0, 25),
        };
        Self {
            offset,
            limit,
            ..Self::default()
        }
    }
    fn push(&mut self, row: Value) {
        let status = if let Some(status) = row["status"].as_str() {
            status
        } else if row["personal"] == true {
            "personal"
        } else if row["pinned"] == true {
            "pinned"
        } else if row["local"].is_null() {
            "available"
        } else if row.get("latest").is_none() {
            "unverified"
        } else if row["latest"] != row["team"] {
            "outdated"
        } else {
            "same_version"
        };
        *self.counts.entry(status.to_owned()).or_default() += 1;
        if self.total >= self.offset && self.rows.len() < self.limit {
            self.rows.push(row);
        }
        self.total += 1;
    }
    fn finish(self, mut data: Value) -> Value {
        if self.total > 25 || self.offset != 0 || self.limit != 25 {
            data["total"] = json!(self.total);
            data["summary"] = json!(self.counts);
            data["offset"] = json!(self.offset);
            data["limit"] = json!(self.limit);
            let next = self.offset + self.rows.len();
            let offset = if next < self.total { next } else { 0 };
            data["hint"] = json!(format!(
                "Inspect profiles with lyot team status --offset {offset} --limit {}",
                self.limit
            ));
        }
        data["profiles"] = Value::Array(self.rows);
        data
    }
}

/// A reviewer must see that a rule drops records, not only fields.
fn conditions(data: &mut Value, p: &Profile) {
    if !p.wheres.is_empty() {
        data["where"] = json!(p.wheres);
    }
}
fn shown(output: engine::Output, p: &Profile) -> String {
    use std::io::Write;
    let mut err = std::io::stderr().lock();
    if !p.wheres.is_empty() {
        let list: Vec<_> = p.wheres.iter().map(|w| engine::shell(w)).collect();
        let _ = writeln!(
            err,
            "Note: Keeps only records where {}.",
            list.join(" and ")
        );
    }
    for warning in &output.warnings {
        let _ = writeln!(err, "Note: {warning}");
    }
    output.text
}

fn status_page(cmd: &Command, mut profiles: Vec<Value>, data: Value) -> Value {
    profiles.sort_unstable_by(|a, b| a["source"].as_str().cmp(&b["source"].as_str()));
    let mut page = ProfilePage::new(cmd);
    for profile in profiles {
        page.push(profile);
    }
    page.finish(data)
}
fn once(cmd: &Command, workspace: &str, machine: bool, report: bool) -> Result<String> {
    let db = Store::open(workspace)?;
    if matches!(cmd, Command::Leave) {
        return crate::encoded(
            &json!({"workspace":workspace,"joined":false,"removed":db.leave()?,
            "kept":"Local profiles, team links, history and external token file remain. Environment credentials still work."}),
            machine,
        );
    }
    let saved = db.enrollment()?;
    if matches!(cmd, Command::Status { .. })
        && saved.is_none()
        && team_var("TEAM_TOKEN").is_none()
        && team_var("TEAM_TOKEN_FILE").is_none()
    {
        return crate::encoded(
            &status_page(
                cmd,
                db.team_profiles()?,
                json!({"workspace":workspace,"joined":false,"connection":"none"}),
            ),
            machine,
        );
    }
    let session = match Session::connect(&db, cmd, saved.as_ref()) {
        Err(e) if matches!(cmd, Command::Status { .. }) && e.starts_with("Cannot reach") => {
            if let Some(link) = saved {
                return crate::encoded(
                    &status_page(
                        cmd,
                        db.team_profiles()?,
                        json!({"workspace":workspace,"joined":true,"connection":"offline",
                    "project":link.project,"project_id":link.project_id,"port":link.port,
                    "last_verified_user":link.user,"role_at_join":link.role,
                    "message":"Membership unverified. Check your listener or SSH tunnel."}),
                    ),
                    machine,
                );
            }
            return Err(e);
        }
        result => result?,
    };
    let project = &session.project;
    let data = match cmd {
        Command::Join { .. } | Command::Status { .. } => {
            session.status(&db, cmd, workspace, saved.is_some())?
        }
        Command::Leave | Command::Watch { .. } => unreachable!(),
        Command::Usage(_) | Command::Report { .. } => {
            return crate::usage::team(&db, &session, cmd, machine);
        }
        Command::State {
            query,
            offset,
            limit,
        } => session.request(
            "catalog",
            Some(json!({"q":query,"offset":offset,"limit":limit})),
        )?,
        Command::Diff { id } => {
            let state = session.request("fetch", Some(json!({"proposal":id})))?;
            let item = state["proposals"]
                .as_array()
                .and_then(|v| v.iter().find(|p| p["id"] == *id))
                .ok_or("Proposal not found. Check lyot team state.")?;
            if !item["changes"].is_object() {
                return Err(
                    "No stored diff for this older proposal. Inspect lyot team state.".into(),
                );
            }
            let mut brief = json!({"project":project});
            for key in [
                "id",
                "source",
                "status",
                "base",
                "author",
                "agent",
                "reason",
                "created",
                "changes",
                "reviewer",
                "decision_reason",
                "base_tokens",
                "input_tokens",
                "output_tokens",
            ] {
                if !item[key].is_null() && item[key] != "" {
                    brief[key] = item[key].clone();
                }
            }
            if item["input_tokens"].is_number() {
                brief["tokenizer"] = item["profile"]["tokenizer"].clone();
            }
            brief
        }
        Command::Propose {
            source,
            reason,
            agent,
            measure,
            base,
        } => {
            let (p, linked, authored) = db.proposal_profile(project, &session.id, source)?;
            let agent = crate::agent_label(agent.as_deref())?;
            if authored && agent.is_none() {
                return Err("This local edit has agent provenance. Pass --agent LABEL to identify the proposing agent to the team.".into());
            }
            let known = base.or(linked);
            let published = if known.is_none() || (*measure && known != Some(0)) {
                revision(&session, source, None)?
            } else {
                None
            };
            let start = known.unwrap_or_else(|| published.as_ref().map_or(0, |r| r.version));
            let mut body = json!({"source":source,"profile":p,"reason":reason,"base":start});
            if let Some(name) = agent {
                body["agent"] = json!(name);
            }
            if *measure {
                let input = crate::read_input()?;
                let current = db.snapshot(source)?;
                if current.profile.as_ref().is_none_or(|row| row.profile != p) {
                    return Err(
                        "Profile conflict. Inspect the latest version before submitting.".into(),
                    );
                }
                let o = engine::guarded(&input, &p, current.guard.as_ref().map(|g| &g.shape))
                    .map_err(|e| engine::drifted(crate::explain(&input, &p, e), source))?;
                body["input_tokens"] = json!(o.input_tokens);
                body["output_tokens"] = json!(o.output_tokens);
                if let Some(prev) = published
                    && prev.version == start
                    && prev.profile.tokenizer == p.tokenizer
                    && let Ok(old) = engine::render(&input, &prev.profile)
                {
                    body["base_tokens"] = json!(old.output_tokens);
                }
            }
            let mut sent = session.request("propose", Some(body))?;
            conditions(&mut sent, &p);
            sent
        }
        Command::Approve { id } => {
            let mut done = session.request("review", Some(json!({"id":id,"approve":true})))?;
            // Servers before 0.1.6 only say that it worked.
            if done["proposal_id"].is_null() {
                done["proposal_id"] = json!(id);
            }
            done
        }
        Command::Reject { id, reason } => {
            let mut body = json!({"id":id,"approve":false});
            // Servers before 0.1.5 refuse the extra field, so send it only when used.
            if let Some(text) = reason {
                body["reason"] = json!(text);
            }
            session.request("review", Some(body))?
        }
        Command::Rollback {
            source,
            version,
            expected,
        } => session.request(
            "rollback",
            Some(json!({"source":source,"version":version,"expected":expected})),
        )?,
        Command::Preview {
            source,
            proposal: Some(id),
            ..
        } => {
            let state = session.request("fetch", Some(json!({"proposal":id})))?;
            let item = state["proposals"]
                .as_array()
                .and_then(|rows| {
                    rows.iter().find(|r| {
                        r["id"] == *id && r["source"] == *source && r["status"] == "pending"
                    })
                })
                .ok_or("Pending proposal not found.")?;
            let profile: Profile = serde_json::from_value(item["profile"].clone())
                .map_err(|_| "Invalid proposed profile.")?;
            engine::validate(&profile)?;
            let input = crate::read_input()?;
            let output = engine::render(&input, &profile)
                .map_err(|e| crate::explain(&input, &profile, e))?;
            if !machine {
                return Ok(shown(output, &profile));
            }
            let mut data = json!({"source":source,"proposal":id,"output":output});
            conditions(&mut data, &profile);
            data
        }
        Command::Preview {
            source, version, ..
        } => {
            let rev =
                revision(&session, source, *version)?.ok_or("Published revision not found.")?;
            let input = crate::read_input()?;
            let output = engine::render(&input, &rev.profile)
                .map_err(|e| crate::explain(&input, &rev.profile, e))?;
            if !machine {
                return Ok(shown(output, &rev.profile));
            }
            let mut data = json!({"source":source,"version":rev.version,"output":output});
            conditions(&mut data, &rev.profile);
            data
        }
        Command::Sync {
            source,
            expected,
            version,
        } => {
            let mut results = ProfilePage::new(cmd);
            if let Some(source) = source {
                let rev =
                    revision(&session, source, *version)?.ok_or("Published revision not found.")?;
                results.push(db.adopt(project, &session.id, &rev, *expected, version.is_some())?);
            } else {
                session.pages(false, |rows| {
                    for row in db.adopt_page(project, &session.id, &approved(rows)?)? {
                        results.push(row);
                    }
                    Ok(())
                })?;
            }
            if report {
                crate::usage::send(&db, &session, None, false)?;
            }
            results.finish(json!({"project":project,"project_id":session.id}))
        }
    };
    crate::encoded(&data, machine)
}
