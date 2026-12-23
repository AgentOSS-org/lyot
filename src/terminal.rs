//! What a person sees. Pipes and --json never reach this module, so scripts
//! and agents keep the plain output. Every line fits 80 columns and still
//! reads correctly with styling off.
use lyot::{
    engine::{self, Profile},
    store::{Recap, Stats, Tally},
};
use std::{
    env,
    fmt::Write,
    io::{self, IsTerminal},
};

const REPORT: &str = include_str!("../examples/build-report.json");
const COLUMNS: usize = 80;
const BAR: i64 = 40;

pub fn attached() -> bool {
    io::stdout().is_terminal()
}

/// Bold only. It survives light, dark and monochrome themes.
fn strong(text: &str, style: bool) -> String {
    if style {
        format!("\u{1b}[1m{text}\u{1b}[0m")
    } else {
        text.to_owned()
    }
}
pub fn styled() -> bool {
    env::var_os("NO_COLOR").is_none_or(|v| v.is_empty())
        && env::var_os("TERM").is_some_and(|v| v != "dumb")
}

pub fn commas(n: i64) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::from(if n < 0 { "-" } else { "" });
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn plural(n: i64, one: &str) -> String {
    format!("{} {one}{}", commas(n), if n == 1 { "" } else { "s" })
}

/// Eighth-cell resolution. Any nonzero amount stays visible.
fn bar(value: i64, largest: i64) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    if value <= 0 || largest <= 0 {
        return String::new();
    }
    let (value, largest) = (i128::from(value), i128::from(largest));
    let eighths = ((value * i128::from(BAR) * 8 + largest / 2) / largest).max(1);
    let full = usize::try_from(eighths / 8).unwrap_or_default();
    let part = usize::try_from(eighths % 8).unwrap_or_default();
    format!("{}{}", "█".repeat(full), PARTS[part])
}

fn bars(input: i64, output: i64) -> String {
    let largest = input.max(output);
    let (before, after) = (commas(input), commas(output));
    let width = before.len().max(after.len());
    format!(
        "  original  {:<40}  {before:>width$} tokens\n  filtered  {:<40}  {after:>width$} tokens",
        bar(input, largest),
        bar(output, largest),
    )
}

/// One line that stays true when a filter added tokens instead of removing them.
pub fn headline(t: Tally, style: bool) -> String {
    let saved = t.input.saturating_sub(t.output);
    let calls = plural(t.calls, "call");
    match saved {
        0 => format!("No change in tokens across {calls}"),
        1.. => format!(
            "{} kept out of context · {} less · {calls}",
            strong(&plural(saved, "token"), style),
            crate::usage::reduction(t.input, t.output),
        ),
        _ => format!(
            "{} added by filtering across {calls}",
            strong(&plural(saved.saturating_neg(), "token"), style)
        ),
    }
}

pub fn demo(style: bool) -> Result<String, String> {
    let profile = Profile {
        format: "table".into(),
        rows: "/failures".into(),
        keep: vec!["job".into(), "error".into()],
        ..Profile::default()
    };
    let view = engine::render(REPORT, &profile)?;
    let count = |n: usize| i64::try_from(n).map_err(|_| "Invalid token count.".to_owned());
    let (input, output) = (count(view.input_tokens)?, count(view.output_tokens)?);
    let shown = 4;
    let lines = REPORT.lines().count();
    let mut text = format!(
        "A build failed. Your agent would read {} lines of JSON:\n",
        commas(count(lines)?)
    );
    for line in REPORT.lines().take(shown) {
        let _ = writeln!(text, "  {line}");
    }
    let hidden = count(lines.saturating_sub(shown))?;
    let _ = write!(
        text,
        "  ... {} more lines\n\nWith Lyot it reads this (one line, wrapped here):\n  {}\n\n{}\n\n",
        commas(hidden),
        view.text
            .replace("\"rows\":[[", "\"rows\":[\n    [")
            .replace("],[", "],\n    ["),
        bars(input, output),
    );
    let _ = write!(
        text,
        "{} All three errors are still there.
Sample data, counted just now with {}. Nothing was saved or sent.

Try your own JSON. Name the source, then the fields to keep:
  your-command | lyot my.source --stats --keep id,status
  lyot stats",
        strong(
            &format!("{}x less to read.", commas(input / output.max(1))),
            style
        ),
        profile.tokenizer,
    );
    Ok(text)
}

/// Totals only. This is the view people share, so no names and no data.
pub fn stats(recap: &Recap, retained: Stats, style: bool) -> String {
    let all = recap.all;
    if all.calls == 0 {
        return "Nothing counted yet.

Name a source to start counting. Runs with --stateless are never counted.
  your-command | lyot my.source --keep id,status"
            .into();
    }
    let mut text = format!(
        "{}\n\n{}\n",
        headline(all, style),
        bars(all.input, all.output)
    );
    if recap.today == all {
        text.push_str("\nAll of it today (UTC).\n");
    } else {
        let row = |name: &str, t: Tally| {
            vec![
                name.to_owned(),
                commas(t.calls),
                commas(t.input),
                commas(t.output),
                commas(t.input.saturating_sub(t.output)),
                crate::usage::reduction(t.input, t.output),
            ]
        };
        let _ = writeln!(
            text,
            "\n{}",
            table(
                ["", "CALLS", "ORIGINAL", "FILTERED", "SAVED", "LESS"],
                &[
                    row("today (UTC)", recap.today),
                    row("last 7 days", recap.week),
                    row("all time", all),
                ],
            )
        );
    }
    text.push_str("\nCounted on this machine by Lyot · lyot.dev");
    // Piped totals cover history alone. Say so once the two differ.
    let runs = i64::try_from(retained.runs).unwrap_or(i64::MAX);
    if runs != all.calls || retained.cached > 0 {
        let _ = write!(
            text,
            "\nHistory holds {}, {} with saved input.",
            plural(runs, "run"),
            retained.cached
        );
    }
    text
}

/// Left-align the name, right-align the numbers. A name too long for the
/// line gets its own, because a shortened name cannot be typed back.
pub fn table<const N: usize>(head: [&str; N], rows: &[Vec<String>]) -> String {
    let wide = |i: usize| {
        rows.iter()
            .filter_map(|r| r.get(i))
            .map(|c| c.chars().count())
            .chain([head[i].len()])
            .max()
            .unwrap_or_default()
    };
    let widths: Vec<usize> = (1..N).map(wide).collect();
    let numbers: usize = widths.iter().map(|w| w + 2).sum();
    let room = COLUMNS.saturating_sub(numbers).max(1);
    let name = rows
        .iter()
        .filter_map(|r| r.first())
        .map(String::len)
        .filter(|n| *n <= room)
        .chain([head[0].len()])
        .max()
        .unwrap_or_default();
    let line = |cells: &[&str]| {
        let first = cells.first().copied().unwrap_or_default();
        let mut out = if first.len() > name {
            format!("{first}\n{:name$}", "")
        } else {
            format!("{first:<name$}")
        };
        for (cell, w) in cells.iter().skip(1).zip(&widths) {
            let _ = write!(out, "  {cell:>w$}");
        }
        out
    };
    let mut lines = vec![line(&head)];
    for row in rows {
        lines.push(line(&row.iter().map(String::as_str).collect::<Vec<_>>()));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tally(calls: i64, input: i64, output: i64) -> Tally {
        Tally {
            calls,
            input,
            output,
        }
    }
    const RETAINED: Stats = Stats {
        runs: 2,
        input_tokens: 0,
        output_tokens: 0,
        cached: 0,
    };
    fn fits(text: &str) {
        for line in text.lines() {
            assert!(line.chars().count() <= COLUMNS, "{line}");
            assert_eq!(line, line.trim_end());
        }
    }

    #[test]
    fn demo_shows_the_published_sample_to_scale() {
        let text = demo(false).unwrap();
        fits(&text);
        // The whole comparison and the next prompt fit a 24-row terminal.
        assert!(text.lines().count() <= 23);
        for part in [
            "1,119 lines of JSON",
            "1,115 more lines",
            "8,826 tokens",
            " 30 tokens",
            "294x less",
        ] {
            assert!(text.contains(part), "{part}\n{text}");
        }
        for error in ["Payment timeout", "Index missing", "Health check failed"] {
            assert_eq!(text.matches(error).count(), 1);
        }
        assert_eq!(bar(8826, 8826), "█".repeat(40));
        assert_eq!(bar(30, 8826), "▏");
        assert_eq!(
            demo(true)
                .unwrap()
                .replace("\u{1b}[1m", "")
                .replace("\u{1b}[0m", ""),
            text
        );
    }

    #[test]
    fn stats_stay_true_and_narrow() {
        let one = tally(2, 17_652, 71);
        let first = stats(
            &Recap {
                today: one,
                week: one,
                all: one,
            },
            RETAINED,
            false,
        );
        fits(&first);
        assert!(first.starts_with("17,581 tokens kept out of context · 99.6% less · 2 calls"));
        assert!(first.contains("All of it today"));
        let big = tally(98_765_432, 987_654_321_098, 12_345_678_901);
        let later = stats(
            &Recap {
                today: tally(0, 0, 0),
                week: one,
                all: big,
            },
            RETAINED,
            false,
        );
        fits(&later);
        assert!(later.contains("last 7 days"));
        assert!(stats(&Recap::default(), RETAINED, false).starts_with("Nothing counted yet."));
        assert_eq!(
            headline(tally(1, 10, 13), false),
            "3 tokens added by filtering across 1 call"
        );
        assert_eq!(
            headline(tally(3, 5, 5), false),
            "No change in tokens across 3 calls"
        );
    }

    #[test]
    fn numbers_and_long_names_align() {
        assert_eq!(commas(0), "0");
        assert_eq!(commas(999), "999");
        assert_eq!(commas(-1_234_567), "-1,234,567");
        let name = "a".repeat(96);
        let row = |n: &str| vec![n.to_owned(), "1".into(), "1,000".into()];
        let text = table(["SOURCE", "CALLS", "SAVED"], &[row("ci"), row(&name)]);
        let lines: Vec<_> = text.lines().collect();
        assert_eq!(lines[0], "SOURCE  CALLS  SAVED");
        assert_eq!(lines[1], "ci          1  1,000");
        assert_eq!(lines[2], name);
        assert_eq!(lines[3], "            1  1,000");
    }
}
