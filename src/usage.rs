//! Usage stays local until an enrolled user explicitly requests a report.
use crate::{
    store::Store,
    team::{Command, Session},
};
use serde_json::{Value, json};
use std::fmt::Write;

#[derive(Debug, clap::Args)]
pub struct Options {
    /// Daily usage and revision events for one exact source, by UTC day.
    #[arg(long,value_name="SOURCE",conflicts_with_all=["query","group","offset","limit","sort"])]
    trend: Option<String>,
    /// Trend window including today.
    #[arg(long,requires="trend",value_parser=["7","30","90"])]
    days: Option<String>,
    /// Group by command or account.
    #[arg(long,default_value="source",value_parser=["source","developer"])]
    group: String,
    /// Filter by one exact developer account.
    #[arg(long, default_value = "")]
    developer: String,
    /// Find a group by part of its name. Totals remain unfiltered by this search.
    #[arg(long, default_value = "")]
    query: String,
    #[arg(long, default_value_t = 0)]
    offset: u32,
    #[arg(long,default_value_t=25,value_parser=clap::value_parser!(u32).range(1..=100))]
    limit: u32,
    #[arg(long,default_value="calls",value_parser=["calls","input","output","saved","name"])]
    sort: String,
}
impl Options {
    fn body(&self) -> Value {
        if let Some(source) = &self.trend {
            return json!({"source":source,"developer":self.developer,"days": self.days.as_deref().and_then(|s|s.parse::<u32>().ok()).unwrap_or(30)});
        }
        json!({"group":self.group,"developer":self.developer,"q":self.query,"offset":self.offset,"limit":self.limit,"sort":self.sort})
    }
    pub fn local(&self, db: &Store, workspace: &str, machine: bool) -> Result<String, String> {
        let body = self.body().to_string();
        if self.trend.is_some() {
            return trend(&db.trend(body.as_bytes())?, machine);
        }
        render(&db.usage(workspace, body.as_bytes())?, machine)
    }
}
// Round the same way as the dashboard. Keep very small changes visible.
fn reduction(input: u64, output: u64) -> String {
    if input == 0 {
        return "—".into();
    }
    let saved = i128::from(input) - i128::from(output);
    let base = i128::from(input);
    let tenths = (saved.abs() * 1000 + base / 2) / base;
    match (tenths, saved.signum()) {
        (1000, 1) if output > 0 => ">99.9%".into(),
        (0, 1) => "<0.1%".into(),
        (0, -1) => ">-0.1%".into(),
        _ => format!(
            "{}{}.{}%",
            if saved < 0 { "-" } else { "" },
            tenths / 10,
            tenths % 10
        ),
    }
}

fn trend(data: &Value, machine: bool) -> Result<String, String> {
    if machine {
        return crate::encoded(data, true);
    }
    let source = data["source"]
        .as_str()
        .filter(|s| crate::valid_name(s))
        .ok_or("Invalid source.")?;
    let points = data["points"].as_array().ok_or("Missing daily usage.")?;
    let changes = data["changes"]
        .as_array()
        .ok_or("Missing revision details.")?;
    let mut lines = format!(
        "{source} · {} days UTC · active days and changes only\nDAY     CALLS  ORIGINAL  FILTERED  SAVED  REDUCTION  REVISIONS",
        points.len()
    );
    for (age, p) in points.iter().rev().enumerate().rev() {
        let day = p["day"].as_i64().ok_or("Invalid day.")?;
        let calls = p["calls"].as_u64().ok_or("Missing call count.")?;
        let input = p["input"].as_u64().ok_or("Missing input count.")?;
        let output = p["output"].as_u64().ok_or("Missing output count.")?;
        let mut versions = String::new();
        for m in changes {
            if m["created"]
                .as_i64()
                .is_some_and(|s| s.div_euclid(86400) == day.div_euclid(86400))
            {
                let v = m["version"].as_u64().ok_or("Invalid version.")?;
                let kind = m["kind"]
                    .as_str()
                    .filter(|k| matches!(*k, "publish" | "edit" | "rollback" | "sync"))
                    .ok_or("Invalid change.")?;
                let _ = write!(versions, "  {kind} v{v}");
            }
        }
        if calls == 0 && versions.is_empty() {
            continue;
        }
        let saved = i128::from(input) - i128::from(output);
        let reduction = reduction(input, output);
        let label = if age == 0 {
            "today".to_owned()
        } else {
            format!("-{age}d")
        };
        let _ = write!(
            lines,
            "\n{label:<6}  {calls:>5}  {input:>8}  {output:>8}  {saved:>5}  {reduction:>9}{versions}"
        );
    }
    if lines.lines().count() == 2 {
        lines.push_str("\nNo recorded activity or profile changes in this window.");
    }
    Ok(lines)
}

fn render(data: &Value, machine: bool) -> Result<String, String> {
    if machine {
        return crate::encoded(data, true);
    }
    let totals = &data["totals"];
    let input = totals["input"].as_i64().ok_or("Missing input counts.")?;
    let output = totals["output"].as_i64().ok_or("Missing output counts.")?;
    let saved = input.checked_sub(output).ok_or("Invalid token counts.")?;
    let mut lines = format!(
        "{} calls · {input} original → {output} filtered · {saved} saved\nNAME  CALLS  ORIGINAL  FILTERED",
        totals["calls"]
    );
    for row in data["rows"].as_array().ok_or("Invalid usage response.")? {
        let name = row["name"]
            .as_str()
            .filter(|s| crate::valid_name(s))
            .ok_or("Invalid usage label.")?;
        let _ = write!(
            lines,
            "\n{name}  {}  {}  {}",
            row["calls"], row["input"], row["output"]
        );
    }
    let _ = write!(
        lines,
        "\n{} matching groups · offset {}",
        data["total"], data["offset"]
    );
    Ok(lines)
}
pub fn send(
    db: &Store,
    session: &Session,
    source: Option<&str>,
    reconcile: bool,
) -> Result<Value, String> {
    let user = session
        .user
        .as_deref()
        .ok_or("Use lyot team join before reporting. Only calls while joined can be shared.")?;
    let mut after = String::new();
    let mut count = 0usize;
    let mut added = 0u64;
    let mut daily = 0u64;
    loop {
        let batch = db.pending_usage(&session.id, user, &after, source, reconcile)?;
        let Some(last) = batch.rows.last() else { break };
        after.clone_from(&last.source);
        let data = serde_json::to_value(&batch).map_err(|_| "Cannot prepare usage report.")?;
        let reply = session.request("report", Some(data))?;
        if reply["ok"] != true || reply["accepted"] != batch.rows.len() {
            return Err("Incomplete usage acknowledgment. Retry the same report command.".into());
        }
        added = added
            .checked_add(
                reply["added"]
                    .as_u64()
                    .ok_or("Missing usage acknowledgment.")?,
            )
            .ok_or("Invalid usage acknowledgment.")?;
        if reconcile {
            daily =
                daily
                    .checked_add(reply["added_daily_calls"].as_u64().ok_or(
                        "Missing reconciliation acknowledgment. Check the server version.",
                    )?)
                    .ok_or("Invalid usage acknowledgment.")?;
        }
        db.acknowledge_usage(&batch)?;
        count += batch.rows.len();
        if source.is_some() {
            break;
        }
    }
    let mut result =
        json!({"project":session.project,"developer":user,"sources":count,"added_calls":added});
    if let Some(name) = source {
        result["source"] = json!(name);
    }
    if reconcile {
        result["reconcile"] = json!(true);
        result["added_daily_calls"] = json!(daily);
        result["limits"] = json!(
            "Only retained counters for this workspace and account. Daily detail covers at most 90 UTC days. Reset or lost counters cannot be recovered."
        );
    }
    Ok(result)
}
pub fn team(db: &Store, session: &Session, cmd: &Command, machine: bool) -> Result<String, String> {
    match cmd {
        Command::Usage(opts) if opts.trend.is_some() => {
            trend(&session.request("trend", Some(opts.body()))?, machine)
        }
        Command::Usage(opts) => render(&session.request("usage", Some(opts.body()))?, machine),
        Command::Report {
            source,
            reconcile,
            reconcile_all,
        } => crate::encoded(
            &send(db, session, source.as_deref(), *reconcile || *reconcile_all)?,
            machine,
        ),
        _ => Err("Unknown usage command.".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::reduction;

    #[test]
    fn trend_rounding_preserves_nonzero_differences() {
        assert_eq!(reduction(8826, 30), "99.7%");
        assert_eq!(reduction(8826, 41), "99.5%");
        assert_eq!(reduction(0, 3), "—");
        assert_eq!(reduction(1, 0), "100.0%");
        assert_eq!(reduction(8826, 1), ">99.9%");
        assert_eq!(reduction(8826, 8825), "<0.1%");
        assert_eq!(reduction(8826, 8827), ">-0.1%");
        assert_eq!(reduction(3, 5), "-66.7%");
    }
}
