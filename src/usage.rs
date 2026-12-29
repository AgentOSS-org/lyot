//! Usage stays local until an enrolled user explicitly requests a report.
use crate::{
    store::{Store, Tally},
    team::{Command, Session},
    terminal,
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
            return self.show_trend(&db.trend(body.as_bytes())?, machine);
        }
        self.show(&db.usage(workspace, body.as_bytes())?, machine)
    }
    fn show(&self, data: &Value, machine: bool) -> Result<String, String> {
        if machine || !terminal::attached() {
            return render(data, machine);
        }
        self.page(data, terminal::styled())
    }
    fn show_trend(&self, data: &Value, machine: bool) -> Result<String, String> {
        if machine || !terminal::attached() {
            return trend(data, machine);
        }
        calendar(data, terminal::styled())
    }
    fn page(&self, data: &Value, style: bool) -> Result<String, String> {
        let totals = tally(&data["totals"])?;
        let local = data["local"] == true;
        if totals.calls == 0 {
            return Ok(if local && self.developer.is_empty() {
                "Nothing counted yet in this workspace.

Name a source to start counting. Runs with --stateless are never counted.
  your-command | lyot --source my.source --keep id,status"
                    .into()
            } else {
                "No reported usage matches.".into()
            });
        }
        let rows = data["rows"].as_array().ok_or("Invalid usage response.")?;
        let mut cells = Vec::with_capacity(rows.len());
        for row in rows {
            cells.push(cells_for(name(&row["name"])?, tally(row)?));
        }
        let mut text = terminal::headline(totals, style);
        let matching = data["total"].as_u64().ok_or("Invalid usage response.")?;
        if cells.is_empty() {
            if matching == 0 {
                text.push_str("\n\nNothing matches this search.");
            } else {
                let _ = write!(text, "\n\nNothing past row {matching}.");
            }
            return Ok(text);
        }
        let by_source = self.group != "developer";
        let kind = if by_source { "SOURCE" } else { "DEVELOPER" };
        let _ = write!(
            text,
            "\n\n{}",
            terminal::table(
                [kind, "CALLS", "ORIGINAL", "FILTERED", "SAVED", "LESS"],
                &cells
            )
        );
        if !self.query.is_empty() {
            text.push_str("\n\nThe top line covers every source, not only this search.");
        }
        let next = u64::from(self.offset) + u64::try_from(cells.len()).unwrap_or(u64::MAX);
        if next < matching {
            let _ = write!(text, "\n\n{} more. Add --offset {next}", matching - next);
        } else if local && by_source && self.query.is_empty() && self.offset == 0 {
            let _ = write!(
                text,
                "\n\nBy day: lyot usage --trend {}",
                name(&rows[0]["name"])?
            );
        }
        Ok(text)
    }
}
fn tally(row: &Value) -> Result<Tally, String> {
    let count = |key: &str| {
        row[key]
            .as_i64()
            .filter(|n| *n >= 0)
            .ok_or("Invalid usage counts.")
    };
    Ok(Tally {
        calls: count("calls")?,
        input: count("input")?,
        output: count("output")?,
    })
}
fn name(value: &Value) -> Result<&str, String> {
    value
        .as_str()
        .filter(|s| crate::valid_name(s))
        .ok_or_else(|| "Invalid usage label.".into())
}
fn cells_for(label: &str, t: Tally) -> Vec<String> {
    vec![
        label.to_owned(),
        terminal::commas(t.calls),
        terminal::commas(t.input),
        terminal::commas(t.output),
        terminal::commas(t.input.saturating_sub(t.output)),
        reduction(t.input, t.output),
    ]
}
fn calendar(data: &Value, style: bool) -> Result<String, String> {
    let source = name(&data["source"])?;
    let points = data["points"].as_array().ok_or("Missing daily usage.")?;
    let mut total = Tally::default();
    let mut rows = Vec::new();
    for (age, p) in points.iter().rev().enumerate().rev() {
        let t = tally(p)?;
        total.calls = total.calls.saturating_add(t.calls);
        total.input = total.input.saturating_add(t.input);
        total.output = total.output.saturating_add(t.output);
        let day = p["day"].as_i64().ok_or("Invalid day.")?;
        let changes = versions(data, day)?;
        if t.calls == 0 && changes.is_empty() {
            continue;
        }
        let label = match age {
            0 => "today".to_owned(),
            1 => "yesterday".to_owned(),
            _ => format!("{age} days ago"),
        };
        rows.push(cells_for(&label, t));
        // Under its own day, so a busy day of edits never widens the table.
        if let Some((_, last)) = changes.split_last() {
            let mut note = format!("  {}", changes[changes.len() - 1]);
            if !last.is_empty() {
                let _ = write!(note, " and {} earlier", last.len());
            }
            rows.push(vec![note]);
        }
    }
    let mut text = format!("{source} · last {} days (UTC)\n", points.len());
    if rows.is_empty() {
        text.push_str("\nNo recorded activity or profile changes in this window.");
        return Ok(text);
    }
    if total.calls > 0 {
        let _ = writeln!(text, "{}", terminal::headline(total, style));
    }
    let _ = write!(
        text,
        "\n{}",
        terminal::table(
            ["DAY", "CALLS", "ORIGINAL", "FILTERED", "SAVED", "LESS"],
            &rows
        )
    );
    Ok(text)
}
/// Part of a whole, never rounded to nothing or to everything.
pub fn share(part: i64, whole: i64) -> String {
    match (part * 1000 + whole / 2).checked_div(whole) {
        None => "—".into(),
        Some(0) if part > 0 => "<0.1%".into(),
        Some(1000) if part < whole => ">99.9%".into(),
        Some(t) => format!("{}.{}%", t / 10, t % 10),
    }
}
// Round the same way as the dashboard. Keep very small changes visible.
pub fn reduction(input: i64, output: i64) -> String {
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

/// Every rule change on one UTC day, oldest first.
fn versions(data: &Value, day: i64) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for m in data["changes"]
        .as_array()
        .ok_or("Missing revision details.")?
    {
        if m["created"]
            .as_i64()
            .is_none_or(|s| s.div_euclid(86400) != day.div_euclid(86400))
        {
            continue;
        }
        let v = m["version"].as_u64().ok_or("Invalid version.")?;
        let kind = m["kind"]
            .as_str()
            .filter(|k| matches!(*k, "publish" | "edit" | "rollback" | "sync"))
            .ok_or("Invalid change.")?;
        found.push(format!("{kind} v{v}"));
    }
    Ok(found)
}

fn trend(data: &Value, machine: bool) -> Result<String, String> {
    if machine {
        return crate::encoded(data, true);
    }
    let source = name(&data["source"])?;
    let points = data["points"].as_array().ok_or("Missing daily usage.")?;
    let mut lines = format!(
        "{source} · {} days UTC · active days and changes only\nDAY     CALLS  ORIGINAL  FILTERED  SAVED  REDUCTION  REVISIONS",
        points.len()
    );
    for (age, p) in points.iter().rev().enumerate().rev() {
        let day = p["day"].as_i64().ok_or("Invalid day.")?;
        let calls = p["calls"].as_u64().ok_or("Missing call count.")?;
        let input = p["input"].as_i64().ok_or("Missing input count.")?;
        let output = p["output"].as_i64().ok_or("Missing output count.")?;
        let versions: String = versions(data, day)?
            .iter()
            .map(|v| format!("  {v}"))
            .collect();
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
        let name = name(&row["name"])?;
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
            opts.show_trend(&session.request("trend", Some(opts.body()))?, machine)
        }
        Command::Usage(opts) => opts.show(&session.request("usage", Some(opts.body()))?, machine),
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
