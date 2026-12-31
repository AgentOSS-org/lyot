//! What an agent reads in place of a large result: where the tokens are, and how to get the rest.
use crate::engine::{Costs, shell};
use std::{fmt::Write as _, path::Path};

/// How every card begins, so that no card is ever put on a card.
pub const FIRST: &str = "[Lyot intercepted ";

const FIELDS: usize = 6;
/// More names, without their cost.
const OTHERS: usize = 16;

/// How the agent gets at the rest.
#[derive(Clone, Copy, Debug)]
pub enum Kept<'a> {
    /// In Lyot's history, under this ID, for so many hours. A workspace that the commands have to
    /// name comes last.
    Run(&'a str, u32, Option<&'a str>),
    /// In a file of the agent itself.
    File(&'a Path),
}

fn commas(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// The path of one field, for `lyot show`. The records can be the document itself, or a list.
fn example(costs: &Costs, text: &str) -> String {
    let first = text.trim_start_matches(['\u{feff}', ' ', '\t', '\r', '\n']);
    let list = match costs.input_format {
        None => first.starts_with('['),
        Some("YAML") => first
            .trim_start_matches("---")
            .trim_start()
            .starts_with("- "),
        Some(format) => !matches!(format, "XML" | "TOML"),
    };
    if costs.rows.is_empty() && !list {
        "/FIELD".into()
    } else {
        format!("{}/0/FIELD", costs.rows)
    }
}

pub fn draw(costs: &Costs, text: &str, kept: Kept<'_>) -> String {
    let mut out = String::new();
    let format = costs.input_format.unwrap_or("JSON");
    let tokens = commas(costs.input_tokens);
    let _ = match kept {
        Kept::Run(id, hours, _) => writeln!(
            out,
            "{FIRST}a {tokens}-token {format} response, cached locally as run {id} ({hours}h)]"
        ),
        Kept::File(path) => writeln!(
            out,
            "{FIRST}a {tokens}-token {format} response, saved at {}]",
            path.display()
        ),
    };
    let noun = if costs.records == 1 {
        "record"
    } else {
        "records"
    };
    let place = if costs.rows.is_empty() {
        String::new()
    } else {
        format!(" at {}", costs.rows)
    };
    let _ = writeln!(
        out,
        "{} {noun}{place} ({} fields).\n",
        commas(costs.records),
        costs.field_count
    );
    table(&mut out, costs);

    if !costs.outside_keys.is_empty() {
        let _ = writeln!(
            out,
            "Top-level keys (--retain): {}",
            costs.outside_keys.join(", ")
        );
    }
    if !costs.other_lists.is_empty() {
        let lists: Vec<_> = costs
            .other_lists
            .iter()
            .take(5)
            .map(|l| format!("{} ({})", l.rows, l.records))
            .collect();
        let _ = writeln!(out, "Other lists (--rows): {}", lists.join(", "));
    }

    let mut options = String::new();
    if !costs.rows.is_empty() {
        let _ = write!(options, "--rows {} ", shell(&costs.rows));
    }
    let keep = costs.suggestion.as_ref().map(|s| shell(&s.keep.join(",")));
    let _ = write!(
        options,
        "--keep {}",
        keep.as_deref().unwrap_or("FIELD1,FIELD2")
    );
    let _ = match kept {
        Kept::Run(id, _, workspace) => {
            let at =
                workspace.map_or_else(String::new, |name| format!(" --workspace {}", shell(name)));
            let label = format!("Full {format}:");
            writeln!(
                out,
                "\nRead only the fields you need (cached locally, does not re-run the command):
  lyot replay {id} {options}{at}
Single path: lyot show {id} {}{at}
{label:<13}lyot raw {id}{at}",
                example(costs, text)
            )
        }
        Kept::File(path) => writeln!(
            out,
            "\nRead only the fields you need (reads saved file, does not re-run the command):
  lyot --stateless {options} {}",
            shell(&path.to_string_lossy())
        ),
    };
    out
}

/// The fields that cost the most, each with its largest part.
fn table(out: &mut String, costs: &Costs) {
    if costs.fields.is_empty() {
        return;
    }
    let mut lines = Vec::new();
    for field in costs.fields.iter().take(FIELDS) {
        lines.push((field.name.clone(), field.tokens));
        lines.extend(
            field
                .inside
                .iter()
                .take(1)
                .map(|i| (format!("  {}", i.name), i.tokens)),
        );
    }
    let width = lines
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(5)
        .clamp(5, 36);
    let _ = writeln!(out, "{:<width$}  {:>8}  SHARE", "FIELD", "TOKENS");
    for (name, tokens) in lines {
        let share = tokens as f64 / costs.input_tokens.max(1) as f64 * 100.0;
        let _ = writeln!(out, "{name:<width$}  {:>8}  {share:>4.1}%", commas(tokens));
    }
    let others: Vec<_> = costs
        .fields
        .iter()
        .skip(FIELDS)
        .take(OTHERS)
        .map(|f| f.name.as_str())
        .collect();
    if !others.is_empty() {
        let more = costs.fields.len().saturating_sub(FIELDS + others.len());
        let more = if more > 0 {
            format!(" (+{more} more)")
        } else {
            String::new()
        };
        let _ = writeln!(out, "\nOther fields: {}{more}", others.join(", "));
    }
}
